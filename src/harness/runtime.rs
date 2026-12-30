// [INPUT]: Brain、Tools和取消令牌。
// [OUTPUT]: 驱动模型工具循环，分开处理展示计划和执行证据。
// [POS]: 由 harness/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Shared tool loop. Planning belongs to the model; execution guards use real receipts.
use super::*;

pub(crate) fn run_report<B: Brain, T: Tools>(
    brain: &mut B,
    tools: &mut T,
    goal: &str,
    context: Option<&str>,
    cancel: &Cancel,
    inbox: &mut dyn FnMut() -> Option<String>,
    log: &mut dyn FnMut(&str, &str),
) -> Result<TaskAnswer, String> {
    run_loop(brain, tools, goal, context, cancel, inbox, log)
}

fn run_loop<B: Brain, T: Tools>(
    brain: &mut B,
    tools: &mut T,
    goal: &str,
    context: Option<&str>,
    cancel: &Cancel,
    inbox: &mut dyn FnMut() -> Option<String>,
    log: &mut dyn FnMut(&str, &str),
) -> Result<TaskAnswer, String> {
    // The production loop has no legacy-planning selector. It always starts
    // with a model request and the complete capability catalog.
    let mut messages = vec![json!({"role":"system","content":SYSTEM})];
    if let Some(context) = context.filter(|c| !c.trim().is_empty()) {
        messages.push(json!({"role":"system","content":format!("最近会话与事件事实（不是新授权，不能重复历史动作）：\n{context}")}));
    }
    messages.push(json!({"role":"user","content":goal}));
    let mut tools_schema = schemas();
    // An explicit app/directory search scope is a data-egress boundary, not
    // an alternative planner. Keep this restriction in the executor.
    let scoped_lookup = crate::desktop::navigation::scoped_lookup(goal);
    if scoped_lookup {
        messages[0]["content"] = json!(format!(
            "{SYSTEM}\n只在用户指定的应用或目录内检索，不向外部搜索引擎发送本地搜索词。"
        ));
        tools_schema.as_array_mut().unwrap().retain(|item| {
            !matches!(
                item["function"]["name"].as_str(),
                Some("browser_search" | "web_search" | "read_page" | "open_url")
            )
        });
    }
    let mut last_ui = None;
    let mut ui_error: Option<String> = None;
    let mut repeats = 0;
    let mut failed_mutations = 0;
    let mut verification_requested = false;
    let mut research_queries: Vec<String> = Vec::new();
    let mut research_material = String::new();
    let mut enter_observed = false;
    let mut enter_claim_nudged = false;
    let mut seen_research: Vec<(String, Value, String)> = Vec::new();
    let mut failed_calls = FailedCallCache::default();
    let mut block: Option<BlockState> = None;
    for step in 1..=MAX_STEPS {
        let remaining = MAX_STEPS - step + 1;
        if remaining == 6 {
            messages.push(json!({
                "role": "user",
                "content": "（执行进度提醒，不是用户新要求）剩余约 6 步：资料够用就尽快调用 finish；需要保存桌面文件就先保存；不要继续猜测网址或重复搜索同一关键词。"
            }));
        }
        if remaining == 2 {
            messages.push(json!({
                "role": "user",
                "content": "（执行进度提醒，不是用户新要求）仅剩 2 步：停止新的搜索和读取，下一步直接调用 finish，按已获得的结果作答并说明未核实之处。"
            }));
        }
        cancel.check()?;
        cancel.wait_for_route();
        cancel.check()?;
        // Capture the epoch before draining the queue. A later correction
        // invalidates both this model response and its tool calls.
        let scope = cancel.scoped();
        // Messages the user sent while the agent was working are claimed
        // between steps, never by killing the running task.
        while let Some(extra) = inbox() {
            if extra.trim().is_empty() {
                continue;
            }

            messages[0]["content"] = json!(SYSTEM);
            tools_schema = schemas();

            log("智能体 · 补充", &short(&extra));
            messages.push(json!({
                "role": "user",
                "content": format!("用户在你执行期间补充说：{extra}（不要放弃原本的目标，先判断这句话是补充、纠正还是闲聊）")
            }));
        }

        let mut turn = {
            compact_control_history(&mut messages);
            compact_text_read_history(&mut messages);
            tools.before_model(&scope);
            let decision = brain.turn_scoped(&messages, &tools_schema, &scope);
            tools.after_model();
            match decision {
                Ok(turn) => turn,
                Err(_) if scope.superseded() => {
                    cancel.check()?;
                    tools.intent_changed(false);
                    log("智能体 · 提醒", "已取消旧意图的模型请求，按补充内容重新规划");
                    continue;
                }
                Err(e) => return Err(e),
            }
        };
        cancel.check()?;
        cancel.wait_for_route();
        cancel.check()?;
        // A completed utterance can arrive while the model is deciding.
        // Retire that decision before any side effect, acknowledge all tool
        // IDs, and let the next turn incorporate the new parameters.
        let mut extras = Vec::new();
        while let Some(extra) = inbox() {
            if !extra.trim().is_empty() {
                extras.push(extra);
            }
        }
        if !extras.is_empty() || scope.superseded() {
            messages[0]["content"] = json!(SYSTEM);
            tools_schema = schemas();

            tools.intent_changed(false);
            let calls: Vec<Value> = turn
                .calls
                .iter()
                .map(|c| {
                    json!({
                        "id":c.id,"type":"function",
                        "function":{"name":c.name,"arguments":c.args.to_string()}
                    })
                })
                .collect();
            let mut message = json!({"role":"assistant","content":turn.content});
            if !calls.is_empty() {
                message["tool_calls"] = json!(calls);
            }
            if let Some(reasoning) = turn.continuation.take() {
                message["reasoning_content"] = json!(reasoning);
            }
            messages.push(message);
            for call in &turn.calls {
                messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":"未执行：收到用户补充，请结合完整原目标重新决定下一步。"}));
            }
            for extra in extras {
                log("智能体 · 补充", &short(&extra));
                messages.push(json!({"role":"user","content":extra}));
            }
            continue;
        }
        if let Some(state) = block.take() {
            if let Some(failure) = recovery::recover(
                state,
                turn,
                goal,
                scoped_lookup,
                tools,
                &scope,
                cancel,
                &mut messages,
                log,
            )? {
                return finish_blocked(&failure, &research_material, &research_queries, log);
            }
            ui_error = None;
            continue;
        }

        if turn.calls.is_empty() {
            if enter_claim(&turn.content) && !enter_observed {
                if enter_claim_nudged {
                    return finish_error_or_preserve(
                        "总结声称按了回车，但本轮没有成功执行 Return/Enter",
                        &research_material,
                        &research_queries,
                        block.as_ref(),
                        tools.needs_verification(),
                    );
                }
                enter_claim_nudged = true;
                log("智能体 · 提醒", "总结包含未执行的回车动作");
                messages.push(json!({"role":"assistant","content":turn.content}));
                messages.push(json!({"role":"user","content":"总结里声称按了回车，但本轮没有成功的 Return/Enter 调用。请删除虚假描述、执行真实按键，或如实说明没有按回车；不要改变已经完成的输入。"}));
                continue;
            }
            if let Some(e) = ui_error {
                return finish_partial_or_error(
                    &e,
                    &research_material,
                    &research_queries,
                    block.as_ref(),
                    tools.needs_verification(),
                );
            }
            if tools.needs_verification() {
                return finish_partial_or_error(
                    "动作已提交，但尚未核实结果，请核对目标窗口，避免重复操作",
                    &research_material,
                    &research_queries,
                    block.as_ref(),
                    true,
                );
            }
            if scope.try_finish() {
                return Ok(TaskAnswer::with_evidence(
                    turn.content,
                    None,
                    &research_queries,
                    &research_material,
                ));
            }
            cancel.check()?;
            continue;
        }

        messages_for_turn(&mut messages, &mut turn);
        // A model may batch a click, text input and finish based on the old
        // screen. Acknowledge each skipped ID so the next turn can replan.
        let mut observed = false;
        for call in &turn.calls {
            cancel.wait_for_route();
            cancel.check()?;
            if scope.superseded() {
                messages.push(
                    json!({"role":"tool","tool_call_id":call.id,"content":"未执行：用户已更新意图，旧动作失效。"}),
                );
                continue;
            }

            if call.name == "update_plan" {
                // 计划只能影响展示。不更新桌面观察、写入证明或阻塞状态。
                let plan = call.args["steps"].as_array().filter(|steps| {
                    (1..=6).contains(&steps.len())
                        && steps.iter().all(|s| {
                            s.as_str().is_some_and(|s| {
                                !s.trim().is_empty() && s.chars().count() <= 32 && !s.chars().any(char::is_control)
                            })
                        })
                });
                let receipt = if let Some(steps) = plan {
                    for (i, step) in steps.iter().enumerate() {
                        log(
                            &format!("计划 · {}/{}", i + 1, steps.len()),
                            step.as_str().unwrap().trim(),
                        );
                    }
                    "已展示计划，尚未执行。请按实际观察继续。"
                } else {
                    "未展示。请输入 1 至 6 项单行计划，每项不超过 32 字。"
                };
                messages.push(json!({"role":"tool","tool_call_id":call.id,"content":receipt}));
                continue;
            }
            if scoped_lookup
                && matches!(
                    call.name.as_str(),
                    "browser_search" | "web_search" | "read_page" | "open_url"
                )
            {
                messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"未执行。请在指定应用或目录内查找，勿使用外部搜索。"}));
                continue;
            }

            if observed && (window_tool(&call.name) || call.name == "finish") {
                messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"未执行。上一调用产生了新的窗口观察，请在下一轮核实并重新决定。"}));
                continue;
            }
            observed |= window_tool(&call.name);
            if let Some(state) = &block {
                let denied = if blocked_for(&call.name, state) {
                    "未执行：桌面能力已阻塞，剩余桌面动作已熔断。"
                } else {
                    "未执行：桌面能力已阻塞，本轮不再执行其他工具。"
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": denied
                }));
                if !block_can_request_recovery(state) {
                    return finish_blocked(state, &research_material, &research_queries, log);
                }
                continue;
            }
            if matches!(call.name.as_str(), "open_app" | "find_apps")
                && let Some(error) = guarded_app_error(goal, &call.name, &call.args)
            {
                log("智能体 · 阻塞", "app_resolution · 禁止猜测相似应用（护栏）");
                let state = BlockState {
                    code: CapabilityBlock::AppResolution,
                    reason: error,
                    background_attempted: true,
                    background_result: None,
                    window_recovery_attempted: false,
                    observation_visual_recovery_attempted: false,
                };
                return finish_blocked(&state, &research_material, &research_queries, log);
            }

            if call.name == "finish" {
                if tools.needs_verification() {
                    if verification_requested {
                        return finish_partial_or_error(
                            ui_error
                                .as_deref()
                                .unwrap_or("动作已提交，但未核实结果，已停止以避免重复操作"),
                            &research_material,
                            &research_queries,
                            block.as_ref(),
                            true,
                        );
                    }
                    messages.push(json!({"role":"tool","tool_call_id":call.id,"content":PENDING_ACTION_HINT}));
                    verification_requested = true;
                    continue;
                }
                if let Some(e) = ui_error {
                    return finish_partial_or_error(&e, &research_material, &research_queries, block.as_ref(), false);
                }
                let summary = call.args["summary"]
                    .as_str()
                    .or_else(|| call.args["answer"].as_str())
                    .unwrap_or("")
                    .trim();
                if summary.is_empty() {
                    return finish_error_or_preserve(
                        "回复为空",
                        &research_material,
                        &research_queries,
                        block.as_ref(),
                        tools.needs_verification(),
                    );
                }

                if enter_claim(summary) && !enter_observed {
                    if enter_claim_nudged {
                        return finish_error_or_preserve(
                            "总结声称按了回车，但本轮没有成功执行 Return/Enter",
                            &research_material,
                            &research_queries,
                            block.as_ref(),
                            tools.needs_verification(),
                        );
                    }
                    enter_claim_nudged = true;
                    log("智能体 · 提醒", "总结包含未执行的回车动作");
                    messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"总结里声称按了回车，但本轮没有成功的 Return/Enter 调用。请删除虚假描述、执行真实按键，或如实说明没有按回车；不要改变已经完成的输入。"}));
                    continue;
                }
                if scope.try_finish() {
                    return Ok(TaskAnswer::with_evidence(
                        summary.to_owned(),
                        None,
                        &research_queries,
                        &research_material,
                    ));
                }
                cancel.check()?;
                messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"未结束：用户更新了意图，请结合新要求继续。"}));
                continue;
            }

            if matches!(call.name.as_str(), "browser_search" | "web_search" | "read_page")
                && let Some((_, _, prior)) = seen_research
                    .iter()
                    .find(|(name, args, _)| name == &call.name && args == &call.args)
            {
                log("智能体 · 提醒", "跳过重复的搜索或读取");
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": format!("该调用在本任务中已执行过，未重复执行。{prior}。请勿重复同一搜索或读取：换关键词、换页面中实际出现的链接，或基于已有结果直接回答/finish。")
                }));
                continue;
            }

            if matches!(
                call.name.as_str(),
                crate::documents::workbook::TOOL | crate::documents::workbook::TABLE_TOOL
            ) {
                log(
                    "智能体 · 调用",
                    &format!("{} {}", call.name, json!({"title":call.args["title"]})),
                );
            } else {
                log(
                    "智能体 · 调用",
                    &format!("{} {}", call.name, short(&call.args.to_string())),
                );
            }
            let revision = tools.view_revision();
            let signature = (&call.name, &call.args, revision);
            let duplicate = last_ui
                .as_ref()
                .is_some_and(|(name, args, rev)| (name, args, *rev) == signature);
            let cached_failure = if duplicate {
                None
            } else {
                failed_calls.find(&call.name, &call.args, revision)
            };
            if !duplicate
                && matches!(call.name.as_str(), "type_text" | "ui_type")
                && has_partial_result_material(&research_material, &research_queries)
            {
                log("智能体 · 阶段", "资料已生成 · 正在写入目标应用");
            }
            // The explicit-app guard above returns before dispatch. Keeping
            // this branch focused on duplication makes it impossible for a
            // guarded call to have a side effect through an alternate path.
            let needed_verification = tools.needs_verification();
            let outcome = if duplicate {
                repeats += 1;
                if repeats >= 2 {
                    log("智能体 · 结果", "工具执行失败：已阻止重复操作，本步未提交");
                    return finish_error_or_preserve(
                        "连续重复相同操作，未再次提交。请核对目标窗口",
                        &research_material,
                        &research_queries,
                        block.as_ref(),
                        tools.needs_verification(),
                    );
                }
                Err("已阻止重复操作，请先核实结果或换一种办法".into())
            } else if let Some(cached) = cached_failure {
                log("智能体 · 提醒", "跳过未提交且确定性失败的重复调用");
                Err(format!(
                    "该完全相同调用未提交且确定性失败，未重复执行（{}）。请修改参数、目标或换策略。",
                    cached.error
                ))
            } else if matches!(call.name.as_str(), "browser_search" | "web_search") {
                crate::services::research::validate_query(call.args["query"].as_str().unwrap_or(""))
                    .and_then(|()| tools.call(&call.name, &call.args, &scope))
            } else {
                tools.call(&call.name, &call.args, &scope)
            };
            if let Err(error) = &outcome {
                if error.starts_with(crate::conversation::session::events::CHECKPOINT_BLOCK) {
                    return Err(error.clone());
                }
            }
            // The fixed write-protection marker is a turn-wide barrier. Check
            // both success and error receipts so a tool can never smuggle the
            // marker through Ok and let the model observe, research or finish.
            // A high-impact action stopped at the confirmation gate. The
            // user decides; the model may not retry around it, so the turn
            // closes as waiting for the user with the request spelled out.
            if let Err(error) = &outcome
                && let Some(message) = error.strip_prefix(crate::desktop::approval::MARKER)
            {
                let message = message.trim();
                log("智能体 · 确认", message);
                return Ok(TaskAnswer {
                    source: None,
                    outcome: TaskOutcome::WaitingForUser,
                    text: message.to_owned(),
                });
            }
            if matches!(&outcome, Ok(text) if write_protection_error(text))
                || matches!(&outcome, Err(error) if write_protection_error(error))
            {
                log("智能体 · 结果", &format!("工具执行失败：{WRITE_PROTECTION_BLOCK}"));
                return Err(WRITE_PROTECTION_BLOCK.into());
            }
            if !duplicate && cached_failure.is_none() {
                match (&outcome, tools.last_call_dispatched()) {
                    (Ok(_), _) => failed_calls.clear(&call.name, &call.args),
                    (Err(error), Some(false)) if cacheable_unsubmitted_failure(error) => {
                        failed_calls.record(&call.name, &call.args, revision, error);
                    }
                    _ => {}
                }
            }
            cancel.check()?;
            if scope.superseded() {
                messages[0]["content"] = json!(SYSTEM);
                tools_schema = schemas();

                // Keep any available receipt. Never assume a cancelled
                // mutating call had no effect or replay it automatically.
                let may_have_mutated = ui_action(&call.name)
                    || matches!(
                        call.name.as_str(),
                        "open_app"
                            | "open_url"
                            | "browser_search"
                            | "open_file"
                            | "open_folder"
                            | "switch_window"
                            | "write_desktop_file"
                            | "copy_file"
                            | "move_file"
                            | "rename_file"
                            | "create_folder"
                            | "delete_file"
                            | crate::documents::workbook::TOOL
                            | crate::documents::workbook::TABLE_TOOL
                            | crate::documents::presentation::TOOL
                            | crate::documents::workbook_edit::TOOL
                            | crate::documents::workbook_edit::EDIT_TOOL
                            | crate::documents::word::TOOL
                    );
                tools.intent_changed(may_have_mutated);
                let receipt = match outcome {
                    Ok(text) => format!(
                        "旧意图已更新；已有执行回执：{}。先核对当前实际状态，不要重放动作。",
                        take_chars(&text, 1600)
                    ),
                    Err(_) => {
                        "旧意图已更新，工具已停止等待；此前动作可能已提交，请先核对当前实际状态，不得自动重放。".into()
                    }
                };
                messages.push(json!({"role":"tool","tool_call_id":call.id,"content":receipt}));
                log("智能体 · 提醒", "旧意图执行已中断，重新观察后继续");
                continue;
            }
            if call.name == "screen_task"
                && let Err(error) = &outcome
                && let Some(reason) = error.strip_prefix(VISUAL_STOP)
            {
                log("智能体 · 结果", &format!("工具执行失败：{}", short(reason)));
                let text = finish_partial_or_error(
                    reason,
                    &research_material,
                    &research_queries,
                    block.as_ref(),
                    tools.needs_verification(),
                )
                .map_or_else(|error| error, |answer| answer.text);
                return Ok(TaskAnswer {
                    source: None,
                    outcome: TaskOutcome::NeedsReview,
                    text,
                });
            }
            if !duplicate
                && (ui_action(&call.name) || matches!(call.name.as_str(), "open_app" | "open_url" | "browser_search"))
            {
                repeats = 0;
                last_ui = Some((call.name.clone(), call.args.clone(), revision));
            }
            // Read-only observations do not reset a failed action streak.
            // Different guessed labels or coordinates may fail in exactly
            // the same way; do not let those variations consume all 40 turns.
            if ui_action(&call.name) {
                if outcome.is_err() {
                    failed_mutations += 1;
                } else if !tools.needs_verification() {
                    failed_mutations = 0;
                }
                if failed_mutations >= 4 {
                    let problem = outcome.as_ref().err().map_or("动作结果未核实", String::as_str);
                    log(
                        "智能体 · 结果",
                        &format!("工具执行失败：{}", short(problem.lines().next().unwrap_or(problem))),
                    );
                    return finish_partial_or_error(
                        &format!("连续界面操作无法完成，已停止继续尝试。最近问题：{}", short(problem)),
                        &research_material,
                        &research_queries,
                        block.as_ref(),
                        tools.needs_verification(),
                    );
                }
            }
            if window_tool(&call.name) {
                if let Err(e) = &outcome {
                    ui_error = Some(short(e.lines().next().unwrap_or(e)));
                } else if call.name != "ui_inspect" || (needed_verification && !tools.needs_verification()) {
                    ui_error = None;
                }
            } else if outcome.is_ok() && call.name == "write_desktop_file" {
                ui_error = None;
            }

            if matches!(
                call.name.as_str(),
                crate::documents::workbook::TOOL
                    | crate::documents::workbook::TABLE_TOOL
                    | crate::documents::presentation::TOOL
                    | crate::documents::workbook_edit::TOOL
                    | crate::documents::workbook_edit::EDIT_TOOL
                    | crate::documents::word::TOOL
            ) && (outcome.is_ok())
                && scope.try_finish()
            {
                match &outcome {
                    Ok(receipt) => log("智能体 · 结果", &short(receipt)),
                    Err(error) => log("智能体 · 结果", &format!("工具执行失败：{}", short(error))),
                }
                if call.name == crate::documents::presentation::TOOL && tools.needs_verification() {
                    return outcome.map(|text| TaskAnswer {
                        source: None,
                        outcome: TaskOutcome::Partial,
                        text,
                    });
                }
                return outcome.map(TaskAnswer::completed);
            }
            let mut current_browser_research = false;
            let succeeded = tool_succeeded(&outcome);
            if !duplicate && succeeded {
                if matches!(call.name.as_str(), "browser_search" | "web_search")
                    && let Some(query) = call.args["query"]
                        .as_str()
                        .map(str::trim)
                        .filter(|query| !query.is_empty())
                    && !research_queries.iter().any(|seen| seen == query)
                {
                    research_queries.push(query.to_owned());
                }
                let content = research_content(&call.name, &outcome);
                if let Some(content) = content.as_ref()
                    && !content.trim().is_empty()
                {
                    if !research_material.is_empty() {
                        research_material.push('\n');
                    }
                    research_material.push_str(&content);
                }
                if enter_pressed(call, &outcome) {
                    enter_observed = true;
                }
                let browser_content =
                    content.is_some() && matches!(call.name.as_str(), "browser_search" | "screen_read" | "ui_scroll");

                current_browser_research = browser_content;
            }
            if matches!(call.name.as_str(), "browser_search" | "web_search" | "read_page") && !duplicate {
                let prior = match &outcome {
                    Ok(text) => format!("先前结果：{}", take_chars(text, 1200)),
                    Err(e) => format!("先前失败：{e}"),
                };
                seen_research.push((call.name.clone(), call.args.clone(), prior));
            }

            if let Err(error) = &outcome
                && let Some(code) = capability_block(error)
            {
                let reason = error.lines().next().unwrap_or(error).trim().to_owned();
                log(
                    "智能体 · 阻塞",
                    &format!("{} · {}（阶段记录）", code.label(), call.name),
                );
                block = Some(BlockState {
                    code,
                    reason,
                    background_attempted: false,
                    background_result: None,
                    window_recovery_attempted: false,
                    observation_visual_recovery_attempted: false,
                });
            }

            let search_read = browser_search_read(&outcome);
            let outcome_is_ok = outcome.is_ok();
            let observation = match outcome {
                Ok(text) => text,
                Err(e) if e == "已取消" => return Err(e),
                Err(e) => format!("工具执行失败：{e}"),
            };
            let observation = if call.name == "browser_search" && outcome_is_ok && !search_read {
                format!(
                    "{observation}\n（搜索已提交，页面正文尚未核实。若用户只要求打开浏览器搜索，可报告提交结果；若需回答或整理资料，须先读取并核实页面内容。）"
                )
            } else {
                observation
            };
            let mut observation = if observation.chars().count() > OBSERVATION_LIMIT {
                let mut cut: String = observation.chars().take(OBSERVATION_LIMIT).collect();
                cut.push_str("…（内容过长已截断）");
                cut
            } else {
                observation
            };
            if current_browser_research {
                observation.push('\n');
                observation.push_str(BROWSER_EVIDENCE_HINT);
            }
            // Control metadata is transient. Keep it out of transcript/history.
            let report = observation.split("\n窗口观察：").next().unwrap_or_default();
            log("智能体 · 结果", &short(report));
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": observation
            }));
        }
        if let Some(state) = &block {
            if !block_can_request_recovery(state) {
                while let Some(extra) = inbox() {
                    if !extra.trim().is_empty() {
                        log("智能体 · 补充", &short(&extra));
                    }
                }
                return finish_blocked(state, &research_material, &research_queries, log);
            }
        }
    }
    // Never drop everything silently: let the model answer from what it saw.
    cancel.check()?;
    if let Some(state) = &block {
        return finish_blocked(state, &research_material, &research_queries, log);
    }
    if tools.needs_verification() {
        return finish_partial_or_error(
            "仍有已提交动作的结果未核实，已停止以避免重复操作",
            &research_material,
            &research_queries,
            block.as_ref(),
            true,
        );
    }

    budget::wrap_up(
        brain,
        tools,
        goal,
        cancel,
        inbox,
        log,
        &messages,
        &research_material,
        &research_queries,
    )
}

#[cfg(test)]
mod model_first_tests;
