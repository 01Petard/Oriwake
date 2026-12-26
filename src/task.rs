// A plan carries labels and intent only. Native handles never leave the AX worker.
use crate::coordinator::{
    ActionId, ActionLease, ActionOutcome, ActionReceipt, ActionTicket, CommitGate, IntentId,
    SessionId, TaskId,
};
use serde::Deserialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

/// Maximum literal text accepted by the agent's edit-area and focused-text
/// writers. Named strict plans and guarded `ui_sequence` keep their smaller
/// single-line bound.
pub const AGENT_EDIT_TEXT_MAX: usize = 4000;
/// Maximum literal static text accepted in a read-only verification request.
/// The harness prompt/schema, workflow validation and AX content reader share
/// this bound so a valid display value can never be accepted by one layer and
/// truncated or rejected by another.
pub const READ_TEXT_MAX: usize = 3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Open,
    Switch,
    Mark,
    Find,
    Wait,
    Press,
    Enable,
    Disable,
    Type,
    Scroll,
    Baidu,
    Document,
    Assist,
    Shortcut,
    Folder,
    Web,
    Digest,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub op: Op,
    pub label: String,
    // Present on steps that carry literal text. Named single-line fields keep
    // the strict 160-character bound; the agent's dedicated edit-area writer
    // uses a separate validation policy for multiline AXTextArea controls.
    #[serde(default)]
    pub text: Option<String>,
}
impl Step {
    pub fn describe(&self) -> String {
        let verb = match self.op {
            Op::Open => "打开",
            Op::Switch => "切换到",
            Op::Mark => "圈出",
            Op::Find => "定位",
            Op::Wait => "等待",
            Op::Press => "点击",
            Op::Enable => "勾选",
            Op::Disable => "取消勾选",
            Op::Type => "填写",
            Op::Scroll => return format!("滚动 {} 行", self.label),
            Op::Assist => {
                return format!(
                    "{} · {}",
                    self.label,
                    self.text.as_deref().unwrap_or_default()
                );
            }
            Op::Document => {
                let has_ext = self
                    .label
                    .to_ascii_lowercase()
                    .rsplit('.')
                    .next()
                    .is_some_and(|e| crate::document::TEXT_EXTS.contains(&e));
                let name = if has_ext {
                    self.label.clone()
                } else {
                    format!("{}.txt", self.label)
                };
                return format!("在桌面新建「{name}」并用文本编辑打开");
            }
            Op::Digest => return format!("整理搜索结果并保存到桌面「{}」", self.label),
            Op::Shortcut => "按键",
            Op::Web => "访问",
            Op::Folder => "打开文件夹",
            Op::Baidu => {
                return match self.text.as_deref() {
                    Some("") | None => format!("用「{}」打开百度", self.label),
                    Some(query) => format!("用「{}」在百度搜索「{query}」", self.label),
                };
            }
        };
        format!("{verb}「{}」", self.label)
    }
    pub fn wanted(&self) -> Option<bool> {
        match self.op {
            Op::Enable => Some(true),
            Op::Disable => Some(false),
            _ => None,
        }
    }
    pub fn modifies(&self) -> bool {
        matches!(self.op, Op::Enable | Op::Disable | Op::Press | Op::Type)
    }
}
#[derive(Debug, Clone)]
pub struct Plan(Vec<Step>);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextRule {
    SingleLine,
    EditArea,
}
impl Plan {
    // Read-only plans may continue after an uncertain write; anything that
    // crosses into another app or can mutate user state needs the single
    // write slot. `Op::Mark` only locates text in the existing frame.
    pub fn requires_action_slot(&self) -> bool {
        self.0
            .iter()
            .any(|step| !matches!(step.op, Op::Find | Op::Wait | Op::Mark))
    }
    pub(crate) fn guarded_steps(value: serde_json::Value) -> Result<Vec<Step>, String> {
        let steps: Vec<Step> = serde_json::from_value(value).map_err(|_| "短流程步骤格式无效")?;
        if !(2..=6).contains(&steps.len()) {
            return Err("短流程须为 2 至 6 步".into());
        }
        let read = |op| matches!(op, Op::Find | Op::Wait);
        for (i, step) in steps.iter().enumerate() {
            if !matches!(
                step.op,
                Op::Find | Op::Wait | Op::Press | Op::Type | Op::Enable | Op::Disable
            ) {
                return Err("短流程只允许命名控件的定位、等待、点击、填写与勾选".into());
            }
            if step.modifies() && steps.get(i + 1).is_none_or(|s| !read(s.op)) {
                return Err("每个变更后必须紧跟定位或等待的明确后置条件".into());
            }
        }
        if !read(steps.last().unwrap().op) {
            return Err("短流程必须以核验结束".into());
        }
        Ok(Self::validate(steps)?.0)
    }
    pub(crate) fn from_steps(steps: Vec<Step>) -> Result<Self, String> {
        Self::validate(steps)
    }
    // Only ui_type opts in to edit-area text. Local plans, generated plans and
    // guarded ui_sequence keep the strict single-line contract.
    pub(crate) fn from_agent_steps(steps: Vec<Step>) -> Result<Self, String> {
        Self::validate_with(steps, TextRule::EditArea)
    }
    fn validate(steps: Vec<Step>) -> Result<Self, String> {
        Self::validate_with(steps, TextRule::SingleLine)
    }
    fn validate_with(mut steps: Vec<Step>, text_rule: TextRule) -> Result<Self, String> {
        if !(1..=12).contains(&steps.len()) {
            return Err("请指定 1 至 12 步，包含明确的目标名称".into());
        }
        for step in &mut steps {
            let s = step.label.trim();
            if s.is_empty()
                || s.chars().count() > 64
                || s.chars().any(|c| {
                    c.is_control()
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'「'|'」')
                })
            {
                return Err("无效控件名，请缩短或补全名称".into());
            }
            step.label = s.into();
            if step.op == Op::Scroll {
                let n: i32 = step.label.parse().map_err(|_| "滚动行数无效".to_string())?;
                if !(1..=12).contains(&n.unsigned_abs()) {
                    return Err("滚动行数必须在 1 到 12 行".into());
                }
            }
            if step.op == Op::Digest
                && step
                    .text
                    .as_deref()
                    .is_some_and(|t| t.chars().count() > 2000 || t.chars().any(char::is_control))
            {
                return Err("整理请求文本无效".into());
            }
            if matches!(step.op, Op::Type | Op::Baidu) {
                let edit_area = step.op == Op::Type && text_rule == TextRule::EditArea;
                let valid = step.text.as_deref().is_some_and(|text| {
                    let nonempty = step.op == Op::Baidu || !text.is_empty();
                    let forbidden = text.chars().any(|c| {
                        let control = if edit_area {
                            c.is_control() && !matches!(c, '\n' | '\t')
                        } else {
                            c.is_control()
                        };
                        control
                            || matches!(
                                c,
                                '\u{202a}'..='\u{202e}'
                                    | '\u{2066}'..='\u{2069}'
                                    | '\u{2028}'
                                    | '\u{2029}'
                            )
                    });
                    nonempty
                        && text.chars().count() <= if edit_area { AGENT_EDIT_TEXT_MAX } else { 160 }
                        && !forbidden
                });
                if !valid {
                    return Err(if edit_area {
                        format!(
                            "请输入 1 至 {AGENT_EDIT_TEXT_MAX} 个字符的编辑区文本（允许换行和制表符）"
                        )
                    } else {
                        "请输入 1 至 160 个字符的单行文本".into()
                    });
                }
            }
        }
        Ok(Self(steps))
    }
    // Models often expand "excel" to "Microsoft Excel". Grounding still holds
    // when the product name itself appears in the request.
    fn vendor_stripped(label: &str) -> Option<String> {
        let key = crate::navigation::app_key(label);
        let short = ["microsoft", "微软", "google", "谷歌", "apple", "苹果"]
            .into_iter()
            .find_map(|prefix| key.strip_prefix(prefix))?;
        (short.chars().count() >= 2).then(|| short.to_owned())
    }
    // Generated cross-app plans must be grounded in this request and
    // separately confirmed in the UI. Only one initial app change is allowed.
    // Model plans may fill text and search, mirroring the local grammar; the
    // executor keeps its confirmation gate for every modifying step.
    pub fn parse_for(raw: &str, goal: &str) -> Result<Self, String> {
        use crate::navigation::{DEFAULT_BROWSER, app_key, app_label, app_query};
        let steps: Vec<Step> =
            serde_json::from_str(raw).map_err(|_| "无法识别操作计划，没有执行任何动作")?;
        if steps.is_empty() {
            return Err("请说明要操作的应用或控件，例如「打开我的浏览器」".into());
        }
        let mut plan = Self::validate(steps)?;
        if plan.0.len() > 6 {
            return Err("模型计划不能超过六步".into());
        }
        let request = app_key(goal);
        let last = plan.0.len() - 1;
        let baidu_query = plan
            .0
            .iter()
            .find(|s| s.op == Op::Baidu)
            .and_then(|s| s.text.clone());
        let ops: Vec<Op> = plan.0.iter().map(|s| s.op).collect();
        for (i, step) in plan.0.iter_mut().enumerate() {
            match step.op {
                Op::Open | Op::Switch if i == 0 => {
                    let label = app_label(&step.label);
                    let grounded = if label == DEFAULT_BROWSER {
                        (goal.contains("浏览器") || goal.contains("上网"))
                            && ![
                                "chrome",
                                "谷歌",
                                "safari",
                                "火狐",
                                "edge",
                                "firefox",
                                "苹果浏览器",
                            ]
                            .iter()
                            .any(|n| request.contains(n))
                    } else {
                        app_query(label).is_some()
                            && (request.contains(&app_key(label))
                                || Self::vendor_stripped(label)
                                    .is_some_and(|short| request.contains(&short)))
                    };
                    if !grounded {
                        return Err("请明确要打开的应用，未执行模型猜测的目标".into());
                    }
                    step.label = label.to_owned();
                }
                Op::Baidu if i > 0 && (i == last || ops.get(i + 1) == Some(&Op::Digest)) => {
                    let browser = match app_query(app_label(&step.label)).as_deref() {
                        Some(DEFAULT_BROWSER) => DEFAULT_BROWSER,
                        Some("com.google.chrome") => "Google Chrome",
                        Some("com.apple.safari") => "Safari",
                        _ => return Err("搜索步骤需要可识别的浏览器，例如「默认浏览器」".into()),
                    };
                    if step.text.as_deref().is_none_or(str::is_empty) {
                        return Err("搜索步骤需要给出关键词".into());
                    }
                    step.label = browser.into();
                }
                Op::Baidu => {
                    return Err("搜索必须放在打开应用之后，且只能是最后一步或紧接整理步骤".into());
                }
                Op::Digest if i == last => {
                    let text = step.text.as_deref().unwrap_or_default().trim();
                    if text.is_empty() {
                        step.text = baidu_query.clone();
                    }
                    if step.text.as_deref().is_none_or(|t| t.trim().is_empty()) {
                        return Err("整理步骤需要给出搜索关键词".into());
                    }
                    if step
                        .text
                        .as_deref()
                        .is_some_and(|t| t.chars().count() > 400 || t.chars().any(char::is_control))
                    {
                        return Err("整理步骤的搜索关键词无效".into());
                    }
                    if step.label.trim().is_empty() {
                        step.label = "搜索内容整理".into();
                    }
                }
                Op::Digest => return Err("整理必须是计划的最后一步".into()),
                Op::Assist if i == last => {
                    if !matches!(step.label.as_str(), "看屏操作" | "看图操作") {
                        return Err("协作步骤的名称必须是「看屏操作」或「看图操作」".into());
                    }
                    let text = step.text.as_deref().ok_or("协作步骤需要用户原始请求")?;
                    if text.trim().is_empty() || text.chars().count() > 2000 {
                        return Err("协作步骤的请求文本无效".into());
                    }
                }
                Op::Assist => {
                    return Err("协作必须是计划的最后一步，其后步骤不会执行".into());
                }
                Op::Find
                | Op::Wait
                | Op::Press
                | Op::Enable
                | Op::Disable
                | Op::Type
                | Op::Scroll => {}
                _ => return Err("仅允许首步切换应用，随后操作窗口控件或搜索".into()),
            }
        }
        Ok(plan)
    }
    pub fn literal(op: Op, label: String) -> Result<Self, String> {
        Self::validate(vec![Step {
            op,
            label,
            text: None,
        }])
    }
    pub fn guide_label(&self) -> Option<String> {
        match self.0.as_slice() {
            [
                Step {
                    op: Op::Find,
                    label,
                    ..
                },
            ] => Some(label.clone()),
            _ => None,
        }
    }
    pub fn opening(&self) -> Option<&str> {
        let first = self.0.first()?;
        (first.op == Op::Open).then_some(first.label.as_str())
    }
    pub fn single_open(&self) -> Option<&str> {
        self.opening().filter(|_| self.0.len() == 1)
    }
    pub fn last(&self) -> &Step {
        self.0.last().expect("validated plans are nonempty")
    }
    pub fn starts_with_switch(&self) -> bool {
        matches!(
            self.0[0].op,
            Op::Switch | Op::Open | Op::Baidu | Op::Document | Op::Web | Op::Folder | Op::Digest
        )
    }
    pub fn requires_desktop(&self) -> bool {
        self.last().op == Op::Shortcut
            || self.pilot()
            || self.0.iter().any(|s| {
                matches!(
                    s.op,
                    Op::Switch
                        | Op::Open
                        | Op::Mark
                        | Op::Type
                        | Op::Baidu
                        | Op::Document
                        | Op::Web
                        | Op::Folder
                        | Op::Digest
                )
            })
    }
    pub fn assist(goal: &str, image: bool) -> Result<Self, String> {
        if goal.trim().is_empty() || goal.chars().count() > 2000 {
            return Err("请描述要操作的目标，限 2000 个字符".into());
        }
        Self::validate(vec![Step {
            op: Op::Assist,
            label: if image {
                "看图操作"
            } else {
                "看屏操作"
            }
            .into(),
            text: Some(goal.into()),
        }])
    }
    // Bring-forward, resource, search and read steps change nothing the user
    // owns. Model plans made only of these skip the review screen; anything
    // that presses, types or toggles, writes a document or hands control to
    // the screen agent still goes through the review gate.
    pub fn needs_review(&self) -> bool {
        self.0
            .iter()
            .any(|s| s.modifies() || matches!(s.op, Op::Shortcut | Op::Document | Op::Assist))
    }
    pub fn pilot(&self) -> bool {
        self.last().op == Op::Assist
    }
    // The concrete steps before a trailing assist step, e.g. the open that
    // brings the target app forward for the on-screen agent to drive.
    pub fn before_assist(&self) -> Option<Plan> {
        (self.pilot() && self.0.len() > 1).then(|| Plan(self.0[..self.0.len() - 1].to_vec()))
    }
    pub fn last_search_query(&self) -> Option<String> {
        self.0
            .iter()
            .rev()
            .find(|s| s.op == Op::Baidu)
            .and_then(|s| s.text.clone())
            .filter(|q| !q.trim().is_empty())
    }
    pub fn before_digest(&self) -> Option<Plan> {
        (self.last().op == Op::Digest && self.0.len() > 1)
            .then(|| Plan(self.0[..self.0.len() - 1].to_vec()))
    }
    pub fn digest_query(&self) -> Option<String> {
        (self.last().op == Op::Digest)
            .then(|| {
                self.last()
                    .text
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| {
                        self.0
                            .iter()
                            .rev()
                            .find(|s| s.op == Op::Baidu)
                            .and_then(|s| s.text.clone())
                    })
            })
            .flatten()
    }
    pub fn needs_video(&self) -> bool {
        self.pilot() || self.0.iter().any(|s| s.op == Op::Mark)
    }
    pub fn document(draft: crate::document::Draft) -> Result<Self, String> {
        let draft = draft.validate()?;
        // 扩展名带着走：资源层据此选扩展名（validate 会剥后缀并还原 ext）。
        let label = if draft.ext.is_empty() || draft.ext == "txt" {
            draft.title
        } else {
            format!("{}.{}", draft.title, draft.ext)
        };
        Self::validate(vec![Step {
            op: Op::Document,
            label,
            text: Some(draft.content),
        }])
    }
    pub fn requires_ax(&self) -> bool {
        self.last().op == Op::Shortcut
            || self.pilot()
            || self.0.iter().any(|s| {
                matches!(
                    s.op,
                    Op::Press
                        | Op::Find
                        | Op::Type
                        | Op::Wait
                        | Op::Enable
                        | Op::Disable
                        | Op::Scroll
                )
            })
    }
    pub fn local(raw: &str) -> Result<Self, String> {
        let mut remainder = crate::navigation::command_body(raw);
        if let Some(intent) = crate::research::digest_intent(remainder)
            && intent.query.is_some()
        {
            return crate::research::plan_for(&intent);
        }
        if let Some((browser, query)) = crate::navigation::baidu_request(remainder) {
            return Self::validate(vec![Step {
                op: Op::Baidu,
                label: browser.into(),
                text: Some(query.into()),
            }]);
        }
        if let Some(address) = remainder
            .strip_prefix("打开")
            .or_else(|| remainder.strip_prefix("访问"))
        {
            let address = address.trim().trim_end_matches(['。', '！']);
            if address.starts_with("https://") || address.starts_with("http://") {
                let url = reqwest::Url::parse(address).map_err(|_| "网址无效")?;
                if !url.has_host()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || address.chars().any(char::is_whitespace)
                    || address.len() > 2048
                {
                    return Err("请提供单独的 HTTP 或 HTTPS 网址".into());
                }
                return Self::validate(vec![Step {
                    op: Op::Web,
                    label: url.host_str().unwrap().into(),
                    text: Some(url.to_string()),
                }]);
            }
        }
        let mut steps: Vec<Step> = Vec::new();
        while !remainder.is_empty() {
            if let Some((label, text)) = crate::navigation::named_input(remainder) {
                steps.push(Step {
                    op: Op::Type,
                    label: label.into(),
                    text: Some(text.trim().into()),
                });
                break;
            }
            if let Some(text) = remainder.strip_prefix("输入") {
                let prior = steps
                    .last_mut()
                    .filter(|s| s.op == Op::Find)
                    .ok_or("请在同一句里先定位要填写的字段")?;
                prior.op = Op::Type;
                prior.text = Some(text.trim().into());
                break;
            }
            let (piece, next) = crate::navigation::next_clause(remainder);
            remainder = next.trim_start();
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            let (verb, label, mut op) =
                if let Some(name) = crate::navigation::object_first_open(piece) {
                    ("打开", name, Op::Open)
                } else {
                    [
                        ("打开", Op::Open),
                        ("启动", Op::Open),
                        ("切换到", Op::Switch),
                        ("标注", Op::Mark),
                        ("圈出", Op::Mark),
                        ("指给我看", Op::Mark),
                        ("定位", Op::Find),
                        ("找到", Op::Find),
                        ("点击", Op::Press),
                        ("等待", Op::Wait),
                        ("勾选", Op::Enable),
                        ("取消勾选", Op::Disable),
                        ("向下滚动", Op::Scroll),
                        ("向上滚动", Op::Scroll),
                        ("滚动", Op::Scroll),
                    ]
                    .into_iter()
                    .find_map(|(k, op)| piece.strip_prefix(k).map(|v| (k, v, op)))
                    .ok_or("请指定打开、切换到、定位、圈出、滚动、等待、点击、勾选或取消勾选")?
                };
            let name = label.trim().trim_end_matches(['。', '！', '!']).trim_end();
            let label = if matches!(op, Op::Open | Op::Switch) {
                let app = crate::navigation::app_label(name);
                if op == Op::Open && crate::navigation::folder(app).is_some() {
                    op = Op::Folder
                }
                app.into()
            } else if op == Op::Scroll {
                // 「向下滚动 5 行」「向上滚动 3 行」「滚动 2 行」— plain
                // 滚动 defaults downward, the natural reading direction.
                let digits: String = name
                    .chars()
                    .skip_while(|c| !c.is_ascii_digit())
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                let n: i32 = digits
                    .parse()
                    .map_err(|_| "请说明滚动行数，例如「向下滚动 5 行」".to_string())?;
                if verb == "向上滚动" {
                    n.to_string()
                } else {
                    (-n).to_string()
                }
            } else if op == Op::Press && matches!(name, "它" | "这个") {
                let prior = steps
                    .last()
                    .filter(|s| matches!(s.op, Op::Find | Op::Wait))
                    .ok_or("请在同一应用内先定位按钮")?;
                prior.label.clone()
            } else {
                name.into()
            };
            steps.push(Step {
                op,
                label,
                text: None,
            });
        }
        Self::validate(steps)
    }
    pub fn summary(&self) -> String {
        self.0
            .iter()
            .map(Step::describe)
            .collect::<Vec<_>>()
            .join(" → ")
    }
}
const CLOSED: usize = 1 << 9;
const IN_FLIGHT: usize = 1 << 8;
#[derive(Default)]
struct CancelState {
    // Plan position only. Lifecycle, intent generation, reservations and
    // terminal receipts all live in the single linearized CommitGate.
    state: AtomicUsize,
    gate: CommitGate,
    local_closed: AtomicBool,
    scope: Option<(CommitGate, u64, bool)>,
}
#[derive(Default, Clone)]
pub struct Cancel(Arc<CancelState>);
impl Cancel {
    pub fn identified(session: SessionId, task: TaskId, intent: IntentId) -> Self {
        Self(Arc::new(CancelState {
            gate: CommitGate::identified(session, task, intent),
            ..CancelState::default()
        }))
    }
    pub fn session_id(&self) -> SessionId {
        self.gate().session_id()
    }
    pub fn task_id(&self) -> TaskId {
        self.gate().task_id()
    }
    pub fn intent_id(&self) -> IntentId {
        self.gate().intent_id()
    }
    pub fn revision(&self) -> u64 {
        self.gate().revision()
    }
    pub fn record_snapshot(
        &self,
        snapshot: crate::coordinator::ObservationSnapshot,
    ) -> Result<(), String> {
        self.gate().record_snapshot(snapshot)
    }
    pub fn current_snapshot(&self) -> Option<crate::coordinator::ObservationSnapshot> {
        self.gate().current_snapshot()
    }
    pub fn snapshot_is_current(
        &self,
        snapshot: crate::coordinator::ObservationSnapshot,
    ) -> Result<bool, String> {
        self.gate().snapshot_is_current(snapshot)
    }
    pub fn action_ticket(&self) -> Option<ActionTicket> {
        self.gate().current_ticket()
    }
    pub fn current_ticket(&self) -> Option<ActionTicket> {
        self.action_ticket()
    }
    pub fn last_action(&self) -> Option<ActionId> {
        self.gate().last_action()
    }
    pub fn last_receipt(&self) -> Option<ActionReceipt> {
        self.gate().last_receipt()
    }
    pub fn outcome(&self) -> ActionOutcome {
        self.gate().outcome()
    }
    pub fn is_unknown(&self) -> bool {
        self.gate().is_unknown()
    }
    pub fn is_in_flight(&self) -> bool {
        self.gate().is_in_flight()
    }
    pub fn stop(&self) {
        self.0.local_closed.store(true, Ordering::Release);
        if self.0.scope.is_none() {
            self.0.gate.stop();
        }
    }
    // A task stays alive across corrections. Each planning round and its
    // tools share one snapshot; an older snapshot can never become current.
    pub fn revise(&self) -> bool {
        self.gate().revise()
    }
    pub fn scoped(&self) -> Self {
        let (gate, expected) = self.0.scope.as_ref().map_or_else(
            || (self.gate().clone(), self.gate().revision()),
            |(gate, expected, _)| (gate.clone(), *expected),
        );
        Self(Arc::new(CancelState {
            state: AtomicUsize::default(),
            gate,
            local_closed: AtomicBool::default(),
            scope: Some((self.gate().clone(), expected, false)),
        }))
    }

