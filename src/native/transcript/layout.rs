// [INPUT]: 消息块尺寸和滚动位置。
// [OUTPUT]: 布局消息并更新并行回复。
// [POS]: 由 native/transcript.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl Transcript {
    pub(super) unsafe fn relayout(&mut self, follow: bool) {
        if self.replaying {
            return;
        }
        let mut y = 2.;
        let mut prev: Option<u8> = None; // 0 user, 1 assistant, 2 activity
        for i in 0..self.blocks.len() {
            let kind = match &self.blocks[i] {
                Block::Header { .. } => 3,
                Block::User(_) => 0,
                Block::Assistant(_) => 1,
                Block::Activity(_) => 2,
            };
            if let Some(prev_kind) = prev {
                y += match (prev_kind, kind) {
                    (3, _) => 5.,
                    (0, 0) => 12.,
                    (0, 1) => 11.,
                    (0, 2) => 10.,
                    (1, 0) => 16.,
                    (1, 1) => 12.,
                    (1, 2) => 11.,
                    (2, 0) => 13.,
                    (2, 1) => 11.,
                    _ => 9.,
                };
            }
            match &mut self.blocks[i] {
                Block::Header { view, text, .. } => {
                    let h = if text.is_empty() { 20. } else { 40. };
                    let _: () = msg_send![*view,setFrame:rect(PAD_X,y,CONTENT_W,h)];
                    y += h;
                }
                Block::User(u) => {
                    let max_bubble = CONTENT_W * 0.82;
                    let max_text = max_bubble - 28.;
                    let attr = plain_attr(&u.text, BODY, 0., rgb(255, 255, 255), 3.);
                    let ts = measure_attr(&attr, max_text);
                    let bw = (ts.width + 28. + 2.).min(max_bubble).max(40.);
                    let bh = (ts.height + 17.).max(32.);
                    // Keep the bubble, gap and copy button in one tracking area.
                    let bx = COPY_W + 8.;
                    let _: () = msg_send![u.view,setFrame:rect(PAD_X+CONTENT_W-bw-bx,y,bw+bx,bh)];
                    let _: () = msg_send![u.copy,setFrame:rect(0.,(bh-COPY_H)/2.,COPY_W,COPY_H)];
                    let _: () = msg_send![u.bubble, setFrame: rect(bx, 0., bw, bh)];
                    let _: () = msg_send![u.gradient, setFrame: rect(0., 0., bw, bh)];
                    let _: () = msg_send![u.label, setFrame: rect(bx + 14., 8.5, bw - 28. + 2., ts.height + 2.)];
                    u.y = y;
                    u.h = bh;
                    y += bh;
                }
                Block::Assistant(a) => {
                    let attr = markdown_attr(&a.text);
                    let ts = if a.text.trim().is_empty() {
                        NSSize::new(0., 17.)
                    } else {
                        measure_attr(&attr, CONTENT_W)
                    };
                    let top = 0.;
                    // Markdown already includes a trailing line. Leave space above the tags.
                    let meta_y = top + ts.height - 5.;
                    let h = if a.meta { meta_y + 24. } else { top + ts.height + 2. };
                    let _: () = msg_send![a.view, setFrame: rect(PAD_X, y, CONTENT_W, h)];
                    let _: () = msg_send![a.label, setFrame: rect(0., top, CONTENT_W, ts.height + 4.)];
                    if a.meta {
                        for tag in &a.footer {
                            let frame: NSRect = msg_send![*tag, frame];
                            let _: () = msg_send![*tag,setFrameOrigin:NSPoint::new(frame.origin.x,meta_y)];
                        }
                        let _: () = msg_send![
                            a.copy,
                            setFrame: rect(CONTENT_W - COPY_W, meta_y, COPY_W, COPY_H)
                        ];
                    }
                    if !a.text.trim().is_empty() {
                        style_label(a.label, &attr);
                    }
                    a.y = y;
                    a.h = h;
                    y += h;
                }
                Block::Activity(act) => {
                    let flat = !act.running && !act.interrupted && act.steps.len() == 1;
                    let show_steps = flat || act.expanded || act.running;
                    let inner_w = CONTENT_W - CARD_PAD_X * 2.;
                    let card_h = if flat {
                        22.
                    } else {
                        let rows = if show_steps {
                            act.steps.len() as f64 * STEP_H + 2.
                        } else {
                            0.
                        };
                        CARD_PAD_Y * 2. + HEADER_H + rows
                    };
                    let _: () = msg_send![act.view, setFrame: rect(PAD_X, y, CONTENT_W, card_h)];
                    if flat {
                        let _: () = msg_send![act.header, setHidden: Bool::new(true)];
                        let _: () = msg_send![act.dot, setHidden: Bool::new(true)];
                    } else {
                        let _: () = msg_send![act.header, setHidden: Bool::new(false)];
                        let _: () = msg_send![act.dot, setHidden: Bool::new(false)];
                        let _: () =
                            msg_send![act.dot, setFrame: rect(CARD_PAD_X, CARD_PAD_Y + (HEADER_H - 7.) / 2., 7., 7.)];
                        let _: () = msg_send![act.header, setFrame: rect(CARD_PAD_X + 14., CARD_PAD_Y, inner_w - 14., HEADER_H)];
                    }
                    let step_x = if flat { 2. } else { CARD_PAD_X + 3. };
                    let mut sy = if flat { 3. } else { CARD_PAD_Y + HEADER_H + 2. };
                    for step in &mut act.steps {
                        let visible = show_steps;
                        let _: () = msg_send![step.icon, setHidden: Bool::new(!visible)];
                        let _: () = msg_send![step.action, setHidden: Bool::new(!visible)];
                        let _: () = msg_send![step.detail, setHidden: Bool::new(!visible)];
                        if !visible {
                            continue;
                        }
                        let aw = measure_attr(&plain_attr(&step.action_text, STEP_SIZE, 0.30, text_muted(), 0.), 9999.)
                            .width;
                        let action_w = aw.min(inner_w - 60.);
                        let detail_x = step_x + 19. + action_w + 6.;
                        let detail_w = (CONTENT_W - CARD_PAD_X - 3. - detail_x).max(20.);
                        let _: () = msg_send![step.icon, setFrame: rect(step_x, sy + 3., 15., 15.)];
                        let _: () = msg_send![step.action, setFrame: rect(step_x + 19., sy + 1., action_w + 2., 18.)];
                        let _: () = msg_send![step.detail, setFrame: rect(detail_x, sy + 1., detail_w, 18.)];
                        step.y = sy;
                        sy += STEP_H;
                    }
                    act.y = y;
                    act.h = card_h;
                    y += card_h;
                }
            }
            prev = Some(kind);
        }
        self.height = y + 10.;
        self.apply_height();

        if follow {
            self.scroll_to_end();
        }
    }
    unsafe fn push_assistant(&mut self, text: String, streaming: bool) {
        let follow = self.at_bottom();
        self.ensure_header();
        let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 40.));
        let label = make_label(view, "", BODY, 0., ink(), false);
        let index = self.blocks.len();
        let copy = copy_button(view, self.delegate, index);
        let _: () = msg_send![copy, setHidden: Bool::YES];
        self.blocks.push(Block::Assistant(AssistantBlock {
            view,
            label,
            footer: Vec::new(),
            copy,
            text,
            meta: false,
            y: 0.,
            h: 40.,
            streaming,
        }));
        self.relayout(follow);
    }
    pub unsafe fn push(&mut self, who: &str, msg: &str) {
        let msg = msg.trim_end_matches('\n');
        if msg.trim().is_empty() {
            return;
        }
        // 旧版归档保持原样，只在展示时识别旧作者标签。
        let migrated = who.strip_prefix("WaLi").map(|suffix| format!("Oriwake{suffix}"));
        let who = migrated.as_deref().unwrap_or(who);
        match who {
            "你" => {
                let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 40.));
                let (b, g) = bubble(view);
                let l = make_label(view, msg, BODY, 0., rgb(255, 255, 255), false);
                let copy = copy_button(view, self.delegate, self.blocks.len());
                let _: () = msg_send![copy,setHidden:Bool::YES];
                let _: () = msg_send![copy,setToolTip:&*ns("复制发送的消息")];
                let _: () = msg_send![copy,setAccessibilityLabel:&*ns("复制发送的消息")];
                let info: Obj = msg_send![class!(NSDictionary),dictionaryWithObject:copy,forKey:&*ns("messageCopy")];
                let area: Allocated<AnyObject> = msg_send![class!(NSTrackingArea), alloc];
                let area: Retained<AnyObject> =
                    msg_send![area,initWithRect:NSRect::default(),options:0x281usize,owner:self.delegate,userInfo:info];
                let _: () = msg_send![view,addTrackingArea:&*area];
                self.blocks.push(Block::User(UserBlock {
                    view,
                    copy,
                    bubble: b,
                    gradient: g,
                    label: l,
                    text: msg.to_owned(),
                    y: 0.,
                    h: 40.,
                }));
                self.relayout(true);
            }
            "Oriwake" => {
                self.finish_activity();
                self.push_assistant(msg.to_owned(), false);
            }
            label
                if crate::desktop::outcome::TaskOutcome::from_label(label)
                    .is_some_and(|outcome| !outcome.is_success()) =>
            {
                // One arm for every non-success terminal state, so a new
                // outcome can never fall through to the generic step list.
                let outcome =
                    crate::desktop::outcome::TaskOutcome::from_label(label).expect("guarded by from_label above");
                self.push_step(
                    ToolView {
                        symbol: outcome.symbol().into(),
                        action: outcome.title().into(),
                        detail: String::new(),
                    },
                    State::Failed,
                );
                self.finish_activity();
                self.push_assistant(msg.to_owned(), false);
            }
            "Oriwake · 对话" => self.push_assistant(msg.to_owned(), false),
            "智能体 · 任务" => {}
            "智能体 · 调用" => {
                let (name, args) = msg.split_once(' ').unwrap_or((msg, ""));
                if name == "finish" {
                    // finish ends the turn; it is not a user-visible step.
                    return;
                }
                let tv = tool_view(name, args);
                self.push_step(tv, State::Running);
            }
            "智能体 · 结果" => {
                let failed = failed_note(msg);
                let Some(idx) = self.running_activity() else {
                    return;
                };
                let follow = self.at_bottom();
                if let Some(Block::Activity(act)) = self.blocks.get_mut(idx) {
                    let Some(step) = act.steps.iter_mut().rev().find(|s| s.state == State::Running) else {
                        return;
                    };
                    if failed {
                        step.state = State::Failed;
                        act.failed = true;
                        let clean = msg
                            .trim_start_matches("工具执行失败：")
                            .trim_start_matches("工具执行失败")
                            .trim();
                        let detail = clip(clean, 30);
                        let _: () = msg_send![step.detail, setStringValue: &*ns(&detail)];
                        step.inline_detail = detail;
                        step.inline = format!("{} {}", step.action_text, step.inline_detail);
                    } else {
                        step.state = State::Done;
                        let _: () = msg_send![step.detail, setStringValue: &*ns(&step.inline_detail)];
                    }
                    restyle_step(step);
                }
                self.refresh_activity(idx);
                self.relayout(follow);
            }
            "智能体 · 补充" => {
                self.push_step(
                    ToolView {
                        symbol: "sparkles",
                        action: "补充说明".into(),
                        detail: clip(msg, 26),
                    },
                    State::Info,
                );
            }
            "智能体 · 提醒" => {
                self.push_step(
                    ToolView {
                        symbol: "bell",
                        action: "继续完成".into(),
                        detail: clip(msg, 24),
                    },
                    State::Info,
                );
            }
            "已停止" => {
                let follow = self.at_bottom();
                let idx = match self.running_activity() {
                    Some(index) => index,
                    _ => {
                        self.ensure_header();
                        let act = self.make_activity(self.blocks.len());
                        self.blocks.push(Block::Activity(act));
                        self.blocks.len() - 1
                    }
                };
                if let Some(Block::Activity(act)) = self.blocks.get_mut(idx) {
                    act.failed = true;
                    act.running = false;
                    let step = make_step(
                        act.view,
                        ToolView {
                            symbol: "xmark.circle",
                            action: "已停止".into(),
                            detail: clip(msg, 26),
                        },
                        State::Failed,
                    );
                    act.steps.push(step);
                }
                self.refresh_activity(idx);
                self.relayout(follow);
            }
            _ => {
                let (symbol, action) = if let Some(rest) = who.strip_prefix("计划 · ") {
                    ("list.bullet", format!("执行计划 · {rest}"))
                } else {
                    match who {
                        "联网检索" => ("globe", "联网检索".into()),
                        "改口" => ("arrow.triangle.2.circlepath", "改口".into()),
                        "已暂停" => ("pause.circle", "已暂停".into()),
                        "继续任务" => ("play.circle", "继续任务".into()),
                        "队列" => ("text.append", "队列".into()),
                        "已定位" => ("scope", "已定位".into()),
                        "进度" => ("checkmark.circle", "进度".into()),
                        "等待授权" => ("lock.shield", "等待授权".into()),
                        "听写草稿 · 未发送" => ("mic.fill", "听写草稿".into()),
                        other => ("circle.fill", clip(other, 16)),
                    }
                };
                self.push_step(
                    ToolView {
                        symbol,
                        action,
                        detail: clip(msg, 34),
                    },
                    if matches!(who, "进度" | "已定位") {
                        State::Done
                    } else {
                        State::Info
                    },
                );
            }
        }
    }
    pub unsafe fn begin_assistant(&mut self) {
        self.finish_activity();
        self.push_assistant(String::new(), true);
    }
    pub(super) fn running_activity(&self) -> Option<usize> {
        self.blocks
            .iter()
            .rposition(|b| matches!(b, Block::Activity(a) if a.running))
    }
    pub(in crate::native) fn check_running_steps(&self, expected: usize) {
        let index = self
            .running_activity()
            .expect("activity was prematurely finished by dialogue");
        let Block::Activity(activity) = &self.blocks[index] else {
            unreachable!()
        };
        assert_eq!(activity.steps.len(), expected);
        assert!(!activity.interrupted);
    }
    pub(in crate::native) fn last_index(&self) -> usize {
        self.blocks.len().saturating_sub(1)
    }
    pub(in crate::native) unsafe fn begin_parallel(&mut self) -> usize {
        self.push_assistant(String::new(), true);
        self.last_index()
    }
    pub(in crate::native) unsafe fn parallel_delta(&mut self, index: usize, delta: &str) {
        let follow = self.at_bottom();
        if let Some(Block::Assistant(answer)) = self.blocks.get_mut(index)
            && answer.streaming
        {
            answer.text.push_str(delta);
        }
        self.relayout(follow);
    }
    pub(in crate::native) unsafe fn end_parallel(&mut self, index: usize, note: &str) {
        let follow = self.at_bottom();
        if let Some(Block::Assistant(answer)) = self.blocks.get_mut(index) {
            answer.streaming = false;
            answer.text.push_str(&format!("\n\n_{note}_"));
        }
        self.relayout(follow);
    }
    pub(in crate::native) unsafe fn finish_parallel(
        &mut self,
        index: usize,
        model: &str,
        usage: crate::services::model::Usage,
        elapsed: f64,
    ) {
        let follow = self.at_bottom();
        if let Some(Block::Assistant(answer)) = self.blocks.get_mut(index) {
            answer.streaming = false;
            answer.set_tags(&[format!(
                "并行对话 · {model} · {} · 输入 {} / 输出 {} tokens",
                format_elapsed(elapsed),
                usage.prompt,
                usage.completion
            )]);
        }
        self.session_prompt += usage.prompt;
        self.session_completion += usage.completion;
        self.update_summary();
        self.relayout(follow);
    }
    pub unsafe fn stream(&mut self, delta: &str) {
        let follow = self.at_bottom();
        let Some(Block::Assistant(a)) = self.blocks.last_mut() else {
            return;
        };
        if !a.streaming {
            return;
        }
        a.text.push_str(delta);
        self.relayout(follow);
    }
    pub unsafe fn finish_stream(&mut self) {
        let follow = self.at_bottom();
        match self.blocks.last_mut() {
            Some(Block::Assistant(a)) if a.streaming => {
                a.streaming = false;
                a.text = a.text.trim_end().to_owned();
            }
            _ => return,
        }
        self.relayout(follow);
    }
    pub unsafe fn interrupt_stream(&mut self, note: &str) {
        let follow = self.at_bottom();
        self.finish_activity();
        if let Some(Block::Assistant(a)) = self.blocks.last_mut()
            && a.streaming
        {
            a.streaming = false;
            a.text.push_str(&format!("\n\n_{note}_"));
            if !a.meta {
                a.set_tags(&["已停止".to_owned()]);
            }
        }
        self.relayout(follow);
    }
}
