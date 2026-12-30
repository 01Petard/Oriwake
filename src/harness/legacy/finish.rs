// [INPUT]: 保存回执和检索证据。
// [OUTPUT]: 判断验收轮次能否结束。
// [POS]: 由 harness/legacy.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

const MISSING: &str = "未收到桌面文件保存成功的回执，任务未完成";
impl Fixture<'_> {
    pub(super) fn finish_turn(
        &mut self,
        turn: &Turn,
        tools: &impl Tools,
        scope: &Cancel,
        cancel: &Cancel,
        log: &mut dyn FnMut(&str, &str),
    ) -> Result<Option<TaskAnswer>, String> {
        if (self.chart || self.table_delivery || self.deck_delivery || self.word_delivery)
            && !self.chart_created
            && (turn.calls.is_empty() || turn.calls.iter().all(|c| c.name == "finish"))
        {
            if self.nudged {
                return finish_error_or_preserve(
                    if self.deck_delivery {
                        "尚未生成 PowerPoint 文件"
                    } else if self.word_delivery {
                        "尚未生成 Word 文档"
                    } else {
                        "未生成 Excel 工作簿，请提供数据、指定数据来源或允许使用示例数据"
                    },
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.nudged = true;
            let tool = if self.word_delivery {
                crate::documents::word::TOOL
            } else if self.deck_delivery {
                crate::documents::presentation::TOOL
            } else if self.table_delivery {
                crate::documents::workbook::TABLE_TOOL
            } else {
                crate::documents::workbook::TOOL
            };
            let missing_kind = if self.deck_delivery {
                "演示文稿"
            } else if self.word_delivery {
                "文档"
            } else {
                "工作簿"
            };
            self.messages.push(json!({"role":"user","content":format!("未收到{missing_kind}回执。数据充分时请调用 {tool}，否则停止。")}));
            return Ok(None);
        }
        if turn.calls.is_empty() && self.require_file && !self.wrote_file {
            if self.nudged {
                return finish_error_or_preserve(
                    MISSING,
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.nudged = true;
            log("智能体 · 提醒", "尚未保存桌面文件，继续完成");
            self.messages.push(json!({"role":"assistant","content":turn.content}));
            self.messages.push(json!({"role":"user","content":"尚未收到桌面文件保存回执。若资料充分，请调用 write_desktop_file 完成原任务。若无法完成，请说明原因，不要声称已保存。"}));
            return Ok(None);
        }
        if self.browser_first && (self.browser_used || self.browser_answer.is_some()) && !self.browser_evidence {
            return finish_error_or_preserve(
                "浏览器已打开，但尚未读取搜索结果",
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                tools.needs_verification(),
            )
            .map(Some);
        }
        if self.delivered_task && !has_partial_result_material(&self.research_material, &self.research_queries) {
            if self.delivery_finish_nudged {
                return finish_partial_or_error(
                    "尚未读取搜索结果的实际正文，不能把搜索关键词或状态当成已交付内容",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.delivery_finish_nudged = true;
            log("智能体 · 提醒", "尚未读取实际资料，继续研究");
            self.messages.push(json!({"role":"assistant","content":turn.content}));
            self.messages.push(json!({"role":"user","content":"还没有读取到搜索结果或网页的实际正文。请先读取真实资料，再把资料内容写入用户指定的目标；不要把搜索关键词当成结果。"}));
            return Ok(None);
        }
        if self.delivered_task
            && (self.delivered_texts.is_empty()
                || self
                    .delivered_texts
                    .iter()
                    .all(|text| delivery_unsubstantiated(text, &self.research_queries, &self.research_material)))
        {
            if self.delivery_finish_nudged {
                return finish_partial_or_error(
                    "尚未把实际资料写入目标输入框，任务未完成",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.delivery_finish_nudged = true;
            log("智能体 · 提醒", "研究结果尚未交付到目标");
            self.messages.push(json!({"role":"assistant","content":turn.content}));
            self.messages.push(json!({"role":"user","content":"搜索已经取得实际资料，但还没有把资料内容交付到用户指定的目标输入框。请写入实际读到的资料正文或基于正文的整理结果，不要只复制搜索关键词；完成后说明结果。"}));
            return Ok(None);
        }
        if enter_claim(&turn.content) && !self.enter_observed {
            if self.enter_claim_nudged {
                return finish_error_or_preserve(
                    "总结声称按了回车，但本轮没有成功执行 Return/Enter",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.enter_claim_nudged = true;
            log("智能体 · 提醒", "总结包含未执行的回车动作");
            self.messages.push(json!({"role":"assistant","content":turn.content}));
            self.messages.push(json!({"role":"user","content":"总结里声称按了回车，但本轮没有成功的 Return/Enter 调用。请删除虚假描述、执行真实按键，或如实说明没有按回车；不要改变已经完成的输入。"}));
            return Ok(None);
        }
        if let Some(ref e) = self.ui_error {
            return finish_partial_or_error(
                &e,
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                tools.needs_verification(),
            )
            .map(Some);
        }
        if tools.needs_verification() {
            return finish_partial_or_error(
                "动作已提交，但尚未核实结果，请核对目标窗口，避免重复操作",
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                true,
            )
            .map(Some);
        }
        if scope.try_finish() {
            return Ok(Some(TaskAnswer::with_evidence(
                turn.content.clone(),
                self.browser_answer,
                &self.research_queries,
                &self.research_material,
            )));
        }
        cancel.check()?;
        Ok(None)
    }
    pub(super) fn finish_call(
        &mut self,
        call: &Call,
        tools: &impl Tools,
        scope: &Cancel,
        cancel: &Cancel,
        log: &mut dyn FnMut(&str, &str),
    ) -> Result<Option<TaskAnswer>, String> {
        if self.browser_first && (self.browser_used || self.browser_answer.is_some()) && !self.browser_evidence {
            if self.browser_finish_nudged {
                return finish_error_or_preserve(
                    "浏览器已打开，但尚未读取搜索结果",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.browser_finish_nudged = true;
            self.messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"搜索页面已打开但没有读取结果。请先 screen_read，若无法读取则如实报告。"}));
            return Ok(None);
        }
        if self.require_file && !self.wrote_file {
            if self.nudged {
                return finish_error_or_preserve(
                    MISSING,
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.nudged = true;
            log("智能体 · 提醒", "尚未保存桌面文件，继续完成");
            self.messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": "还没有调用 write_desktop_file 保存文件，用户要求把内容存到桌面。不要现在结束：根据已收集的资料调用 write_desktop_file 写出文件（用户要 MD 时 ext 用 md），成功后再调用 finish。"
                    }));
            return Ok(None);
        }
        if tools.needs_verification() {
            if self.verification_requested {
                return finish_partial_or_error(
                    self.ui_error
                        .as_deref()
                        .unwrap_or("动作已提交，但未核实结果，已停止以避免重复操作"),
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    true,
                )
                .map(Some);
            }
            self.messages
                .push(json!({"role":"tool","tool_call_id":call.id,"content":PENDING_ACTION_HINT}));
            self.verification_requested = true;
            return Ok(None);
        }
        if let Some(ref e) = self.ui_error {
            return finish_partial_or_error(
                &e,
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                false,
            )
            .map(Some);
        }
        let summary = call.args["summary"]
            .as_str()
            .or_else(|| call.args["answer"].as_str())
            .unwrap_or("")
            .trim();
        if summary.is_empty() {
            return finish_error_or_preserve(
                "回复为空",
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                tools.needs_verification(),
            )
            .map(Some);
        }
        if self.delivered_task && !has_partial_result_material(&self.research_material, &self.research_queries) {
            if self.delivery_finish_nudged {
                return finish_partial_or_error(
                    "尚未读取搜索结果的实际正文，不能把搜索关键词或状态当成已交付内容",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.delivery_finish_nudged = true;
            log("智能体 · 提醒", "尚未读取实际资料，继续研究");
            self.messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"还没有读取到搜索结果或网页的实际正文。请先读取真实资料，再把资料内容写入用户指定的目标；不要把搜索关键词当成结果。"}));
            return Ok(None);
        }
        if self.delivered_task
            && (self.delivered_texts.is_empty()
                || self
                    .delivered_texts
                    .iter()
                    .all(|text| delivery_unsubstantiated(text, &self.research_queries, &self.research_material)))
        {
            if self.delivery_finish_nudged {
                return finish_partial_or_error(
                    "尚未把实际资料写入目标输入框，任务未完成",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.delivery_finish_nudged = true;
            log("智能体 · 提醒", "研究结果尚未交付到目标");
            self.messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"搜索已经取得实际资料，但还没有把资料内容交付到用户指定的目标输入框。请写入实际读到的资料正文或基于正文的整理结果，不要只复制搜索关键词；完成后说明结果。"}));
            return Ok(None);
        }
        if enter_claim(summary) && !self.enter_observed {
            if self.enter_claim_nudged {
                return finish_error_or_preserve(
                    "总结声称按了回车，但本轮没有成功执行 Return/Enter",
                    &self.research_material,
                    &self.research_queries,
                    self.block.as_ref(),
                    tools.needs_verification(),
                )
                .map(Some);
            }
            self.enter_claim_nudged = true;
            log("智能体 · 提醒", "总结包含未执行的回车动作");
            self.messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"总结里声称按了回车，但本轮没有成功的 Return/Enter 调用。请删除虚假描述、执行真实按键，或如实说明没有按回车；不要改变已经完成的输入。"}));
            return Ok(None);
        }
        if scope.try_finish() {
            return Ok(Some(TaskAnswer::with_evidence(
                summary.to_owned(),
                self.browser_answer,
                &self.research_queries,
                &self.research_material,
            )));
        }
        cancel.check()?;
        self.messages
            .push(json!({"role":"tool","tool_call_id":call.id,"content":"未结束：用户更新了意图，请结合新要求继续。"}));
        return Ok(None);
    }
}
