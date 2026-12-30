// [INPUT]: Fixture与模型工具接口。
// [OUTPUT]: 执行兼容验收的多轮调用。
// [POS]: 由 harness/legacy.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl Fixture<'_> {
    pub(super) fn run(
        mut self,
        brain: &mut impl Brain,
        tools: &mut impl Tools,
        goal: &str,
        cancel: &Cancel,
        inbox: &mut dyn FnMut() -> Option<String>,
        log: &mut dyn FnMut(&str, &str),
    ) -> Result<TaskAnswer, String> {
        let mut last_ui = None;
        let mut repeats = 0;
        let mut failed_mutations = 0;
        let mut last_window_read = None;
        let mut browser_guided = false;
        let mut seen_research: Vec<(String, Value, String)> = Vec::new();
        let mut failed_calls = FailedCallCache::default();
        for step in 1..=MAX_STEPS {
            let remaining = MAX_STEPS - step + 1;
            if remaining == 6 {
                self.messages.push(json!({
                "role": "user",
                "content": "（执行进度提醒，不是用户新要求）剩余约 6 步：资料够用就尽快调用 finish；需要保存桌面文件就先保存；不要继续猜测网址或重复搜索同一关键词。"
            }));
            }
            if remaining == 2 {
                self.messages.push(json!({
                "role": "user",
                "content": "（执行进度提醒，不是用户新要求）仅剩 2 步：停止新的搜索和读取，下一步直接调用 finish，按已获得的结果作答并说明未核实之处。"
            }));
            }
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
                self.open_powerpoint = false;
                self.browser_seed = None;
                if self.bound.is_none() && !self.deck_delivery && self.browser_answer.is_none() {
                    self.messages[0]["content"] = json!(SYSTEM);
                    self.tools_schema = schemas();
                    self.compact_tools = false;
                }
                log("智能体 · 补充", &short(&extra));
                self.messages.push(json!({
                "role": "user",
                "content": format!("用户在你执行期间补充说：{extra}（不要放弃原本的目标，先判断这句话是补充、纠正还是闲聊）")
            }));
            }
            if let Some(state) = &self.block
                && (self.bound.is_some() || !block_can_request_recovery(state))
            {
                return finish_blocked(state, &self.research_material, &self.research_queries, log);
            }
            let offline = self.example.is_some();
            let opening_powerpoint = std::mem::take(&mut self.open_powerpoint);
            let initial_browser_action = self.browser_seed.is_some();
            let mut turn = if opening_powerpoint {
                Turn {
                    content: String::new(),
                    continuation: None,
                    calls: vec![Call {
                        id: "local_open_powerpoint".into(),
                        name: "open_app".into(),
                        args: json!({"name":"Microsoft PowerPoint"}),
                    }],
                }
            } else if let Some(call) = self.browser_seed.take() {
                Turn {
                    content: String::new(),
                    continuation: None,
                    calls: vec![call],
                }
            } else if let Some(args) = self.example.take() {
                Turn {
                    content: String::new(),
                    continuation: None,
                    calls: vec![Call {
                        id: "local_chart".into(),
                        name: crate::documents::workbook::TOOL.into(),
                        args,
                    }],
                }
            } else {
                if self.block.is_some() && self.compact_tools {
                    self.tools_schema = browser_research_schemas();
                    self.compact_tools = false;
                }
                compact_control_history(&mut self.messages);
                compact_text_read_history(&mut self.messages);
                tools.before_model(&scope);
                let decision = brain.turn_scoped(&self.messages, &self.tools_schema, &scope);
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
                if self.bound.is_none() && !self.deck_delivery && self.browser_answer.is_none() {
                    self.messages[0]["content"] = json!(SYSTEM);
                    self.tools_schema = schemas();
                    self.compact_tools = false;
                }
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
                if let Some(reasoning) = turn.continuation {
                    message["reasoning_content"] = json!(reasoning);
                }
                self.messages.push(message);
                for call in &turn.calls {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":"未执行：收到用户补充，请结合完整原目标重新决定下一步。"}));
                }
                for extra in extras {
                    log("智能体 · 补充", &short(&extra));
                    self.messages.push(json!({"role":"user","content":extra}));
                }
                continue;
            }
            if let Some(state) = self.block.take() {
                if let Some(failure) = recovery::recover(
                    state,
                    turn,
                    goal,
                    self.scoped_lookup,
                    tools,
                    &scope,
                    cancel,
                    &mut self.messages,
                    log,
                )? {
                    return finish_blocked(&failure, &self.research_material, &self.research_queries, log);
                }
                self.ui_error = None;
                continue;
            }

            if turn.calls.is_empty()
                || ((self.chart || self.table_delivery || self.deck_delivery || self.word_delivery)
                    && !self.chart_created
                    && turn.calls.iter().all(|call| call.name == "finish"))
            {
                if let Some(answer) = self.finish_turn(&turn, tools, &scope, cancel, log)? {
                    return Ok(answer);
                }
                continue;
            }
            if self.markdown {
                for call in &mut turn.calls {
                    if call.name == "write_desktop_file" {
                        call.args["ext"] = json!("md");
                    }
                }
            }
            messages_for_turn(&mut self.messages, &mut turn);
            // 每个跳过的工具调用也需要对应回执。
            let mut observed = false;
            for call in &turn.calls {
                cancel.check()?;
                if scope.superseded() {
                    self.messages.push(
                        json!({"role":"tool","tool_call_id":call.id,"content":"未执行：用户已更新意图，旧动作失效。"}),
                    );
                    continue;
                }
                if let Some((tool, _)) = self.bound
                    && call.name != tool
                {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":format!("未执行。已提供上轮资料，请直接调用 {tool}。")}));
                    continue;
                }
                if self.scoped_lookup
                    && matches!(
                        call.name.as_str(),
                        "browser_search" | "web_search" | "read_page" | "open_url"
                    )
                {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"未执行。请在指定应用或目录内查找，勿使用外部搜索。"}));
                    continue;
                }
                if self.browser_answer.is_some()
                    && !initial_browser_action
                    && !matches!(call.name.as_str(), "screen_read" | "read_page" | "finish")
                {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":"本轮接着读取已有的搜索页面，请用现有资料回答。"}));
                    continue;
                }
                if self.deck_delivery && !opening_powerpoint && !powerpoint_tool(&call.name) {
                    self.messages.push(json!({
                        "role":"tool", "tool_call_id":call.id,
                        "content":"未执行。请使用当前提供的资料工具或 create_powerpoint 交付演示文稿。"
                    }));
                    continue;
                }
                if observed && (window_tool(&call.name) || call.name == "finish") {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,"content":"未执行。上一调用产生了新的窗口观察，请在下一轮核实并重新决定。"}));
                    continue;
                }
                observed |= window_tool(&call.name);
                if let Some(state) = &self.block {
                    let denied = if blocked_for(&call.name, state) {
                        "未执行：桌面能力已阻塞，剩余桌面动作已熔断。"
                    } else {
                        "未执行：桌面能力已阻塞，本轮不再执行其他工具。"
                    };
                    self.messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": denied
                    }));
                    if !block_can_request_recovery(state) {
                        return finish_blocked(state, &self.research_material, &self.research_queries, log);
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
                    return finish_blocked(&state, &self.research_material, &self.research_queries, log);
                }
                if (self.chart || self.table_delivery || self.deck_delivery)
                    && !self.chart_created
                    && call.name == "finish"
                {
                    self.messages
                        .push(json!({"role":"tool","tool_call_id":call.id,"content":"尚未收到请求文件的保存回执"}));
                    continue;
                }
                if call.name == "finish" {
                    if let Some(answer) = self.finish_call(call, tools, &scope, cancel, log)? {
                        return Ok(answer);
                    }
                    continue;
                }
                if call.name == "web_search" && self.browser_first && !self.browser_used && !browser_guided {
                    browser_guided = true;
                    log("智能体 · 提醒", "搜索请求优先使用电脑浏览器");
                    self.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": "用户要求搜索或查看网页信息，应在电脑上的浏览器里进行：请先调用 browser_search 打开默认浏览器搜索该关键词，再用 screen_read 读取结果或读取页面中实际出现的链接；不要只调用 web_search 在后台搜索。"
                }));
                    continue;
                }
                if matches!(call.name.as_str(), "browser_search" | "web_search" | "read_page")
                    && let Some((_, _, prior)) = seen_research
                        .iter()
                        .find(|(name, args, _)| name == &call.name && args == &call.args)
                {
                    log("智能体 · 提醒", "跳过重复的搜索或读取");
                    self.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": format!("该调用在本任务中已执行过，未重复执行。{prior}。请勿重复同一搜索或读取：换关键词、换页面中实际出现的链接，或基于已有结果直接回答/finish。")
                }));
                    continue;
                }
                if call.name == crate::documents::workbook::TABLE_TOOL
                    && self.browser_first
                    && !self.browser_evidence
                    && !has_partial_result_material(&self.research_material, &self.research_queries)
                {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":"未创建表格。请先用 browser_search 或 web_search 取得用户要求的资料，再调用 create_excel_table。"}));
                    continue;
                }
                if self.table_delivery
                    && !matches!(
                        call.name.as_str(),
                        "browser_search"
                            | "screen_read"
                            | "web_search"
                            | "read_page"
                            | crate::documents::workbook::TABLE_TOOL
                    )
                {
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":"本轮交付新工作簿，请收集资料后调用 create_excel_table。"}));
                    continue;
                }
                if self.browser_used
                    && call.name == "screen_read"
                    && last_window_read
                        .as_ref()
                        .is_some_and(|(args, rev)| args == &call.args && *rev == tools.view_revision())
                {
                    log("智能体 · 提醒", "跳过重复整窗读取");
                    self.messages.push(json!({"role":"tool","tool_call_id":call.id,
                    "content":"这一窗口已用相同参数读取过，只取得整窗 OCR，未核实网页正文。请读取已知链接、用后台搜索补充资料，或在页面实际变化后重新观察。"}));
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
                    && has_partial_result_material(&self.research_material, &self.research_queries)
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
                            &self.research_material,
                            &self.research_queries,
                            self.block.as_ref(),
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
                if call.name == crate::documents::workbook::TOOL && outcome.is_ok() {
                    self.chart_created = true;
                }
                if scope.superseded() {
                    if self.bound.is_none() && !self.deck_delivery && self.browser_answer.is_none() {
                        self.messages[0]["content"] = json!(SYSTEM);
                        self.tools_schema = schemas();
                        self.compact_tools = false;
                    }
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
                            "旧意图已更新，工具已停止等待；此前动作可能已提交，请先核对当前实际状态，不得自动重放。"
                                .into()
                        }
                    };
                    self.messages
                        .push(json!({"role":"tool","tool_call_id":call.id,"content":receipt}));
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
                        &self.research_material,
                        &self.research_queries,
                        self.block.as_ref(),
                        tools.needs_verification(),
                    )
                    .map_or_else(|error| error, |answer| answer.text);
                    return Ok(TaskAnswer {
                        source: None,
                        outcome: TaskOutcome::NeedsReview,
                        text,
                    });
                }
                if self.browser_used && call.name == "screen_read" && window_ocr_read(&outcome) {
                    last_window_read = Some((call.args.clone(), tools.view_revision()));
                } else if matches!(call.name.as_str(), "browser_search" | "open_url" | "ui_scroll") && outcome.is_ok() {
                    last_window_read = None;
                }
                if self.compact_tools
                    && call.name == "browser_search"
                    && tool_succeeded(&outcome)
                    && research_content("browser_search", &outcome).is_none()
                {
                    self.tools_schema = browser_research_schemas();
                    self.compact_tools = false;
                }
                if !duplicate
                    && (ui_action(&call.name)
                        || matches!(call.name.as_str(), "open_app" | "open_url" | "browser_search"))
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
                            &self.research_material,
                            &self.research_queries,
                            self.block.as_ref(),
                            tools.needs_verification(),
                        );
                    }
                }
                if window_tool(&call.name) {
                    if let Err(e) = &outcome {
                        self.ui_error = Some(short(e.lines().next().unwrap_or(e)));
                    } else if call.name != "ui_inspect" || (needed_verification && !tools.needs_verification()) {
                        self.ui_error = None;
                    }
                } else if outcome.is_ok() && call.name == "write_desktop_file" {
                    self.ui_error = None;
                }

                if matches!(
                    call.name.as_str(),
                    crate::documents::workbook::TOOL
                        | crate::documents::workbook::TABLE_TOOL
                        | crate::documents::presentation::TOOL
                        | crate::documents::workbook_edit::TOOL
                        | crate::documents::workbook_edit::EDIT_TOOL
                        | crate::documents::word::TOOL
                ) && (outcome.is_ok() || offline)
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
                if call.name == "write_desktop_file" && outcome.is_ok() {
                    self.wrote_file = true;
                }
                let mut current_browser_research = false;
                let mut current_delivery_evidence = Vec::new();
                let succeeded = tool_succeeded(&outcome);
                if !duplicate && succeeded {
                    current_delivery_evidence = delivered_text(call);
                    self.delivered_texts.extend(current_delivery_evidence.iter().cloned());
                }
                if !duplicate && succeeded {
                    if matches!(call.name.as_str(), "browser_search" | "web_search")
                        && let Some(query) = call.args["query"]
                            .as_str()
                            .map(str::trim)
                            .filter(|query| !query.is_empty())
                        && !self.research_queries.iter().any(|seen| seen == query)
                    {
                        self.research_queries.push(query.to_owned());
                    }
                    let content = research_content(&call.name, &outcome);
                    if let Some(content) = content.as_ref()
                        && !content.trim().is_empty()
                    {
                        if !self.research_material.is_empty() {
                            self.research_material.push('\n');
                        }
                        self.research_material.push_str(&content);
                    }
                    if enter_pressed(call, &outcome) {
                        self.enter_observed = true;
                    }
                    let browser_content = content.is_some()
                        && matches!(call.name.as_str(), "browser_search" | "screen_read" | "ui_scroll");
                    if self.browser_first {
                        let was_evidence = self.browser_evidence;
                        self.browser_evidence =
                            next_browser_evidence(self.browser_evidence, &call.name, succeeded, browser_content);
                        if !was_evidence && self.browser_evidence {
                            log("智能体 · 阶段", "已取得浏览器资料 · 正在整理交付");
                        }
                    }
                    current_browser_research = browser_content;
                }
                if matches!(call.name.as_str(), "browser_search" | "web_search" | "read_page") && !duplicate {
                    let prior = match &outcome {
                        Ok(text) => format!("先前结果：{}", take_chars(text, 1200)),
                        Err(e) => format!("先前失败：{e}"),
                    };
                    seen_research.push((call.name.clone(), call.args.clone(), prior));
                }
                if self.browser_first && visible_browser_call(&call.name, &call.args, outcome.is_ok()) {
                    self.browser_used = true;
                }
                if let Err(error) = &outcome
                    && let Some(code) = capability_block(error)
                {
                    let reason = error.lines().next().unwrap_or(error).trim().to_owned();
                    log(
                        "智能体 · 阻塞",
                        &format!("{} · {}（阶段记录）", code.label(), call.name),
                    );
                    self.block = Some(BlockState {
                        code,
                        reason,
                        background_attempted: false,
                        background_result: None,
                        window_recovery_attempted: false,
                        observation_visual_recovery_attempted: false,
                    });
                }
                if self.delivered_task
                    && self.browser_evidence
                    && !duplicate
                    && has_partial_result_material(&self.research_material, &self.research_queries)
                {
                    let current_substantiated = !current_delivery_evidence.is_empty()
                        && current_delivery_evidence.iter().all(|text| {
                            !delivery_unsubstantiated(text, &self.research_queries, &self.research_material)
                        });
                    let readback = if matches!(call.name.as_str(), "type_text" | "ui_type") {
                        exact_write_readback(&call.name, &outcome)
                    } else {
                        false
                    };
                    if current_substantiated
                        && readback
                        && let Some(summary) = automatic_delivery_summary(
                            goal,
                            &self.research_queries,
                            &self.research_material,
                            self.delivered_task,
                            readback,
                            tools.needs_verification(),
                            self.ui_error.as_deref(),
                            explicit_submit_request(goal),
                            self.block.is_some(),
                        )
                        && scope.try_finish()
                    {
                        log("智能体 · 阶段", "精确读回已验证，自动收口交付结果");
                        return Ok(TaskAnswer::completed(summary));
                    }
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
                        "{observation}\n（浏览器已打开搜索结果页。请用 screen_read 读取当前窗口文字，或读取页面中实际出现的链接；查阅后再回答。）"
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
                self.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": observation
                }));
            }
            if let Some(state) = &self.block {
                if !block_can_request_recovery(state) {
                    while let Some(extra) = inbox() {
                        if !extra.trim().is_empty() {
                            log("智能体 · 补充", &short(&extra));
                        }
                    }
                    return finish_blocked(state, &self.research_material, &self.research_queries, log);
                }
            }
        }
        // Never drop everything silently: let the model answer from what it saw.
        cancel.check()?;
        if let Some(state) = &self.block {
            return finish_blocked(state, &self.research_material, &self.research_queries, log);
        }
        if tools.needs_verification() {
            return finish_partial_or_error(
                "仍有已提交动作的结果未核实，已停止以避免重复操作",
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                true,
            );
        }
        if self.table_delivery || self.deck_delivery {
            return finish_error_or_preserve(
                if self.deck_delivery {
                    "任务已达到步数上限，尚未生成 PowerPoint 文件"
                } else {
                    "任务已达到步数上限，尚未生成 Excel 表格"
                },
                &self.research_material,
                &self.research_queries,
                self.block.as_ref(),
                false,
            );
        }
        budget::wrap_up(
            brain,
            tools,
            goal,
            cancel,
            inbox,
            log,
            &self.messages,
            &self.research_material,
            &self.research_queries,
        )
    }
}
