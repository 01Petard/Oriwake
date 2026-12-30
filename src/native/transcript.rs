// [INPUT]: 消息块与流式回复。
// [OUTPUT]: 展示计划、执行步骤和结果，分开统计实际动作。
// [POS]: 为 App 渲染消息和执行进度。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Conversation surface: clean bubbles for the user, plain markdown answers
// for Oriwake, and tool calls folded into one collapsible activity card per run.
use super::*;
use island::{group, ink, rgb};
use std::sync::OnceLock;
use std::time::Instant;

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

const DOC_W: f64 = 500.;
const VIEW_H: f64 = 252.;
const PAD_X: f64 = 8.;
const CONTENT_W: f64 = DOC_W - PAD_X * 2. - 8.;
const BODY: f64 = 13.;
const LINE_GAP: f64 = 4.;
const CARD_PAD_X: f64 = 10.;
const CARD_PAD_Y: f64 = 7.;
const HEADER_H: f64 = 24.;
const STEP_H: f64 = 21.;
const META_SIZE: f64 = 10.5;
const STEP_SIZE: f64 = 11.5;
const COPY_W: f64 = 64.;
const COPY_H: f64 = 21.;
fn blue() -> (u8, u8, u8) {
    (47, 107, 246)
}
unsafe fn text_muted() -> Obj {
    rgb(112, 116, 126)
}
unsafe fn text_faint() -> Obj {
    rgb(146, 150, 160)
}
unsafe fn danger() -> Obj {
    rgb(214, 74, 62)
}
unsafe fn wash_fill() -> Obj {
    rgb(246, 247, 249)
}
unsafe fn hairline() -> Obj {
    rgb(232, 234, 239)
}
unsafe fn success() -> Obj {
    rgb(28, 152, 96)
}
unsafe fn accent() -> Obj {
    rgb(blue().0, blue().1, blue().2)
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Info,
    Running,
    Done,
    Failed,
}

struct UserBlock {
    view: Obj,
    copy: Obj,
    bubble: Obj,
    gradient: Obj,
    label: Obj,
    text: String,
    y: f64,
    h: f64,
}

struct AssistantBlock {
    view: Obj,
    label: Obj,
    footer: Vec<Obj>,
    copy: Obj,
    text: String,
    meta: bool,
    y: f64,
    h: f64,
    streaming: bool,
}

struct Step {
    icon: Obj,
    action: Obj,
    detail: Obj,
    action_text: String,
    inline: String,
    inline_detail: String,
    state: State,
    symbol: &'static str,
    y: f64,
}

struct ActivityBlock {
    view: Obj,
    header: Obj,
    dot: Obj,
    steps: Vec<Step>,
    started: Option<Instant>,
    running: bool,
    interrupted: bool,
    expanded: bool,
    manual: bool,
    failed: bool,
    y: f64,
    h: f64,
}

enum Block {
    Header { view: Obj, summary: Obj, text: String },
    User(UserBlock),
    Assistant(AssistantBlock),
    Activity(ActivityBlock),
}

pub struct Transcript {
    pub scroll: Obj,
    pub(super) replaying: bool,
    doc: Obj,
    delegate: Obj,
    model: String,
    busy: bool,
    turn_at: Option<Instant>,
    session_prompt: u64,
    session_completion: u64,
    session_secs: f64,
    blocks: Vec<Block>,
    height: f64,
}

impl AssistantBlock {
    unsafe fn set_tags(&mut self, tags: &[String]) {
        for tag in self.footer.drain(..) {
            let _: () = msg_send![tag, removeFromSuperview];
        }
        let mut x = 0.;
        let mut widths: Vec<_> = tags
            .iter()
            .map(|s| measure_attr(&plain_attr(s, META_SIZE, 0.18, text_muted(), 0.), 9999.).width + 18.)
            .collect();
        let gap = 5.;
        let available = CONTENT_W - COPY_W - 10. - gap * (tags.len() - 1) as f64;
        if widths.len() == 3 {
            widths[1] = widths[1].min((available - widths[0] - widths[2]).max(42.));
        }
        for (i, (title, w)) in tags.iter().zip(widths).enumerate() {
            let tag = flip(self.view, rect(x, 0., w, COPY_H));
            let (bg, fg) = if i == 0 {
                (rgb(232, 243, 255), rgb(43, 96, 174))
            } else if i == 1 && tags.len() == 3 {
                (rgb(241, 238, 255), rgb(100, 78, 165))
            } else {
                (rgb(241, 244, 248), rgb(81, 98, 122))
            };
            chip_style(tag, bg, bg);
            let label = make_label(tag, title, META_SIZE, 0.18, fg, true);
            let _: () = msg_send![label,setFrame:rect(7.,3.5,w-14.,15.)];
            let _: () = msg_send![label,setToolTip:&*ns(title)];
            self.footer.push(tag);
            x += w + gap;
        }
        let _: () = msg_send![self.copy,setHidden:Bool::NO];
        self.meta = true;
    }
}

