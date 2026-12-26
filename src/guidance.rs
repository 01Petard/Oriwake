// Interaction control: guidance-only requests, switching to acting in the
// same session, clearing annotations, interrupting speech, stopping or
// restarting a task, and independent action speed / model speed / screen
// annotation controls. Pure state transitions; the App wires the effects and
// the native check proves guidance requests never click or write.

use std::sync::atomic::{AtomicU64, Ordering};

/// Inter-step pause used before a non-read-only desktop tool call. Normal is
/// a small human-paced delay; slow gives the user time to follow along.
static ACTION_PAUSE_MS: AtomicU64 = AtomicU64::new(40);

pub fn action_pause_ms() -> u64 {
    ACTION_PAUSE_MS.load(Ordering::Relaxed)
}

pub fn set_action_pause(ms: u64) {
    ACTION_PAUSE_MS.store(ms, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Slow,
    Normal,
    Fast,
}

impl Speed {
    pub fn label(self) -> &'static str {
        match self {
            Speed::Slow => "慢",
            Speed::Normal => "正常",
            Speed::Fast => "快",
        }
    }
    /// Pause between desktop actions.
    pub fn action_pause_ms(self) -> u64 {
        match self {
            Speed::Slow => 320,
            Speed::Normal => 40,
            Speed::Fast => 0,
        }
    }
    /// Delay between streamed model text fragments (0 = immediate).
    pub fn model_tick_ms(self) -> u64 {
        match self {
            Speed::Slow => 90,
            Speed::Normal | Speed::Fast => 0,
        }
    }
    pub fn code(self) -> isize {
        match self {
            Speed::Slow => 0,
            Speed::Normal => 1,
            Speed::Fast => 2,
        }
    }
    pub fn from_code(code: isize) -> Option<Self> {
        match code {
            0 => Some(Speed::Slow),
            1 => Some(Speed::Normal),
            2 => Some(Speed::Fast),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    pub action_speed: Speed,
    pub model_speed: Speed,
    pub annotations: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            action_speed: Speed::Normal,
            model_speed: Speed::Normal,
            annotations: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Guide,
    Act,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Guide { target: String },
    ClearAnnotation,
    Act { task: Option<String> },
    Continue,
    StopReading,
    StopTask,
    Restart,
    ActionSpeed(Speed),
    ModelSpeed(Speed),
    Annotations(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Annotate { target: String, shown: bool },
    ClearAnnotation,
    Act { target: Option<String> },
    Continue { resumed: bool },
    StopReading,
    StopTask,
    Restart,
    ControlsChanged(String),
    Ignored,
}

impl Effect {
    /// Only an explicit switch to acting may lead to a click or write.
    /// Guidance, annotation and control commands never act.
    pub fn may_act(&self) -> bool {
        matches!(self, Effect::Act { target: Some(_) })
    }
    pub fn label(&self) -> String {
        match self {
            Effect::Annotate { target, shown } => {
                if *shown {
                    format!("只指引：圈出「{target}」，不点击")
                } else {
                    format!("只指引：定位「{target}」（屏幕标注已关闭）")
                }
            }
            Effect::ClearAnnotation => "已清除标注".into(),
            Effect::Act { target } => match target {
                Some(target) => format!("替我操作：执行「{target}」"),
                None => "已切换为替你操作，请指定目标".into(),
            },
            Effect::Continue { resumed } => {
                if *resumed {
                    "继续之前暂停的任务".into()
                } else {
                    "没有需要继续的任务".into()
                }
            }
            Effect::StopReading => "已停止朗读，任务保持".into(),
            Effect::StopTask => "已停止当前任务并清空队列".into(),
            Effect::Restart => "已重新开始".into(),
            Effect::ControlsChanged(message) => message.clone(),
            Effect::Ignored => String::new(),
        }
    }
}

const POLITE: &[&str] = &["请", "帮我", "麻烦", "能不能", "可以"];

fn body(raw: &str) -> String {
    let mut text = raw.trim();
    loop {
        let before = text;
        for prefix in POLITE {
            if let Some(rest) = text.strip_prefix(prefix) {
                text = rest.trim_start();
            }
        }
        if text == before {
            break;
        }
    }
    text.trim_end_matches(['。', '！', '!', '.', '，', ',']).to_owned()
}

fn speed_of(text: &str) -> Option<Speed> {
    if text.contains("正常") || text.contains("适中") || text.contains("恢复默认") || text.contains("默认") {
        Some(Speed::Normal)
    } else if text.contains('慢') || text.contains("放慢") || text.contains("缓") {
        Some(Speed::Slow)
    } else if text.contains('快') || text.contains("加快") || text.contains("迅速") {
        Some(Speed::Fast)
    } else {
        None
    }
}

fn target_after<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| {
        text.strip_prefix(prefix)
            .map(|rest| rest.trim_start_matches([' ', ':', '：', '，', ',']).trim())
    })
}

/// Parse one Chinese interaction command. Returns None for ordinary requests
/// that should flow to the existing local routing or model agent.
pub fn parse(raw: &str) -> Option<Command> {
    let text = body(raw);
    if text.is_empty() {
        return None;
    }
    if [
        "清除标注",
        "清除标记",
        "取消标注",
        "取消标记",
        "去掉标注",
        "收起标注",
        "别标了",
        "不要标注了",
        "清空标注",
    ]
    .contains(&text.as_str())
    {
        return Some(Command::ClearAnnotation);
    }
    if crate::attention::silence(&text) {
        return Some(Command::StopReading);
    }
    if [
        "停止任务",
        "取消任务",
        "停止执行",
        "取消当前任务",
        "停掉任务",
        "把任务停了",
        "停止",
    ]
    .contains(&text.as_str())
    {
        return Some(Command::StopTask);
    }
    if ["重新开始", "重新来过", "重来", "从头开始", "重新启动"].contains(&text.as_str()) {
        return Some(Command::Restart);
    }
    if ["继续", "继续吧", "继续执行", "接着做", "接着执行", "继续刚才的"].contains(&text.as_str()) {
        return Some(Command::Continue);
    }
    if text.contains("标注") {
        if ["关闭", "不要", "隐藏", "禁用", "关掉"].iter().any(|w| text.contains(w))
            && text.contains("标注")
            && !text.contains("清除")
            && !text.contains("取消")
        {
            return Some(Command::Annotations(false));
        }
        if ["打开", "开启", "显示", "启用"].iter().any(|w| text.contains(w)) && text.contains("标注") {
            return Some(Command::Annotations(true));
        }
    }
    let speed = speed_of(&text);
    if let Some(speed) = speed {
        if text.contains("操作速度")
            || text.contains("动作速度")
            || text.contains("操作快")
            || text.contains("操作慢")
            || text.contains("点击快")
            || text.contains("点击慢")
        {
            return Some(Command::ActionSpeed(speed));
        }
        if text.contains("模型速度")
            || text.contains("模型快")
            || text.contains("模型慢")
            || text.contains("模型回复速度")
            || text.contains("回复速度")
            || text.contains("回答速度")
            || text.contains("模型速度")
        {
            return Some(Command::ModelSpeed(speed));
        }
    }
    if let Some(target) = target_after(
        &text,
        &["只指给我看", "指给我看", "帮我指给我看", "圈出", "标出", "标注"],
    ) && !target.is_empty()
    {
        return Some(Command::Guide {
            target: target.to_owned(),
        });
    }
    if let Some(rest) = target_after(
        &text,
        &[
            "替我操作",
            "换成你操作",
            "换你操作",
            "你来操作",
            "你来点",
            "你来执行",
            "你来动手",
            "你帮我点",
        ],
    ) {
        return Some(Command::Act {
            task: (!rest.is_empty()).then(|| rest.to_owned()),
        });
    }
    None
}

pub struct Session {
    pub mode: Mode,
    pub controls: Controls,
    /// Target currently drawn on screen, if any.
    pub annotation: Option<String>,
    /// Last guidance target, usable by a later "替我操作" switch.
    pub last_target: Option<String>,
    pub task_active: bool,
    pub reading: bool,
    pub suspended: bool,
    pub queue: u32,
    pub generation: u64,
}

impl Session {
    pub fn new(controls: Controls) -> Self {
        Self {
            mode: Mode::Guide,
            controls,
            annotation: None,
            last_target: None,
            task_active: false,
            reading: false,
            suspended: false,
            queue: 0,
            generation: 0,
        }
    }

    /// Apply one utterance to the interaction session.
    pub fn route(&mut self, raw: &str) -> Effect {
        let Some(command) = parse(raw) else {
            return Effect::Ignored;
        };
        match command {
            Command::Guide { target } => {
                self.mode = Mode::Guide;
                self.last_target = Some(target.clone());
                if self.controls.annotations {
                    self.annotation = Some(target.clone());
                    Effect::Annotate {
                        target,
                        shown: true,
                    }
                } else {
                    self.annotation = None;
                    Effect::Annotate {
                        target,
                        shown: false,
                    }
                }
            }
            Command::ClearAnnotation => {
                self.annotation = None;
                Effect::ClearAnnotation
            }
            Command::Act { task } => {
                self.mode = Mode::Act;
                self.annotation = None;
                let target = task
                    .filter(|t| !t.is_empty())
                    .or_else(|| self.last_target.clone());
                Effect::Act { target }
            }
            Command::Continue => {
                let resumed = self.suspended;
                if resumed {
                    self.suspended = false;
                }
                Effect::Continue { resumed }
            }
            Command::StopReading => {
                self.reading = false;
                Effect::StopReading
            }
            Command::StopTask => {
                self.task_active = false;
                self.suspended = false;
                self.queue = 0;
                self.reading = false;
                self.generation += 1;
                Effect::StopTask
            }
            Command::Restart => {
                self.task_active = false;
                self.suspended = false;
                self.queue = 0;
                self.reading = false;
                self.annotation = None;
                self.last_target = None;
                self.mode = Mode::Guide;
                self.generation += 1;
                Effect::Restart
            }
            Command::ActionSpeed(speed) => {
                self.controls.action_speed = speed;
                set_action_pause(speed.action_pause_ms());
                Effect::ControlsChanged(format!(
                    "操作速度已设为{}（动作间隔 {}ms）",
                    speed.label(),
                    speed.action_pause_ms()
                ))
            }
            Command::ModelSpeed(speed) => {
                self.controls.model_speed = speed;
                Effect::ControlsChanged(format!(
                    "模型回复速度已设为{}（流式间隔 {}ms）",
                    speed.label(),
                    speed.model_tick_ms()
                ))
            }
            Command::Annotations(on) => {
                self.controls.annotations = on;
                if !on {
                    self.annotation = None;
                }
                Effect::ControlsChanged(if on {
                    "屏幕标注已开启".into()
                } else {
                    "屏幕标注已关闭".into()
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(Controls::default())
    }

    #[test]
    fn parses_chinese_guidance_and_control_commands() {
        assert_eq!(
            parse("请帮我圈出 保存按钮"),
            Some(Command::Guide {
                target: "保存按钮".into()
            })
        );
        assert_eq!(parse("清除标注。"), Some(Command::ClearAnnotation));
        assert_eq!(parse("别读了"), Some(Command::StopReading));
        assert_eq!(parse("停止任务"), Some(Command::StopTask));
        assert_eq!(parse("继续"), Some(Command::Continue));
        assert_eq!(parse("重新开始"), Some(Command::Restart));
        assert_eq!(parse("操作速度慢一点"), Some(Command::ActionSpeed(Speed::Slow)));
        assert_eq!(parse("操作速度快一点"), Some(Command::ActionSpeed(Speed::Fast)));
        assert_eq!(parse("模型速度慢一点"), Some(Command::ModelSpeed(Speed::Slow)));
        assert_eq!(parse("关闭屏幕标注"), Some(Command::Annotations(false)));
        assert_eq!(parse("打开屏幕标注"), Some(Command::Annotations(true)));
        assert_eq!(
            parse("替我操作，点击保存"),
            Some(Command::Act {
                task: Some("点击保存".into())
            })
        );
        assert_eq!(
            parse("帮我打开计算器"),
            None,
            "ordinary app requests are not interaction commands"
        );
        assert_eq!(parse("把表格整理成 Excel"), None);
    }

    #[test]
    fn guidance_never_acts_and_clearing_hides_annotation() {
        let mut live = session();
        let effect = live.route("圈出 保存按钮");
        assert_eq!(
            effect,
            Effect::Annotate {
                target: "保存按钮".into(),
                shown: true
            }
        );
        assert!(!effect.may_act());
        assert_eq!(live.annotation.as_deref(), Some("保存按钮"));
        assert_eq!(live.mode, Mode::Guide);
        assert!(live.generation == 0 && !live.task_active);
        let clear = live.route("清除标注");
        assert_eq!(clear, Effect::ClearAnnotation);
        assert!(live.annotation.is_none());
        assert!(!clear.may_act());
    }

    #[test]
    fn same_session_switches_from_guidance_to_acting_with_last_target() {
        let mut live = session();
        live.route("指给我看 确认视觉目标");
        assert_eq!(live.mode, Mode::Guide);
        let switch = live.route("替我操作");
        assert_eq!(
            switch,
            Effect::Act {
                target: Some("确认视觉目标".into())
            }
        );
        assert!(switch.may_act());
        assert_eq!(live.mode, Mode::Act);
        assert!(live.annotation.is_none(), "切换为操作后指引标注收起");
        let explicit = live.route("替我操作，点击确认视觉目标");
        assert_eq!(
            explicit,
            Effect::Act {
                target: Some("点击确认视觉目标".into())
            }
        );
    }

    #[test]
    fn stop_reading_keeps_task_while_stop_task_and_restart_reset() {
        let mut live = session();
        live.reading = true;
        live.task_active = true;
        live.queue = 2;
        let generation = live.generation;
        let effect = live.route("别读了");
        assert_eq!(effect, Effect::StopReading);
        assert!(!live.reading);
        assert!(live.task_active, "打断朗读不得取消任务");
        assert_eq!(live.queue, 2);
        assert_eq!(live.generation, generation);

        live.suspended = true;
        let cancel = live.route("停止任务");
        assert_eq!(cancel, Effect::StopTask);
        assert!(!live.task_active && live.queue == 0 && !live.suspended);
        assert_eq!(live.generation, generation + 1);
        let resume = live.route("继续");
        assert_eq!(resume, Effect::Continue { resumed: false });

        live.suspended = true;
        assert_eq!(live.route("继续"), Effect::Continue { resumed: true });
        live.route("圈出 保存按钮");
        let restart = live.route("重新开始");
        assert_eq!(restart, Effect::Restart);
        assert!(live.annotation.is_none() && live.last_target.is_none());
        assert_eq!(live.mode, Mode::Guide);
        assert_eq!(live.generation, generation + 2);
    }

    #[test]
    fn action_speed_model_speed_and_annotations_are_independent() {
        let mut live = session();
        // Guide first so an annotation exists to clear when annotations are
        // switched off.
        live.route("圈出 保存按钮");
        assert!(live.annotation.is_some());
        let slow = live.route("操作速度慢一点");
        assert!(matches!(slow, Effect::ControlsChanged(ref m) if m.contains("慢")));
        assert_eq!(live.controls.action_speed, Speed::Slow);
        assert_eq!(action_pause_ms(), Speed::Slow.action_pause_ms());
        assert_eq!(live.controls.model_speed, Speed::Normal);
        live.route("操作速度快一点");
        assert_eq!(live.controls.action_speed, Speed::Fast);
        assert_eq!(action_pause_ms(), 0);
        live.route("操作速度正常");
        assert_eq!(live.controls.action_speed, Speed::Normal);

        live.route("模型速度慢一点");
        assert_eq!(live.controls.model_speed, Speed::Slow);
        assert_eq!(live.controls.action_speed, Speed::Normal, "两类速度互不影响");
        assert_eq!(Speed::Slow.model_tick_ms(), 90);
        live.route("模型速度快一点");
        assert_eq!(live.controls.model_speed, Speed::Fast);
        assert_eq!(Speed::Fast.model_tick_ms(), 0);

        let off = live.route("关闭屏幕标注");
        assert!(matches!(off, Effect::ControlsChanged(ref m) if m.contains("关闭")));
        assert!(!live.controls.annotations);
        assert!(live.annotation.is_none());
        let hidden = live.route("圈出 保存按钮");
        assert_eq!(
            hidden,
            Effect::Annotate {
                target: "保存按钮".into(),
                shown: false
            }
        );
        assert!(live.annotation.is_none());
        assert!(!hidden.may_act());
        live.route("打开屏幕标注");
        assert!(live.controls.annotations);
        let shown = live.route("圈出 保存按钮");
        assert!(matches!(shown, Effect::Annotate { shown: true, .. }));
        assert!(live.annotation.is_some());
    }

    #[test]
    fn slow_action_pause_exceeds_normal_and_fast_is_zero() {
        assert!(Speed::Slow.action_pause_ms() > Speed::Normal.action_pause_ms());
        assert_eq!(Speed::Fast.action_pause_ms(), 0);
        assert_eq!(Speed::from_code(Speed::Slow.code()), Some(Speed::Slow));
        assert_eq!(Speed::from_code(Speed::Normal.code()), Some(Speed::Normal));
        assert_eq!(Speed::from_code(Speed::Fast.code()), Some(Speed::Fast));
        assert_eq!(Speed::from_code(9), None);
        set_action_pause(Speed::Normal.action_pause_ms());
    }
}