    // A detached worker observes the root lifecycle and intent generation but
    // is cancelled independently when its own handle is stopped. This is what
    // OCR, prefetch and model workers need: stopping a stale worker must never
    // cancel the user's foreground task.
    pub fn worker_scope(&self) -> Self {
        let (gate, expected) = self.0.scope.as_ref().map_or_else(
            || (self.gate().clone(), self.gate().revision()),
            |(gate, expected, _)| (gate.clone(), *expected),
        );
        Self(Arc::new(CancelState {
            state: AtomicUsize::default(),
            gate,
            local_closed: AtomicBool::default(),
            scope: Some((self.gate().clone(), expected, true)),
        }))
    }
    fn gate(&self) -> &CommitGate {
        self.0
            .scope
            .as_ref()
            .map_or(&self.0.gate, |(gate, _, _)| gate)
    }
    fn is_detached_worker(&self) -> bool {
        self.0
            .scope
            .as_ref()
            .is_some_and(|(_, _, detached)| *detached)
    }
    fn scope_revision(&self) -> Option<u64> {
        self.0.scope.as_ref().map(|(_, revision, _)| *revision)
    }
    fn local_cancelled(&self) -> bool {
        self.0.local_closed.load(Ordering::Acquire)
            || self.0.state.load(Ordering::Acquire) & CLOSED != 0
    }
    fn ensure_local_open(&self) -> Result<(), String> {
        (!self.local_cancelled())
            .then_some(())
            .ok_or_else(|| "已取消".into())
    }
    pub fn reset_dispatch_report(&self) {
        // Dispatch reports are bounded by an action ticket and cleared by the
        // next `begin_tool_plan`; there is intentionally no standalone reset.
    }
    pub fn mark_dispatched(&self, lease: ActionLease) -> Result<(), String> {
        self.gate().mark_dispatched(lease)
    }
    pub fn lease_is_current(&self, lease: ActionLease) -> Result<bool, String> {
        self.gate().lease_is_current(lease)
    }
    pub fn was_dispatched(&self) -> bool {
        self.gate().was_dispatched()
    }
    pub fn dispatch_checkpoint(&self) -> u64 {
        self.gate().dispatch_checkpoint()
    }
    pub fn dispatched_since(&self, checkpoint: u64) -> bool {
        self.gate().dispatched_since(checkpoint)
    }
    pub fn current_dispatched(&self) -> bool {
        self.gate().current_dispatched()
    }
    pub fn superseded(&self) -> bool {
        self.0
            .scope
            .as_ref()
            .is_some_and(|(gate, epoch, _)| gate.revision() != *epoch)
    }
    // Linearize completing an agent request with publishing a correction.
    // A correction arriving after this claim is routed as a new turn by UI.
    pub fn try_finish(&self) -> bool {
        let Some((gate, epoch, detached)) = self.0.scope.as_ref() else {
            return false;
        };
        if *detached || self.local_cancelled() {
            return false;
        }
        gate.try_finish_scoped_at(*epoch)
    }
    pub fn check(&self) -> Result<(), String> {
        self.ensure_local_open()?;
        if let Some((gate, epoch, _)) = &self.0.scope {
            gate.check_scope(*epoch)
        } else {
            self.gate().check_lifecycle()
        }
    }
    // A worker can finish the intent before the main thread drains its
    // verified result. Completion closes execution, but the result still
    // belongs to the same intent.
    pub(crate) fn accepts_verified_result(&self) -> bool {
        !self.local_cancelled()
            && self
                .scope_revision()
                .is_some_and(|revision| self.gate().accepts_verified_result(revision))
    }
    pub(crate) fn is_stopped(&self) -> bool {
        self.gate().is_stopped()
    }
    // Read-only observation stays open after UNKNOWN. Starting any new write
    // must use this stricter check and is rejected until a fresh task/session.
    pub fn check_write(&self) -> Result<(), String> {
        self.ensure_local_open()?;
        if let Some((gate, epoch, _)) = &self.0.scope {
            gate.check_scoped_open(Some(*epoch))
        } else {
            self.gate().check_open()
        }
    }
    fn reset_plan_cursor(&self, in_flight_error: &str) -> Result<(), String> {
        self.ensure_local_open()?;
        self.0
            .state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                (value & (CLOSED | IN_FLIGHT) == 0).then_some(0)
            })
            .map(|_| ())
            .map_err(|value| {
                if value & CLOSED != 0 {
                    "已取消".to_owned()
                } else {
                    in_flight_error.to_owned()
                }
            })
    }
    // Sequential agent tools each run a new zero-based plan. Never clear a
    // concurrent stop or reuse a reservation with an uncertain outcome.
    pub fn begin_tool_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_plan_scoped_with(self.scope_revision(), || {
                self.reset_plan_cursor("上次操作结果待核对，已停止")
            })
    }
    pub fn begin_readonly_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_readonly_plan_scoped_with(self.scope_revision(), || {
                self.reset_plan_cursor("动作已失效")
            })
    }
    pub fn begin_shared_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_shared_plan_scoped_with(self.scope_revision(), || {
                self.reset_plan_cursor("动作已失效")
            })
    }
    pub fn begin_shared_readonly_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_shared_readonly_plan_scoped_with(self.scope_revision(), || {
                self.reset_plan_cursor("动作已失效")
            })
    }
    pub fn begin_action(&self) -> Result<ActionLease, String> {
        self.gate()
            .acquire_scoped_with(self.scope_revision(), || self.ensure_local_open())
    }
    pub(crate) fn begin_observed_action(
        &self,
        permit: crate::coordinator::ObservationPermit,
    ) -> Result<ActionLease, String> {
        self.gate()
            .acquire_scoped_observation_with(self.scope_revision(), Some(permit), || {
                self.ensure_local_open()
            })
    }
    fn change(&self, from: usize, to: usize) -> Result<Option<ActionLease>, String> {
        let transition = || {
            self.ensure_local_open()?;
            self.0
                .state
                .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
                .map(|_| ())
                .map_err(|_| "动作已失效".to_owned())
        };
        if from & IN_FLIGHT == 0 && to & IN_FLIGHT != 0 {
            let lease = self
                .gate()
                .acquire_scoped_with(self.scope_revision(), transition)?;
            return Ok(Some(lease));
        }
        self.gate()
            .confirm_scoped_with(self.scope_revision(), transition)?;
        Ok(None)
    }
    pub fn interrupt(&self, plan: &Plan) -> Result<Option<Plan>, String> {
        self.stop();
        let prior = self.0.state.fetch_or(CLOSED, Ordering::AcqRel);
        if plan.pilot() || plan.last().op == Op::Shortcut {
            return Err("已让出控制，已提交的操作不会重放。请说明下一步".into());
        }
        if prior & IN_FLIGHT != 0 {
            return Err("操作结果待核对，已停止，不会重放".into());
        }
        if self.gate().is_unknown() {
            return Err("操作结果待核对，已停止，不会重放".into());
        }
        if prior & CLOSED != 0 {
            return Err("该任务已结束".into());
        }
        Ok((prior < plan.0.len()).then(|| Plan(plan.0[prior..].to_vec())))
    }

    pub fn action_id(&self) -> Option<ActionId> {
        self.action_ticket().map(|ticket| ticket.action)
    }
    pub fn finish_action(&self, lease: ActionLease, outcome: ActionOutcome) -> Result<(), String> {
        self.gate().complete(lease, outcome)
    }
    pub fn release_action(&self, lease: ActionLease) -> Result<(), String> {
        self.gate().release_unsubmitted(lease)
    }
    // Close an action that failed after its reservation. An unsubmitted
    // failure releases the slot so a deterministic retry is possible; a
    // failure after the native boundary becomes sticky UNKNOWN and is never
    // replayed.
    pub fn abort_lease(&self, lease: ActionLease) -> Result<(), String> {
        self.gate().abort(lease)
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Bounds(pub f64, pub f64, pub f64, pub f64);
pub enum Notice {
    Usage(crate::model::Usage),
    Progress(String),
    Located(Bounds, String),
    Confirm(Bounds, String, Sender<()>, Instant),
    Verified(String),
}

// Waiting must distinguish a proven absence from an incomplete observation.
// A sparse AX response, a focused-app mismatch, or an observation that has
// not settled cannot prove that a control does not exist.
pub enum WaitProbe<T> {
    Found(T, Bounds),
    AbsentSettled,
    AbsentProvisional,
}

pub trait Desktop {
    type Target;
    fn switch(
        &mut self,
        _name: &str,
        _launch: bool,
        _cancel: &Cancel,
        _lease: ActionLease,
    ) -> Result<(), String> {
        Err("练习中不能切换应用".into())
    }
    fn baidu(
        &mut self,
        _browser: &str,
        _query: &str,
        _cancel: &Cancel,
        _lease: ActionLease,
    ) -> Result<(), String> {
        Err("练习中不能打开网页".into())
    }
    fn resource(
        &mut self,
        _step: &Step,
        _cancel: &Cancel,
        _lease: ActionLease,
    ) -> Result<String, String> {
        Err("练习中不能打开文件或网页".into())
    }
    fn mark(&mut self, _label: &str, _cancel: &Cancel) -> Result<Bounds, String> {
        Err("练习中不能标注屏幕".into())
    }
    fn scroll(&mut self, _lines: i32, _cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
        Err("练习中不能滚动窗口".into())
    }
    fn find(
        &mut self,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Self::Target, Bounds)>, String>;
    fn wait_probe(
        &mut self,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<WaitProbe<Self::Target>, String> {
        match self.find(step, cancel)? {
            Some((target, bounds)) => Ok(WaitProbe::Found(target, bounds)),
            None if self.absence_settled(step, cancel)? => Ok(WaitProbe::AbsentSettled),
            None => Ok(WaitProbe::AbsentProvisional),
        }
    }
    // Some target types can prove that a complete, settled observation no
    // longer contains the requested control. The default stays conservative
    // so mocks and lifecycle-only targets keep the ordinary wait behavior.
    fn absence_settled(&mut self, _step: &Step, _cancel: &Cancel) -> Result<bool, String> {
        Ok(false)
    }
    fn checked(&self, target: &Self::Target) -> Option<bool>;
    fn press(
        &mut self,
        step: &Step,
        target: Self::Target,
        cancel: &Cancel,
        lease: ActionLease,
    ) -> Result<(), String>;
    fn fill(
        &mut self,
        _step: &Step,
        _text: &str,
        _target: Self::Target,
        _cancel: &Cancel,
        _lease: ActionLease,
    ) -> Result<(), String> {
        Err("当前环境不支持填写字段".into())
    }
}
pub const CONFIRM: Duration = Duration::from_secs(15);
pub(crate) fn await_permission(
    rx: Receiver<()>,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<(), String> {
    loop {
        cancel.check()?;
        if Instant::now() >= deadline {
            return Err("确认已过期，操作已取消".into());
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(()) if Instant::now() < deadline => return cancel.check(),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err("已取消本次操作".into()),
        }
    }
}
fn observe<D: Desktop>(
    desktop: &mut D,
    step: &Step,
    cancel: &Cancel,
    timeout: Duration,
    verify: bool,
) -> Result<(D::Target, Bounds), String> {
    let start = Instant::now();
    let mut unconfirmed_absence = false;
    loop {
        cancel.check()?;
        let observation = desktop.wait_probe(step, cancel)?;
        cancel.check()?;
        match observation {
            WaitProbe::Found(target, frame)
                if !verify || desktop.checked(&target) == step.wanted() =>
            {
                return Ok((target, frame));
            }
            WaitProbe::AbsentSettled => {
                return Err(format!(
                    "找不到「{}」，已确认当前窗口稳定且没有该目标",
                    step.label
                ));
            }
            WaitProbe::AbsentProvisional => {
                unconfirmed_absence = true;
            }
            WaitProbe::Found(..) => {}
        }
        if start.elapsed() >= timeout {
            return Err(if verify {
                "未能核实变更，已停止，不会重复点击".into()
            } else if unconfirmed_absence {
                format!(
                    "[BLOCKED_OBSERVATION_INCOMPLETE] 观察不完整，暂时无法确认「{}」是否存在；未把稀疏或未稳定观察当作目标不存在",
                    step.label
                )
            } else {
                format!("找不到「{}」，已停止", step.label)
            });
        }
        cancel.check()?;
        std::thread::sleep(Duration::from_millis(65));
        cancel.check()?;
    }
}
pub fn run<D: Desktop>(
    desktop: &mut D,
    plan: Plan,
    cancel: &Cancel,
    tell: impl FnMut(Notice),
) -> Result<String, String> {
    run_inner(desktop, plan, cancel, tell)
}

struct ActionCleanup<'a> {
    cancel: &'a Cancel,
    lease: Option<ActionLease>,
    opened: usize,
}

impl<'a> ActionCleanup<'a> {
    fn new(cancel: &'a Cancel, lease: ActionLease, opened: usize) -> Self {
        Self {
            cancel,
            lease: Some(lease),
            opened,
        }
    }

    fn rollback(&self) -> Result<(), String> {
        let rolled_back = self.opened & !IN_FLIGHT;
        self.cancel
            .0
            .state
            .compare_exchange(
                self.opened,
                rolled_back,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map(|_| ())
            .map_err(|_| "动作已失效".to_owned())
    }

    fn finish(mut self, outcome: ActionOutcome) -> Result<(), String> {
        let Some(lease) = self.lease else {
            return Ok(());
        };
        let next = self.opened & !IN_FLIGHT;
        let confirm = || {
            self.cancel
                .0
                .state
                .compare_exchange(self.opened, next + 1, Ordering::AcqRel, Ordering::Acquire)
                .map(|_| ())
                .map_err(|_| "动作已失效".to_owned())
        };
        let result = match lease {
            ActionLease::Owned(_) => self.cancel.gate().complete_with(lease, outcome, confirm),
            ActionLease::Borrowed(_) => self.cancel.gate().confirm_shared_with(lease, confirm),
        };
        // Keep the lease until the terminal receipt was actually accepted.
        // If confirmation fails, Drop must still close the reserved slot and
        // turn a dispatched action into sticky UNKNOWN.
        result?;
        self.lease = None;
        Ok(())
    }
}

impl Drop for ActionCleanup<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let confirm = || self.rollback();
            match lease {
                ActionLease::Owned(_) => {
                    let _ = self.cancel.gate().abort_with(lease, confirm);
                }
                ActionLease::Borrowed(_) => {
                    let _ = self.cancel.gate().confirm_shared_with(lease, confirm);
                }
            }
        }
    }
}