impl Transcript {
    pub unsafe fn build(chat: Obj, delegate: Obj) -> Self {
        let scroll: Retained<AnyObject> = msg_send![class!(NSScrollView), new];
        let scroll = add(chat, Retained::as_ptr(&scroll) as Obj, rect(18., 150., DOC_W, VIEW_H));
        let _: () = msg_send![scroll, setHasVerticalScroller: Bool::YES];
        let _: () = msg_send![scroll, setHasHorizontalScroller: Bool::NO];
        let _: () = msg_send![scroll, setAutohidesScrollers: Bool::YES];
        let _: () = msg_send![scroll, setDrawsBackground: Bool::NO];
        let _: () = msg_send![scroll, setBorderType: 0usize];
        let doc = new_flip(rect(0., 0., DOC_W, VIEW_H));
        let _: () = msg_send![scroll, setDocumentView: doc];
        Self {
            scroll,
            replaying: false,
            doc,
            delegate,
            model: String::new(),
            busy: false,
            turn_at: None,
            session_prompt: 0,
            session_completion: 0,
            session_secs: 0.,
            blocks: Vec::new(),
            height: 0.,
        }
    }
    fn elapsed(&self) -> f64 {
        self.turn_at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.)
    }
    // Steps and the final reply share one header in the scrolling document.
    unsafe fn ensure_header(&mut self) {
        if matches!(self.blocks.last(), Some(Block::Header { .. } | Block::Activity(_))) {
            return;
        }
        let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 20.));
        let avatar = gradient_avatar(view, 16.);
        let name = make_label(view, "Oriwake", 11., 0.38, text_muted(), true);
        let summary = make_label(view, "", 11., 0., text_muted(), true);
        let _: () = msg_send![avatar,setFrame:rect(0.,2.,16.,16.)];
        let _: () = msg_send![name,setFrame:rect(22.,1.5,60.,16.)];
        let _: () = msg_send![summary,setFrame:rect(0.,22.,CONTENT_W,16.)];
        let _: () = msg_send![summary,setHidden:Bool::YES];
        self.blocks.push(Block::Header {
            view,
            summary,
            text: String::new(),
        });
    }
    unsafe fn update_summary(&mut self) {
        let mut value = if self.busy {
            format!("本轮用时 {}", format_elapsed(self.elapsed()))
        } else {
            format!("累计处理 {}", format_elapsed(self.session_secs))
        };
        let total = self.session_prompt + self.session_completion;
        if total > 0 {
            value.push_str(&format!("  ·  会话累计 {} tokens", format_tokens(total)));
        }
        for block in self.blocks.iter_mut().rev() {
            match block {
                Block::User(_) => break,
                Block::Header { summary, text, .. } => {
                    if value != *text {
                        let _: () = msg_send![*summary,setStringValue:&*ns(&value)];
                        let _: () = msg_send![*summary,setTextColor:if self.busy {accent()} else {text_muted()}];
                        let _: () = msg_send![*summary,setHidden:Bool::NO];
                        *text = value;
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    pub unsafe fn start_busy(&mut self, model: &str) {
        if !model.trim().is_empty() {
            self.model = model.trim().to_owned();
        }
        self.busy = true;
        self.turn_at = Some(Instant::now());
        self.ensure_header();
        self.update_summary();
        self.relayout(true);
    }
    pub unsafe fn tick_busy(&mut self, _secs: f64) {
        if self.busy {
            self.update_summary();
        }
    }
    pub unsafe fn stop_busy(&mut self) {
        if !self.busy {
            return;
        }
        self.busy = false;
        if let Some(t) = self.turn_at.take() {
            self.session_secs += t.elapsed().as_secs_f64();
        }
        self.update_summary();
    }
    // Record usage for the answer that just finished: per-answer footer with
    // elapsed time, model, token split and a copy button.
    pub unsafe fn finish_answer(&mut self, model: &str, prompt: u64, completion: u64, secs: f64) {
        if !model.trim().is_empty() {
            self.model = model.trim().to_owned();
        }
        self.busy = false;
        self.turn_at = None;
        self.session_prompt += prompt;
        self.session_completion += completion;
        self.session_secs += secs;
        let follow = self.at_bottom();
        if let Some(Block::Assistant(a)) = self.blocks.last_mut()
            && !a.text.trim().is_empty()
        {
            let mut tags = vec![format!("耗时 {}", format_elapsed(secs))];
            if prompt + completion > 0 {
                if !self.model.is_empty() {
                    tags.push(self.model.clone());
                }
                tags.push(format!(
                    "输入 {}  ·  输出 {} tokens",
                    format_tokens(prompt),
                    format_tokens(completion)
                ));
            }
            a.set_tags(&tags);
        }
        self.update_summary();
        self.relayout(follow);
    }
    pub unsafe fn finish_local(&mut self, model: &str, secs: f64) {
        self.finish_answer(model, 0, 0, secs);
    }
    pub(super) unsafe fn check_answer_visible(&self, expected: &str) {
        let Some(Block::Assistant(answer)) = self.blocks.last() else {
            panic!("missing persistent task answer");
        };
        assert_eq!(answer.text, expected);
        assert_eq!(text(answer.label).trim_end(), expected);
        assert!(answer.h > 20.);
    }
    fn copy_target(&self, index: usize) -> Option<(Obj, &str)> {
        match self.blocks.get(index)? {
            Block::User(u) => Some((u.copy, &u.text)),
            Block::Assistant(a) => Some((a.copy, &a.text)),
            _ => None,
        }
    }
    // Exercise the same tracking data and copy payload without touching the system clipboard.
    pub(super) unsafe fn preview_hover(&self, expected: &str, entered: bool) {
        let Some(Block::User(u)) = self.blocks.first() else {
            panic!("missing preview message")
        };
        let areas: Obj = msg_send![u.view, trackingAreas];
        let area: Obj = msg_send![areas, firstObject];
        let info: Obj = msg_send![area, userInfo];
        assert!(island::copy_hover(info, entered));
        let hidden: Bool = msg_send![u.copy, isHidden];
        assert_ne!(hidden.as_bool(), entered);
        let index: isize = msg_send![u.copy, tag];
        assert_eq!(self.copy_target(index as usize), Some((u.copy, expected)));
        let button: NSRect = msg_send![u.copy, frame];
        let bubble: NSRect = msg_send![u.bubble, frame];
        assert!(button.origin.x + button.size.width < bubble.origin.x);
    }
    pub unsafe fn copy_answer(&mut self, index: usize) {
        let Some((button, text)) = self.copy_target(index) else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        let pb: Obj = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: () = msg_send![pb, clearContents];
        let ok: Bool = msg_send![
            pb,
            setString: &*ns(text),
            forType: &*ns("public.utf8-plain-text")
        ];
        if !ok.as_bool() {
            return;
        }
        let _: () = msg_send![button, setTitle: &*ns("已复制")];
        button_icon(button, "checkmark", 9., success());
        chip_style(button, rgb(235, 248, 241), rgb(198, 232, 214));
        let block = block2::RcBlock::new(move |timer: Obj| {
            let _: () = msg_send![timer, invalidate];
            super::dispatch(|app| app.reset_copy(index as isize));
        });
        let _: Obj = msg_send![
            class!(NSTimer),
            scheduledTimerWithTimeInterval: 1.6f64,
            repeats: Bool::NO,
            block: &*block
        ];
    }
    pub unsafe fn reset_copy(&mut self, index: usize) {
        if let Some((button, _)) = self.copy_target(index) {
            let _: () = msg_send![button, setTitle: &*ns("复制")];
            button_icon(button, "doc.on.doc", 9., text_muted());
            chip_style(button, wash_fill(), hairline());
        }
    }
    unsafe fn at_bottom(&self) -> bool {
        let vis: NSRect = msg_send![self.scroll, documentVisibleRect];
        vis.origin.y + vis.size.height >= self.height - 24.
    }
    unsafe fn scroll_to_end(&self) {
        let y = (self.height - 6.).max(0.);
        let _: Bool = msg_send![self.doc, scrollRectToVisible: rect(0., y, 1., 6.)];
    }
    pub unsafe fn clear(&mut self) {
        for block in self.blocks.drain(..) {
            let v = match block {
                Block::Header { view, .. } => view,
                Block::User(u) => u.view,
                Block::Assistant(a) => a.view,
                Block::Activity(a) => a.view,
            };
            let _: () = msg_send![v, removeFromSuperview];
        }
        self.height = 0.;
        self.busy = false;
        self.turn_at = None;
        self.session_prompt = 0;
        self.session_completion = 0;
        self.session_secs = 0.;
        let _: () = msg_send![self.doc, setFrame: rect(0., 0., DOC_W, VIEW_H)];
        let clip: Obj = msg_send![self.scroll, contentView];
        let _: () = msg_send![self.scroll, reflectScrolledClipView: clip];
    }
    unsafe fn apply_height(&self) {
        let _: () = msg_send![self.doc, setFrame: rect(0., 0., DOC_W, self.height.max(VIEW_H))];
    }
    // Toggle an activity card by its block index (header click).
    pub unsafe fn toggle(&mut self, index: usize) {
        let follow = self.at_bottom();
        let Some(Block::Activity(act)) = self.blocks.get_mut(index) else {
            return;
        };
        act.expanded = !act.expanded;
        act.manual = true;
        self.relayout(follow);
    }
    unsafe fn make_activity(&self, index: usize) -> ActivityBlock {
        let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 30.));
        let _: () = msg_send![view, setWantsLayer: Bool::YES];
        let layer: Obj = msg_send![view, layer];
        let bg: *mut island::CGColor = msg_send![wash_fill(), CGColor];
        let edge: *mut island::CGColor = msg_send![rgb(234, 236, 240), CGColor];
        let _: () = msg_send![layer, setBackgroundColor: bg];
        let _: () = msg_send![layer, setBorderColor: edge];
        let _: () = msg_send![layer, setBorderWidth: 0.6f64];
        let _: () = msg_send![layer, setCornerRadius: 11f64];
        let dot = circle(view, 7., rgb(169, 172, 180));
        let header: Obj = msg_send![
            class!(NSButton),
            buttonWithTitle: &*ns("执行过程"),
            target: self.delegate,
            action: sel!(toggleActivity:)
        ];
        let _: () = msg_send![header, setTag: index as isize];
        let _: () = msg_send![header, setBordered: Bool::NO];
        let _: () = msg_send![header, setFocusRingType: 1usize];
        let _: () = msg_send![header, setAlignment: 0isize];
        let _: () = msg_send![header, setFont: sys_font(12., 0.30)];
        let _: () = msg_send![header, setContentTintColor: text_muted()];
        let _: () = msg_send![header, setImagePosition: 2usize];
        let _: () = msg_send![header, setImageScaling: 0usize];
        let header = add(view, header, rect(0., 0., 100., HEADER_H));
        ActivityBlock {
            view,
            header,
            dot,
            steps: Vec::new(),
            started: (!self.replaying).then(Instant::now),
            running: true,
            interrupted: false,
            expanded: true,
            manual: false,
            failed: false,
            y: 0.,
            h: 30.,
        }
    }
    unsafe fn push_step(&mut self, tv: ToolView, state: State) -> usize {
        let follow = self.at_bottom();
        let index = match self.running_activity() {
            Some(index) => index,
            _ => {
                self.ensure_header();
                let act = self.make_activity(self.blocks.len());
                self.blocks.push(Block::Activity(act));
                self.blocks.len() - 1
            }
        };
        if let Some(Block::Activity(act)) = self.blocks.get_mut(index) {
            act.running = true;
            if state == State::Failed {
                act.failed = true;
            }
            if !act.manual {
                act.expanded = true;
            }
            let step = make_step(act.view, tv, state);
            act.steps.push(step);
            self.refresh_activity(index);
        }
        self.relayout(follow);
        index
    }
    unsafe fn refresh_activity(&mut self, index: usize) {
        let Some(Block::Activity(act)) = self.blocks.get_mut(index) else {
            return;
        };
        let actions = act.steps.iter().filter(|s| s.state != State::Info).count();
        let title = if act.interrupted {
            let done = act.steps.iter().filter(|s| s.state == State::Done).count();
            format!("任务已中断 · 已完成 {done} 步")
        } else if act.running {
            match act.steps.last() {
                Some(step) if step.state == State::Info => clip(&step.inline, 38),
                Some(step) => format!("正在执行 · {}", clip(&step.inline, 34)),
                None => "正在执行…".into(),
            }
        } else {
            let failed = act.steps.iter().filter(|s| s.state == State::Failed).count();

            if failed > 0 {
                format!("已执行 {actions} 步 · {failed} 项失败")
            } else if actions == 0 {
                "任务记录".to_owned()
            } else {
                if let Some(started) = act.started {
                    format!("已完成 {} 步 · {:.1} 秒", actions, started.elapsed().as_secs_f64())
                } else {
                    format!("已完成 {actions} 步")
                }
            }
        };
        let _: () = msg_send![act.header, setTitle: &*ns(&format!("  {title}"))];
        let _: () = msg_send![act.header, setTag: index as isize];
        let chevron = if act.expanded { "chevron.down" } else { "chevron.right" };
        let image: Obj = msg_send![
            class!(NSImage),
            imageWithSystemSymbolName: &*ns(chevron),
            accessibilityDescription: &*ns("")
        ];
        if !image.is_null() {
            let cfg: Obj = msg_send![
                class!(NSImageSymbolConfiguration),
                configurationWithPointSize: 11f64,
                weight: 0.25f64
            ];
            let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
            let _: () = msg_send![act.header, setImage: sym];
        }
        let any_failed = act.steps.iter().any(|s| s.state == State::Failed);
        let dot_color = if act.running {
            rgb(blue().0, blue().1, blue().2)
        } else if any_failed || act.failed || act.interrupted {
            danger()
        } else {
            rgb(169, 172, 180)
        };
        set_circle_color(act.dot, dot_color);
        // Single finished step is shown flat: no card chrome, no header.
        let flat = !act.running && !act.interrupted && act.steps.len() == 1;
        let layer: Obj = msg_send![act.view, layer];
        let (bg, border) = if flat {
            (
                msg_send![class!(NSColor), clearColor],
                msg_send![class!(NSColor), clearColor],
            )
        } else {
            (wash_fill(), rgb(234, 236, 240))
        };
        let bgc: *mut island::CGColor = msg_send![bg, CGColor];
        let brc: *mut island::CGColor = msg_send![border, CGColor];
        let _: () = msg_send![layer, setBackgroundColor: bgc];
        let _: () = msg_send![layer, setBorderColor: brc];
        let _: () = msg_send![act.header, setHidden: Bool::new(flat)];
        let _: () = msg_send![act.dot, setHidden: Bool::new(flat)];
        let _ = index;
    }
    // Live process line: while a tool step is running, the executor's progress
    // captions (观察/定位/提交/写入) overwrite the running step's result label
    // in place. Transient on purpose — completion restores the step's own
    // inline_detail, so the final result still wins.
    pub unsafe fn progress(&mut self, caption: &str) {
        let Some(idx) = self.running_activity() else {
            return;
        };
        if let Some(Block::Activity(act)) = self.blocks.get_mut(idx)
            && let Some(step) = act.steps.iter_mut().rev().find(|s| s.state == State::Running)
        {
            let text = clip(caption, 30);
            let _: () = msg_send![step.detail, setStringValue: &*ns(&text)];
        }
    }
    unsafe fn finish_activity(&mut self) {
        let Some(idx) = self.running_activity() else {
            return;
        };
        if let Some(Block::Activity(act)) = self.blocks.get_mut(idx) {
            act.running = false;
            for step in act.steps.iter_mut().filter(|s| s.state == State::Running) {
                act.interrupted = true;
                step.state = State::Failed;
                let _: () = msg_send![step.detail,setStringValue:&*ns("已中断，未收到执行结果")];
                restyle_step(step);
            }
            if !act.manual {
                act.expanded = false;
            }
        }
        self.refresh_activity(idx);
    }
    pub(super) unsafe fn check_interrupted(&self) {
        let Some(Block::Activity(act)) = self.blocks.last() else {
            panic!("missing activity")
        };
        assert!(act.interrupted && !act.running);
        assert_eq!(act.steps.last().unwrap().state, State::Failed);
        let title: *const NSString = msg_send![act.header, title];
        assert!((*title).to_string().contains("任务已中断 · 已完成 0 步"));
    }
    pub unsafe fn end_activity(&mut self) {
        let follow = self.at_bottom();
        if let Some(index) = self.running_activity()
            && let Some(Block::Activity(act)) = self.blocks.get_mut(index)
        {
            act.interrupted = true;
        }
        self.finish_activity();
        self.stop_busy();
        self.relayout(follow);
    }
    pub(super) unsafe fn finish_replayed_activity(&mut self) {
        self.finish_activity();
    }
    pub(super) unsafe fn finish_replay(&mut self) {
        self.replaying = false;
        self.relayout(true);
    }
}

mod render;
use render::*;
mod activity;
use activity::*;
mod layout;