/// Owns one outer write slot across a complete tool/task operation. The slot
/// is only retired once a terminal receipt is accepted, so every early return
/// and unwind has exactly one cleanup path. A dispatched but unsettled action
/// is converted to sticky UNKNOWN by `abort_with`; it is never replayed.
pub struct ActionGuard {
    cancel: Cancel,
    lease: Option<ActionLease>,
}

impl ActionGuard {
    pub fn new(cancel: &Cancel, lease: ActionLease) -> Result<Self, String> {
        if !lease.is_owned() {
            return Err("外层工具必须拥有独立动作票据".into());
        }
        if !cancel.lease_is_current(lease)? {
            return Err("动作票据已失效".into());
        }
        Ok(Self {
            cancel: cancel.clone(),
            lease: Some(lease),
        })
    }

    pub fn ticket(&self) -> Option<ActionTicket> {
        self.lease.map(ActionLease::ticket)
    }

    pub fn lease(&self) -> Result<ActionLease, String> {
        self.lease.ok_or_else(|| "动作票据已提交".to_owned())
    }

    fn settle_inner(
        &mut self,
        outcome: ActionOutcome,
        preserve_existing_terminal: bool,
        observation: Option<crate::coordinator::ObservationSnapshot>,
    ) -> Result<(), String> {
        let lease = self.lease.ok_or_else(|| "动作票据已提交".to_owned())?;
        if self
            .cancel
            .gate()
            .terminal_receipt(lease.ticket())
            .is_some()
        {
            self.lease = None;
            return if preserve_existing_terminal {
                Ok(())
            } else {
                Err("动作已形成终态，不能重复提交结果".into())
            };
        }
        let result = match outcome {
            ActionOutcome::Succeeded => {
                self.cancel
                    .gate()
                    .complete_with_observation(lease, outcome, observation, || Ok(()))
            }
            ActionOutcome::Failed => {
                let permit = match self.cancel.lease_is_current(lease) {
                    Ok(permit) => permit,
                    Err(error) => {
                        if self
                            .cancel
                            .gate()
                            .terminal_receipt(lease.ticket())
                            .is_some()
                        {
                            self.lease = None;
                            return if preserve_existing_terminal {
                                Ok(())
                            } else {
                                Err("动作已形成终态，不能提交失败结果".into())
                            };
                        }
                        return Err(error);
                    }
                };
                if !permit {
                    if self
                        .cancel
                        .gate()
                        .terminal_receipt(lease.ticket())
                        .is_some()
                    {
                        self.lease = None;
                        return if preserve_existing_terminal {
                            Ok(())
                        } else {
                            Err("动作已形成终态，不能提交失败结果".into())
                        };
                    }
                    return Err("动作票据已失效".into());
                }
                self.cancel.abort_lease(lease)
            }
            ActionOutcome::Unknown => self.cancel.finish_action(lease, outcome),
            ActionOutcome::Unsubmitted => {
                return Err("动作结果不能保持未提交".into());
            }
        };
        if let Err(error) = result {
            if self
                .cancel
                .gate()
                .terminal_receipt(lease.ticket())
                .is_some()
            {
                self.lease = None;
                return if preserve_existing_terminal {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            return Err(error);
        }
        self.lease = None;
        Ok(())
    }

    fn settle(&mut self, outcome: ActionOutcome) -> Result<(), String> {
        self.settle_inner(outcome, false, None)
    }

    pub fn succeed(&mut self) -> Result<(), String> {
        self.settle(ActionOutcome::Succeeded)
    }

    pub fn fail(&mut self) -> Result<(), String> {
        self.settle(ActionOutcome::Failed)
    }

    pub fn unknown(&mut self) -> Result<(), String> {
        self.settle(ActionOutcome::Unknown)
    }

    pub fn finish(&mut self, outcome: ActionOutcome) -> Result<(), String> {
        self.settle(outcome)
    }

    // Workflows settle only after all their error paths have converged. Stop,
    // correction or an unresolved native dispatch may already have produced
    // the one allowed terminal receipt; that receipt is authoritative and
    // must be preserved instead of overwritten by the workflow's summary.
    pub fn finish_preserving_terminal(
        &mut self,
        outcome: ActionOutcome,
        observation: Option<crate::coordinator::ObservationSnapshot>,
    ) -> Result<(), String> {
        self.settle_inner(outcome, true, observation)
    }
}

impl Drop for ActionGuard {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = self.cancel.abort_lease(lease);
        }
    }
}

fn run_inner<D: Desktop>(
    desktop: &mut D,
    plan: Plan,
    cancel: &Cancel,
    mut tell: impl FnMut(Notice),
) -> Result<String, String> {
    let total = plan.0.len();
    let mut presses = 0;
    let mut submitted = 0usize;
    let mut verified_steps = 0usize;
    let mut filled = None;
    for (i, step) in plan.0.iter().enumerate() {
        cancel.check()?;
        let started = Instant::now();
        let caption = format!("{}/{}  {}", i + 1, total, step.describe());
        tell(Notice::Progress(caption.clone()));
        match step.op {
            Op::Assist | Op::Shortcut => return Err("请通过交互式执行器运行此操作".into()),
            Op::Digest => return Err("请通过交互式执行器运行此操作".into()),
            Op::Document | Op::Folder | Op::Web => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                let result = desktop.resource(step, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                if step.op == Op::Document {
                    verified_steps += 1;
                    tell(Notice::Verified(result.clone()));
                } else {
                    submitted += 1;
                    tell(Notice::Progress(result.clone()));
                }
                if total == 1 {
                    return Ok(result);
                }
                continue;
            }
            Op::Baidu => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                let query = step.text.as_deref().expect("validated Baidu request");
                desktop.baidu(&step.label, query, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                tell(Notice::Progress("浏览器已接收百度页面请求".into()));
                return Ok(if query.is_empty() {
                    "已向浏览器发送百度首页请求 · 可以继续说「百度搜索」和关键词".into()
                } else {
                    "已向浏览器提交百度搜索".into()
                });
            }
            Op::Scroll => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                let lines = step
                    .label
                    .parse::<i32>()
                    .map_err(|_| "滚动行数无效".to_string())?;
                desktop.scroll(lines, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                submitted += 1;
                tell(Notice::Progress(format!("{caption} · 已提交滚动")));
                continue;
            }
            Op::Switch | Op::Open => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                desktop.switch(&step.label, step.op == Op::Open, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                submitted += 1;
                tell(Notice::Progress(format!("{caption} · 已切换前台应用")));
                continue;
            }
            Op::Mark => {
                let frame = desktop.mark(&step.label, cancel)?;
                cancel.change(i, i + 1)?;
                tell(Notice::Located(frame, caption));
                continue;
            }
            _ => {}
        }
        let timeout = if step.op == Op::Wait {
            Duration::from_secs(12)
        } else if i > 0 {
            Duration::from_secs(3)
        } else {
            Duration::ZERO
        };
        let (target, frame) = observe(desktop, step, cancel, timeout, false)?;
        if !step.modifies() {
            cancel.change(i, i + 1)?;
            verified_steps += 1;
            tell(Notice::Located(frame, caption));
            continue;
        }
        if let Some(wanted) = step.wanted() {
            if desktop.checked(&target) == Some(wanted) {
                cancel.change(i, i + 1)?;
                verified_steps += 1;
                tell(Notice::Verified(format!("{caption} · 已是目标状态")));
                continue;
            }
            // An unknown state no longer stops the plan: the desktop layer
            // either writes the wanted value idempotently (Chromium web AX
            // hides AXValue but accepts writes) or refuses outright — it
            // never blind-toggles.
        }
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + CONFIRM;
        let preview = match &step.text {
            Some(text) => format!("{caption} · 将字段内容设为「{text}」"),
            None => caption.clone(),
        };
        let observed_ms = started.elapsed().as_millis();
        tell(Notice::Confirm(frame, preview, tx, deadline));
        await_permission(rx, deadline, cancel)?;
        let lease = cancel
            .change(i, i | IN_FLIGHT)?
            .expect("entering an action slot returns a lease");
        let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
        if let Some(text) = &step.text {
            let approved = Instant::now();
            desktop.fill(step, text, target, cancel, lease)?;
            let filled_ms = approved.elapsed().as_millis();
            cleanup.finish(ActionOutcome::Succeeded)?;
            verified_steps += 1;
            filled = Some((step.label.clone(), text.chars().count()));
            tell(Notice::Verified(format!(
                "{caption} · 已读回字段 · 定位 {observed_ms} ms · 执行 {filled_ms} ms · 确认后核验 {} ms",
                approved.elapsed().as_millis() - filled_ms
            )));
        } else if step.wanted().is_some() {
            let was_known = desktop.checked(&target).is_some();
            desktop.press(step, target, cancel, lease)?;
            match observe(desktop, step, cancel, Duration::from_secs(2), true) {
                Ok(_) => {
                    cleanup.finish(ActionOutcome::Succeeded)?;
                    verified_steps += 1;
                    tell(Notice::Verified(format!("{caption} · 状态已核实")));
                }
                Err(e) => {
                    if was_known {
                        return Err(e);
                    }
                    // The app never exposed the checkbox state, so the
                    // post-write lookup can never confirm it. The action was
                    // committed once — report honestly instead of looping.
                    cleanup.finish(ActionOutcome::Unknown)?;
                    submitted += 1;
                    tell(Notice::Progress(format!(
                        "{caption} · 已提交（应用未暴露复选框状态，无法核实）"
                    )));
                }
            }
        } else {
            let pressed = Instant::now();
            desktop.press(step, target, cancel, lease)?;
            let press_ms = pressed.elapsed().as_millis();
            cleanup.finish(ActionOutcome::Succeeded)?;
            presses += 1;
            submitted += 1;
            tell(Notice::Progress(format!(
                "{caption} · 已提交按键 · 定位 {observed_ms} ms · 执行 {press_ms} ms"
            )));
        }
    }
    cancel.check()?;
    Ok(if let Some((label, chars)) = filled {
        if total == 1 {
            format!(
                "已向「{label}」写入并精确读回 {chars} 字，AXValue 与预期完整一致；无需再次 ui_inspect 或 screen_read。"
            )
        } else if submitted > 0 {
            format!(
                "已处理 {total} 步 · {verified_steps} 步已核实 · {submitted} 步仅确认提交，结果尚未独立核验；已向「{label}」写入并精确读回 {chars} 字，AXValue 与预期完整一致"
            )
        } else {
            format!(
                "已核实 {total} 步；已向「{label}」写入并精确读回 {chars} 字，AXValue 与预期完整一致；无需再次 ui_inspect 或 screen_read。"
            )
        }
    } else if submitted > 0 {
        format!(
            "已处理 {total} 步 · {verified_steps} 步已核实 · {submitted} 步仅确认提交，结果尚未独立核验{}",
            if presses > 0 {
                format!(" · {presses} 次按钮操作仅确认提交")
            } else {
                String::new()
            }
        )
    } else {
        format!("已核实 {total} 步")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correction_retires_old_scopes_without_cancelling_task() {
        let task = Cancel::default();
        let old = task.scoped();
        let nested = old.scoped();
        old.begin_tool_plan().unwrap();
        old.change(0, IN_FLIGHT).unwrap();
        task.revise();
        assert!(old.superseded() && nested.superseded());
        assert_eq!(old.check().unwrap_err(), "意图已更新");
        assert!(old.change(IN_FLIGHT, 1).is_err());
        task.check().unwrap();
        let next = task.scoped();
        next.begin_tool_plan().unwrap();
        next.change(0, IN_FLIGHT).unwrap();
        task.stop();
        assert_eq!(next.check().unwrap_err(), "已取消");
        assert!(task.scoped().check().is_err());
    }
    #[test]
    fn completion_and_correction_have_one_winner() {
        let cancelled = Cancel::default();
        let old = cancelled.scoped();
        assert!(cancelled.revise());
        assert!(!old.try_finish());
        assert!(cancelled.scoped().try_finish());
        assert!(!cancelled.revise());
        let completed = Cancel::default();
        assert!(completed.scoped().try_finish());
        assert!(!completed.revise());
    }
    #[test]
    fn guarded_sequences_reject_unguarded_or_out_of_scope_actions() {
        use serde_json::json;
        for value in [
            json!([{"op":"press","label":"A"},{"op":"press","label":"B"},{"op":"wait","label":"done"}]),
            json!([{"op":"open","label":"Safari"},{"op":"wait","label":"done"}]),
            json!([{"op":"wait","label":"done"},{"op":"press","label":"A"}]),
            json!([{"op":"press","label":"A","script":"bad"},{"op":"wait","label":"done"}]),
        ] {
            assert!(Plan::guarded_steps(value).is_err());
        }
        let steps =
            Plan::guarded_steps(json!([{"op":"press","label":"A"},{"op":"wait","label":"done"}]))
                .unwrap();
        assert_eq!(steps.len(), 2);
    }
    #[test]
    fn guarded_sequence_stops_at_failed_postcondition_without_replaying() {
        use serde_json::json;
        struct Window {
            clicks: Vec<String>,
        }
        impl Desktop for Window {
            type Target = ();
            fn find(&mut self, step: &Step, _: &Cancel) -> Result<Option<((), Bounds)>, String> {
                if step.label == "required" {
                    return Err("postcondition absent".into());
                }
                Ok(Some(((), Bounds(0., 0., 10., 10.))))
            }
            fn checked(&self, _: &()) -> Option<bool> {
                None
            }
            fn press(
                &mut self,
                step: &Step,
                _: (),
                cancel: &Cancel,
                _lease: ActionLease,
            ) -> Result<(), String> {
                cancel.check()?;
                self.clicks.push(step.label.clone());
                Ok(())
            }
        }
        let steps = Plan::guarded_steps(json!([
            {"op":"press","label":"first"},{"op":"wait","label":"required"},
            {"op":"press","label":"second"},{"op":"wait","label":"done"}]))
        .unwrap();
        let mut window = Window { clicks: Vec::new() };
        let outcome = run(
            &mut window,
            Plan::from_steps(steps).unwrap(),
            &Cancel::default(),
            |notice| {
                if let Notice::Confirm(_, _, tx, _) = notice {
                    tx.send(()).unwrap();
                }
            },
        );
        assert!(outcome.is_err());
        assert_eq!(window.clicks, ["first"]);
    }
    #[derive(Default)]
    struct Fake {
        checked: Option<bool>,
        calls: usize,
        presses: usize,
        fills: Vec<String>,
        fill_unverified: bool,
        appears_after: usize,
        changed: bool,
        trace: Vec<String>,
    }
    impl Desktop for Fake {
        type Target = Option<bool>;
        fn baidu(
            &mut self,
            browser: &str,
            query: &str,
            c: &Cancel,
            _lease: ActionLease,
        ) -> Result<(), String> {
            c.check()?;
            self.trace.push(browser.into());
            self.trace.push(query.into());
            Ok(())
        }
        fn switch(
            &mut self,
            name: &str,
            launch: bool,
            c: &Cancel,
            _lease: ActionLease,
        ) -> Result<(), String> {
            c.check()?;
            if name == "不存在" {
                return Err("missing".into());
            }
            self.trace.push(if launch {
                format!("open {name}")
            } else {
                name.into()
            });
            Ok(())
        }
        fn mark(&mut self, label: &str, c: &Cancel) -> Result<Bounds, String> {
            c.check()?;
            self.trace.push(label.into());
            Ok(Bounds(0., 0., 1., 1.))
        }
        fn find(&mut self, _: &Step, _: &Cancel) -> Result<Option<(Self::Target, Bounds)>, String> {
            self.calls += 1;
            Ok((self.calls > self.appears_after)
                .then_some((self.checked, Bounds(0., 0., 30., 20.))))
        }
        fn checked(&self, t: &Self::Target) -> Option<bool> {
            *t
        }
        fn press(
            &mut self,
            step: &Step,
            _: Self::Target,
            cancel: &Cancel,
            _lease: ActionLease,
        ) -> Result<(), String> {
            cancel.check()?;
            if self.changed {
                return Err("changed".into());
            }
            self.presses += 1;
            self.checked = step.wanted();
            Ok(())
        }
        fn fill(
            &mut self,
            _: &Step,
            text: &str,
            _: Self::Target,
            cancel: &Cancel,
            lease: ActionLease,
        ) -> Result<(), String> {
            cancel.check()?;
            self.fills.push(text.into());
            cancel.mark_dispatched(lease)?;
            if self.fill_unverified {
                return Err("读回失败".into());
            }
            Ok(())
        }
    }
    fn plan(s: &str) -> Plan {
        Plan::local(s).unwrap()
    }
    #[test]
    fn scroll_parses_lines_and_direction() {
        assert_eq!(plan("向下滚动 5 行").summary(), "滚动 -5 行");
        assert_eq!(plan("向上滚动 3 行").summary(), "滚动 3 行");
        assert_eq!(plan("滚动 2 行").summary(), "滚动 -2 行");
        let p = plan("切换到 Chrome，向下滚动 5 行");
        assert_eq!(p.0[1].describe(), "滚动 -5 行");
        assert!(Plan::local("向下滚动 0 行").is_err());
        assert!(Plan::local("向下滚动 13 行").is_err());
    }
    #[test]
    fn compound_search_then_desktop_digest() {
        let p = plan("打开电脑浏览器，搜索一下今天的天气之后呢，把内容整理以后放到我的电脑桌面");
        assert_eq!(
            p.summary(),
            "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的天气」 → 整理搜索结果并保存到桌面「今天的天气整理」"
        );
        assert_eq!(p.last_search_query().as_deref(), Some("今天的天气"));
        assert_eq!(p.digest_query().as_deref(), Some("今天的天气"));
        let lead = p.before_digest().unwrap();
        assert_eq!(
            lead.summary(),
            "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的天气」"
        );
        let m = Plan::parse_for(
            r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器","text":"今天的天气"},{"op":"digest","label":"今天的天气整理","text":"今天的天气"}]"#,
            "打开浏览器，搜索今天的天气，把内容整理放到桌面",
        )
        .unwrap();
        assert_eq!(m.summary(), p.summary());
        assert!(
            Plan::parse_for(
                r#"[{"op":"digest","label":"x"},{"op":"open","label":"浏览器"}]"#,
                "整理到桌面"
            )
            .is_err()
        );
    }
    #[test]
    fn colloquial_browser_search_parses_locally() {
        let p = plan("你好，打开一下我的浏览器，搜索一下小富歌技术博客");
        assert_eq!(p.summary(), "用「默认浏览器」在百度搜索「小富歌技术博客」");
        assert!(p.starts_with_switch() && !p.requires_ax());
    }
    fn approve(n: Notice) {
        if let Notice::Confirm(_, _, tx, _) = n {
            tx.send(()).unwrap();
        }
    }
    #[test]
    fn independent_find_then_click() {
        let mut desktop = Fake::default();
        let cancel = Cancel::default();
        for cmd in ["定位 保存", "点击 保存"] {
            cancel.begin_tool_plan().unwrap();
            run(&mut desktop, plan(cmd), &cancel, approve).unwrap();
        }
        assert_eq!(desktop.presses, 1);
    }
    #[test]
    fn no_side_effect_for_read() {
        let mut d = Fake::default();
        run(
            &mut d,
            plan("定位 保存，然后等待 预览"),
            &Cancel::default(),
            |n| assert!(!matches!(n, Notice::Confirm(..))),
        )
        .unwrap();
        assert_eq!(d.presses, 0)
    }
    #[test]
    fn invalid_plans_fail_closed() {
        for raw in [
            r#"[]"#,
            r#"[{"op":"shell","label":"x"}]"#,
            r#"[{"op":"press","label":"x","auto":true}]"#,
            r#"[{"op":"press","label":"  "}]"#,
            r#"[{"op":"press","label":"a\nb"}]"#,
            "点击 x",
        ] {
            assert!(Plan::parse_for(raw, "").is_err())
        }
        assert!(Plan::local(&"点击 A，".repeat(13)).is_err());
        assert!(Plan::local("点击 A，然后不要点击 B").is_err());
    }
    #[test]
    fn default_browser_uses_local_action_and_keeps_user_text() {
        use crate::navigation::{Route, route};
        for phrase in [
            "打开我的浏览器",
            "打开浏览器",
            "请帮我打开一下我的默认浏览器。",
            "麻烦把我的浏览器打开吧",
            "启动系统默认浏览器",
            "打开网页浏览器",
            "打开一下我的电脑浏览器",
            "打开电脑上的浏览器",
            "打开电脑浏览器",
            "打开一下浏览器吧",
            "打开浏览器软件",
            "帮我打开我的电脑上的浏览器",
        ] {
            assert_eq!(route(phrase), Route::Sequence, "{phrase}");
            let p = plan(phrase);
            assert_eq!(p.summary(), "打开「默认浏览器」");
            let mut d = Fake::default();
            run(&mut d, p, &Cancel::default(), drop).unwrap();
            assert_eq!(d.trace, ["open 默认浏览器"]);
        }
        assert_eq!(plan("切换到我的浏览器").summary(), "切换到「默认浏览器」");
        assert_eq!(plan("打开我的世界").last().label, "我的世界");
        assert_eq!(plan("打开我的谷歌浏览器").last().label, "谷歌浏览器");
        assert_eq!(
            plan("打开我的浏览器，然后在搜索框输入我的浏览器")
                .last()
                .text
                .as_deref(),
            Some("我的浏览器")
        );
        let q = plan("打开我的浏览器，然后百度搜索 我的浏览器");
        assert_eq!(q.last().label, "默认浏览器");
        assert_eq!(q.last().text.as_deref(), Some("我的浏览器"));
        for q in [
            "不要打开我的浏览器",
            "怎么打开我的浏览器",
            "打开我的浏览器吗？",
            "你能打开浏览器吗",
        ] {
            assert_eq!(route(q), Route::Other);
        }
    }
    #[test]
    fn generated_plan_only_changes_app_once_and_then_verifies() {
        let request = "调出我平常用的浏览器找到下载";
        let p = Plan::parse_for(
            r#"[{"op":"open","label":"浏览器"},{"op":"find","label":"下载"}]"#,
            request,
        )
        .unwrap();
        let mut d = Fake::default();
        run(&mut d, p, &Cancel::default(), drop).unwrap();
        assert_eq!(d.trace, ["open 默认浏览器"]);
        assert_eq!(d.calls, 1);
        for raw in [
            r#"[{"op":"open","label":"Safari"}]"#,
            r#"[{"op":"open","label":"浏览器"},{"op":"switch","label":"浏览器"}]"#,
            r#"[{"op":"open","label":"https://example.org"}]"#,
        ] {
            assert!(Plan::parse_for(raw, request).is_err());
        }
        assert!(
            Plan::parse_for(r#"[{"op":"open","label":"浏览器"}]"#, "帮我调出谷歌浏览器").is_err()
        );
    }
    #[test]
    fn model_plans_can_type_and_search() {
        let request = "打开我的浏览器，搜索一下今天的新闻";
        let p = Plan::parse_for(
            r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器","text":"今天的新闻"}]"#,
            request,
        )
        .unwrap();
        assert_eq!(
            p.summary(),
            "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的新闻」"
        );
        let mut d = Fake::default();
        run(&mut d, p, &Cancel::default(), drop).unwrap();
        assert_eq!(d.trace, ["open 默认浏览器", "默认浏览器", "今天的新闻"]);
        let t = Plan::parse_for(
            r#"[{"op":"open","label":"访达"},{"op":"type","label":"搜索","text":"报告"}]"#,
            "打开访达，在搜索输入报告",
        )
        .unwrap();
        assert!(t.last().op == Op::Type && t.last().text.as_deref() == Some("报告"));
        for raw in [
            r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器"}]"#,
            r#"[{"op":"baidu","label":"默认浏览器","text":"x"},{"op":"find","label":"x"}]"#,
            r#"[{"op":"baidu","label":"文本编辑","text":"x"}]"#,
            r#"[{"op":"open","label":"访达"},{"op":"type","label":"搜索","text":"\u{202e}x"}]"#,
        ] {
            assert!(
                Plan::parse_for(raw, "打开我的浏览器搜索一下").is_err(),
                "{raw}"
            );
        }
    }
    #[test]
    fn vendor_expanded_app_names_stay_grounded() {
        let p = Plan::parse_for(
            r#"[{"op":"open","label":"Microsoft Excel"}]"#,
            "打开 excel 汇总成图表数据",
        )
        .unwrap();
        assert_eq!(p.opening(), Some("Microsoft Excel"));
        assert!(
            Plan::parse_for(
                r#"[{"op":"open","label":"Microsoft Word"}]"#,
                "打开 excel 汇总成图表数据"
            )
            .is_err(),
            "a different product is still ungrounded"
        );
    }
    #[test]
    fn model_plan_can_hand_off_to_the_screen_agent() {
        let request = "打开我的浏览器，去京东看看手机壳的价格";
        let raw = r#"[{"op":"open","label":"默认浏览器"},{"op":"assist","label":"看屏操作","text":"打开我的浏览器，去京东看看手机壳的价格"}]"#;
        let p = Plan::parse_for(raw, request).unwrap();
        assert!(p.pilot() && p.starts_with_switch() && p.needs_video());
        let lead = p.before_assist().unwrap();
        assert_eq!(lead.summary(), "打开「默认浏览器」");
        assert_eq!(lead.0.len(), 1);
        assert!(
            Plan::parse_for(raw, "打开计算器").is_err(),
            "ungrounded app"
        );
        for bad in [
            r#"[{"op":"assist","label":"看屏操作"}]"#,
            r#"[{"op":"assist","label":"看图操作","text":""}]"#,
            r#"[{"op":"assist","label":"自由操作","text":"x"}]"#,
            r#"[{"op":"assist","label":"看屏操作","text":"x"},{"op":"find","label":"x"}]"#,
        ] {
            assert!(Plan::parse_for(bad, request).is_err(), "{bad}");
        }
        assert!(plan("打开我的浏览器").before_assist().is_none());
    }
    #[test]
    fn review_only_gates_plans_that_change_something() {
        let search = Plan::parse_for(
            r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器","text":"今天的天气"}]"#,
            "打开电脑上的浏览器之后，随意搜一个内容就行",
        )
        .unwrap();
        assert!(!search.needs_review());
        assert!(!plan("打开我的浏览器，然后定位 下载").needs_review());
        assert!(
            Plan::parse_for(
                r#"[{"op":"open","label":"默认浏览器"},{"op":"press","label":"下载"}]"#,
                "打开我的浏览器并点下载"
            )
            .unwrap()
            .needs_review()
        );
        assert!(
            Plan::parse_for(
                r#"[{"op":"open","label":"访达"},{"op":"type","label":"搜索","text":"报告"}]"#,
                "打开访达在搜索输入报告"
            )
            .unwrap()
            .needs_review()
        );
        assert!(
            Plan::parse_for(
                r#"[{"op":"open","label":"默认浏览器"},{"op":"assist","label":"看屏操作","text":"去京东看看"}]"#,
                "打开我的浏览器去京东看看"
            )
            .unwrap()
            .needs_review()
        );
        assert!(
            Plan::parse_for(
                r#"[{"op":"assist","label":"看屏操作","text":"帮我看看"}]"#,
                "帮我看看"
            )
            .unwrap()
            .needs_review()
        );
    }
    #[test]
    fn launch_is_local_and_verified_before_follow_up() {
        let mut d = Fake::default();
        let p = plan("你好，请帮我打开瓦砾一片，然后定位 设置");
        assert_eq!(
            crate::navigation::app_query(&p.0[0].label).as_deref(),
            Some("waliapi")
        );
        assert!(p.starts_with_switch() && p.requires_desktop());
        run(&mut d, p, &Cancel::default(), drop).unwrap();
        assert_eq!(d.trace, ["open 瓦砾一片"]);
        assert_eq!(d.calls, 1);
        assert!(
            run(
                &mut d,
                plan("启动 不存在，然后定位 设置"),
                &Cancel::default(),
                drop
            )
            .is_err()
        );
        assert_eq!(d.calls, 1);
        assert!(Plan::parse_for(r#"[{"op":"open","label":"WaLiAPI"}]"#, "打开计算器").is_err());
        assert!(Plan::local("打开").is_err());
        assert!(Plan::local("打开 WaLiAPI，然后不要点击设置").is_err());
    }
    #[test]
    fn model_and_local_agree() {
        let p = Plan::parse_for(
            r#"[{"op":"enable","label":"同步"},{"op":"find","label":"完成"}]"#,
            "勾选同步，找到完成",
        )
        .unwrap();
        assert_eq!(p.0, plan("勾选 同步，然后定位 完成").0)
    }
    #[test]
    fn cancel_after_confirmation() {
        let mut d = Fake::default();
        let c = Cancel::default();
        let r = run(&mut d, plan("点击 A"), &c, |n| {
            if let Notice::Confirm(_, _, tx, _) = n {
                tx.send(()).unwrap();
                c.stop()
            }
        });
        assert!(r.is_err());
        assert_eq!(d.presses, 0)
    }
    #[test]
    fn expired_even_if_queued() {
        let (tx, rx) = mpsc::channel();
        tx.send(()).unwrap();
        assert!(await_permission(rx, Instant::now(), &Cancel::default()).is_err())
    }
    #[test]
    fn no_confirmation_no_click() {
        let mut d = Fake::default();
        assert!(run(&mut d, plan("点击 A"), &Cancel::default(), drop).is_err());
        assert_eq!(d.presses, 0)
    }
    #[test]
    fn one_confirmation_one_click() {
        let mut d = Fake::default();
        let mut prompts = 0;
        let r = run(
            &mut d,
            plan("点击 A，然后点击 B"),
            &Cancel::default(),
            |n| {
                if let Notice::Confirm(_, _, tx, _) = n {
                    prompts += 1;
                    if prompts == 1 {
                        tx.send(()).unwrap()
                    }
                }
            },
        );
        assert!(r.is_err());
        assert_eq!(d.presses, 1)
    }
    #[test]
    fn skip_then_verify() {
        let mut d = Fake {
            checked: Some(true),
            ..Fake::default()
        };
        run(
            &mut d,
            plan("勾选 A，然后取消勾选 A"),
            &Cancel::default(),
            approve,
        )
        .unwrap();
        assert_eq!((d.presses, d.calls, d.checked), (1, 3, Some(false)))
    }
    #[test]
    fn unknown_checkbox_lands_on_target_via_set() {
        // The desktop layer writes the wanted state idempotently (or refuses)
        // when the current state is unreadable — never a blind toggle. The
        // Fake's press already records the wanted state, so the plan verifies.
        let mut d = Fake::default();
        run(&mut d, plan("勾选 A"), &Cancel::default(), approve).unwrap();
        assert_eq!((d.presses, d.checked), (1, Some(true)));
        // Already at the target state: no second click.
        run(&mut d, plan("勾选 A"), &Cancel::default(), approve).unwrap();
        assert_eq!(d.presses, 1)
    }
    #[test]
    fn changed_target_stops_plan() {
        let mut d = Fake {
            changed: true,
            ..Fake::default()
        };
        assert!(
            run(
                &mut d,
                plan("点击 A，然后点击 B"),
                &Cancel::default(),
                approve
            )
            .is_err()
        );
        assert_eq!((d.calls, d.presses), (1, 0))
    }
    #[test]
    fn wait_until_visible() {
        let mut d = Fake {
            appears_after: 1,
            ..Fake::default()
        };
        run(&mut d, plan("等待 完成"), &Cancel::default(), approve).unwrap();
        assert_eq!((d.calls, d.presses), (2, 0))
    }

    struct WaitFake {
        probes: Vec<WaitProbe<Option<bool>>>,
        calls: usize,
        presses: usize,
    }

    impl Desktop for WaitFake {
        type Target = Option<bool>;
        fn find(&mut self, _: &Step, _: &Cancel) -> Result<Option<(Self::Target, Bounds)>, String> {
            panic!("wait_probe must be used directly instead of find plus a second check");
        }
        fn wait_probe(&mut self, _: &Step, _: &Cancel) -> Result<WaitProbe<Self::Target>, String> {
            self.calls += 1;
            if self.probes.is_empty() {
                Ok(WaitProbe::AbsentProvisional)
            } else {
                Ok(self.probes.remove(0))
            }
        }
        fn checked(&self, target: &Self::Target) -> Option<bool> {
            *target
        }
        fn press(
            &mut self,
            _: &Step,
            _: Self::Target,
            _: &Cancel,
            _lease: ActionLease,
        ) -> Result<(), String> {
            self.presses += 1;
            Ok(())
        }
    }

    #[test]
    fn wait_probe_accepts_provisional_then_found_in_two_probes() {
        let mut desktop = WaitFake {
            probes: vec![
                WaitProbe::AbsentProvisional,
                WaitProbe::Found(None, Bounds(0., 0., 30., 20.)),
            ],
            calls: 0,
            presses: 0,
        };
        let step = Plan::local("等待 完成").unwrap().0.remove(0);
        let (_, frame) = observe(
            &mut desktop,
            &step,
            &Cancel::default(),
            Duration::from_millis(200),
            false,
        )
        .unwrap();
        assert_eq!(frame.0, 0.);
        assert_eq!((desktop.calls, desktop.presses), (2, 0));
    }

    #[test]
    fn persistent_provisional_wait_is_not_reported_as_proven_absence() {
        let mut desktop = WaitFake {
            probes: vec![],
            calls: 0,
            presses: 0,
        };
        let step = Plan::local("等待 完成").unwrap().0.remove(0);
        let error = observe(
            &mut desktop,
            &step,
            &Cancel::default(),
            Duration::from_millis(20),
            false,
        )
        .err()
        .unwrap();
        assert!(
            error.starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"),
            "{error}"
        );
        assert!(error.contains("观察不完整"), "{error}");
        assert!(
            error.contains("未把稀疏或未稳定观察当作目标不存在"),
            "{error}"
        );
        assert!(!error.contains("已确认当前窗口稳定且没有该目标"), "{error}");
        assert!(desktop.calls >= 1);
    }

    #[test]
    fn settled_absence_stops_immediately_without_another_probe() {
        let mut desktop = WaitFake {
            probes: vec![WaitProbe::AbsentSettled],
            calls: 0,
            presses: 0,
        };
        let step = Plan::local("等待 完成").unwrap().0.remove(0);
        let error = observe(
            &mut desktop,
            &step,
            &Cancel::default(),
            Duration::from_secs(2),
            false,
        )
        .err()
        .unwrap();
        assert!(error.contains("已确认当前窗口稳定且没有该目标"), "{error}");
        assert_eq!((desktop.calls, desktop.presses), (1, 0));
    }

    #[test]
    fn verify_failure_keeps_its_non_retrying_semantics() {
        let mut desktop = WaitFake {
            probes: vec![WaitProbe::Found(None, Bounds(0., 0., 30., 20.))],
            calls: 0,
            presses: 0,
        };
        let step = Plan::local("勾选 A").unwrap().0.remove(0);
        let error = observe(
            &mut desktop,
            &step,
            &Cancel::default(),
            Duration::ZERO,
            true,
        )
        .err()
        .unwrap();
        assert_eq!(error, "未能核实变更，已停止，不会重复点击");
        assert_eq!((desktop.calls, desktop.presses), (1, 0));
    }

    #[test]
    fn resume_skips_committed() {
        let c = Cancel::default();
        let mut d = Fake::default();
        let original = plan("点击 A，然后点击 B");
        let mut rest = None;
        let result = run(&mut d, original.clone(), &c, |n| match n {
            Notice::Confirm(_, _, tx, _) => tx.send(()).unwrap(),
            Notice::Progress(text) if text.contains("已提交按键") => {
                rest = c.interrupt(&original).unwrap()
            }
            _ => {}
        });
        assert!(result.is_err());
        assert_eq!(d.presses, 1);
        assert_eq!(rest.unwrap().summary(), "点击「B」");
    }
    #[test]
    fn ambiguous_commit_never_replays() {
        let c = Cancel::default();
        c.change(0, IN_FLIGHT).unwrap();
        assert!(c.interrupt(&plan("点击 A")).is_err());
        assert!(c.check().is_err());
        assert!(c.change(IN_FLIGHT, 1).is_err());
    }
    #[test]
    fn sequential_tools_keep_stop_and_uncertain_actions() {
        let c = Cancel::default();
        c.change(0, 1).unwrap();
        c.begin_tool_plan().unwrap();
        c.change(0, IN_FLIGHT).unwrap();
        assert!(c.begin_tool_plan().is_err());
        c.change(IN_FLIGHT, 1).unwrap();
        c.stop();
        assert!(c.begin_tool_plan().is_err());
        assert!(c.check().is_err());
    }
    #[test]
    fn stop_prevents_reservation() {
        let c = Cancel::default();
        let p = plan("等待 A");
        assert!(c.interrupt(&p).unwrap().is_some());
        assert!(c.change(0, IN_FLIGHT).is_err());
        assert!(c.interrupt(&p).is_err());
    }

    #[test]
    fn verified_result_survives_finish_but_not_stop_or_correction() {
        let task = Cancel::default();
        let old = task.scoped();
        assert!(task.revise());
        assert!(!old.accepts_verified_result());

        let current = task.scoped();
        assert!(current.accepts_verified_result());
        assert!(current.try_finish());
        assert!(current.check().is_err());
        assert!(current.accepts_verified_result());

        task.stop();
        assert!(!current.accepts_verified_result());
    }

    #[test]
    fn dispatch_report_is_sticky_and_scoped_to_the_same_operation() {
        let root = Cancel::default();
        let scope = root.scoped();
        assert!(!root.was_dispatched());
        assert!(!scope.was_dispatched());

        let lease = scope.begin_action().unwrap();
        scope.mark_dispatched(lease).unwrap();
        assert!(scope.was_dispatched());
        assert!(root.was_dispatched());

        // State transitions do not erase the fact that native dispatch crossed
        // its mutation boundary.
        scope.change(0, IN_FLIGHT).unwrap();
        scope
            .finish_action(lease, ActionOutcome::Succeeded)
            .unwrap();
        scope.change(IN_FLIGHT, 1).unwrap();
        assert!(scope.was_dispatched());
        assert!(root.was_dispatched());

        scope.begin_tool_plan().unwrap();
        assert!(!scope.was_dispatched());
        assert!(!root.was_dispatched());

        let lease = root.begin_action().unwrap();
        root.mark_dispatched(lease).unwrap();
        root.finish_action(lease, ActionOutcome::Succeeded).unwrap();
        assert!(scope.was_dispatched());
        scope.begin_tool_plan().unwrap();
        assert!(!root.was_dispatched());

        // A failed new-plan reservation preserves the prior uncertain action
        // and does not clear the dispatch report.
        let lease = scope.begin_action().unwrap();
        scope.mark_dispatched(lease).unwrap();
        scope.change(0, IN_FLIGHT).unwrap();
        assert!(scope.begin_tool_plan().is_err());
        assert!(scope.was_dispatched());
        assert!(root.was_dispatched());
    }

    #[test]
    fn across_apps() {
        let mut d = Fake::default();
        run(
            &mut d,
            plan("请切换到 A，然后圈出 订单乙右侧的查看，切换到 B，点击 完成"),
            &Cancel::default(),
            approve,
        )
        .unwrap();
        assert_eq!(d.trace, ["A", "订单乙右侧的查看", "B"]);
        assert_eq!(d.presses, 1);
    }
    #[test]
    fn failed_switch_aborts() {
        let mut d = Fake::default();
        assert!(
            run(
                &mut d,
                plan("切换到 不存在，然后点击 完成"),
                &Cancel::default(),
                approve
            )
            .is_err()
        );
        assert_eq!((d.calls, d.presses), (0, 0));
    }
    #[test]
    fn resume_after_switch() {
        let mut d = Fake::default();
        let c = Cancel::default();
        let p = plan("切换到 A，点击 保存，切换到 B");
        let mut rest = None;
        assert!(
            run(&mut d, p.clone(), &c, |n| {
                if matches!(n, Notice::Progress(text) if text.contains("已切换前台应用")) {
                    rest = c.interrupt(&p).unwrap()
                }
            })
            .is_err()
        );
        run(&mut d, rest.unwrap(), &Cancel::default(), approve).unwrap();
        assert_eq!(d.trace, ["A", "B"]);
        assert_eq!(d.presses, 1);
    }
    #[test]
    fn remote_plan_without_grounded_application_stays_in_window() {
        for op in ["switch", "mark", "type", "baidu"] {
            assert!(
                Plan::parse_for(
                    &format!(r#"[{{"op":"{op}","label":"Safari"}}]"#),
                    "查看下载"
                )
                .is_err()
            )
        }
    }

    #[test]
    fn spoken_chrome_and_baidu_dispatch_as_one_browser_request() {
        for (command, browser, query) in [
            ("打开谷歌浏览器使用百度搜索", "Google Chrome", ""),
            (
                "请打开 Chrome，然后用百度搜索 Rust & 操作电脑",
                "Google Chrome",
                "Rust & 操作电脑",
            ),
            ("打开Safari并在百度搜索猫", "Safari", "猫"),
            ("百度搜索 雨天", "浏览器", "雨天"),
        ] {
            assert_eq!(
                crate::navigation::route(command),
                crate::navigation::Route::Sequence
            );
            let plan = plan(command);
            assert!(plan.starts_with_switch() && plan.requires_desktop());
            let mut desktop = Fake::default();
            run(&mut desktop, plan, &Cancel::default(), |_| {}).unwrap();
            assert_eq!(desktop.trace, [browser, query]);
            assert_eq!(desktop.calls, 0);
        }
        let chrome = plan("打开谷歌浏览器");
        assert_eq!(chrome.last().op, Op::Open);
        assert_eq!(
            crate::navigation::app_query(&chrome.last().label).as_deref(),
            Some("com.google.chrome")
        );
    }

    #[test]
    fn local_fill_keeps_text_literal() {
        for input in [
            "在 搜索框 输入 你好，然后打开访达；继续？",
            "打开 访达，然后定位 搜索框，然后输入 你好，然后打开访达；继续？",
        ] {
            assert_eq!(
                crate::navigation::route(input),
                crate::navigation::Route::Sequence
            );
            let plan = plan(input);
            assert_eq!(plan.last().op, Op::Type);
            assert_eq!(plan.last().label, "搜索框");
            assert_eq!(
                plan.last().text.as_deref(),
                Some("你好，然后打开访达；继续？")
            );
            assert!(plan.requires_desktop());
            assert!(plan.guide_label().is_none());
        }
        assert!(Plan::local("输入 你好").is_err());
        assert!(Plan::local("定位 搜索框，然后输入").is_err());
        assert!(Plan::local("在 搜索框 输入 第一行\n第二行").is_err());
        assert!(Plan::local("定位 搜索框，切换到 访达，输入 你好").is_err());
    }

    #[test]
    fn agent_edit_area_allows_multiline_while_strict_plans_remain_single_line() {
        let multiline = "第一行\n第二行\t列";
        let step = |text: String| {
            vec![Step {
                op: Op::Type,
                label: "和 Codex 一起工作".into(),
                text: Some(text),
            }]
        };
        let plan = Plan::from_agent_steps(step(multiline.into())).unwrap();
        assert_eq!(plan.last().text.as_deref(), Some(multiline));
        Plan::from_agent_steps(step("字".repeat(AGENT_EDIT_TEXT_MAX))).unwrap();
        assert!(Plan::from_agent_steps(step(String::new())).is_err());
        assert!(Plan::from_agent_steps(step("字".repeat(AGENT_EDIT_TEXT_MAX + 1))).is_err());
        for bad in ["bad\u{0007}text", "a\u{202e}b", "a\u{2028}b", "a\u{2029}b"] {
            assert!(Plan::from_agent_steps(step(bad.into())).is_err());
        }
        assert!(Plan::from_steps(step(multiline.into())).is_err());
        assert!(Plan::from_steps(step("字".repeat(161))).is_err());
        let guarded = Plan::guarded_steps(serde_json::json!([
            {"op":"type","label":"搜索框","text":"第一行\n第二行"},
            {"op":"wait","label":"结果"}
        ]));
        assert!(guarded.is_err());
        assert!(Plan::local("在 搜索框 输入 第一行\n第二行").is_err());
    }

    #[test]
    fn fill_requires_confirmation_and_a_verified_result() {
        let fill = plan("定位 搜索框，然后输入 中文，测试");
        let mut desktop = Fake::default();
        assert!(run(&mut desktop, fill.clone(), &Cancel::default(), |_| {}).is_err());
        assert!(desktop.fills.is_empty());
        let mut verified = false;
        let receipt = run(
            &mut desktop,
            fill.clone(),
            &Cancel::default(),
            |notice| match notice {
                Notice::Confirm(_, preview, tx, _) => {
                    assert!(preview.contains("中文，测试"));
                    tx.send(()).unwrap();
                }
                Notice::Verified(_) => verified = true,
                _ => {}
            },
        )
        .unwrap();
        assert!(verified);
        assert!(
            receipt.contains("精确读回") && receipt.contains("无需再次 ui_inspect 或 screen_read")
        );
        let cancel = Cancel::default();
        desktop.fill_unverified = true;
        assert_eq!(
            run(&mut desktop, fill.clone(), &cancel, approve).unwrap_err(),
            "读回失败"
        );
        assert_eq!(desktop.fills, ["中文，测试", "中文，测试"]);
        assert_eq!(desktop.presses, 0);
        assert!(cancel.interrupt(&fill).is_err());
    }

    #[test]
    fn pronoun_stays_in_current_app() {
        let p = plan("切换到 A，定位 订单乙右侧的查看，然后点击它");
        assert_eq!(p.last().label, "订单乙右侧的查看");
        assert!(Plan::local("定位 预览，切换到 B，点击它").is_err());
        assert!(Plan::local("圈出 预览，点击它").is_err());
    }

    #[test]
    fn referenced_label_never_becomes_commands() {
        let name = "保存，然后切换到 Safari";
        let p = Plan::literal(Op::Press, name.into()).unwrap();
        assert!(!p.requires_desktop());
        assert_eq!(p.last().label, name);
        assert!(p.guide_label().is_none());
    }
}
