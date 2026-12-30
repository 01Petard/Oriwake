// [INPUT]: 用户步骤和模型参数。
// [OUTPUT]: 校验计划并识别无需模型的单步启动。
// [POS]: 由 task/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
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
                return format!("{} · {}", self.label, self.text.as_deref().unwrap_or_default());
            }
            Op::Document => {
                let has_ext = self
                    .label
                    .to_ascii_lowercase()
                    .rsplit('.')
                    .next()
                    .is_some_and(|e| crate::documents::document::TEXT_EXTS.contains(&e));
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
pub struct Plan(pub(super) Vec<Step>);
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
                || s.chars()
                    .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'「'|'」'))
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
                    nonempty && text.chars().count() <= if edit_area { AGENT_EDIT_TEXT_MAX } else { 160 } && !forbidden
                });
                if !valid {
                    return Err(if edit_area {
                        format!("请输入 1 至 {AGENT_EDIT_TEXT_MAX} 个字符的编辑区文本（允许换行和制表符）")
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
        let key = crate::desktop::navigation::app_key(label);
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
        use crate::desktop::navigation::{DEFAULT_BROWSER, app_key, app_label, app_query};
        let steps: Vec<Step> = serde_json::from_str(raw).map_err(|_| "无法识别操作计划，没有执行任何动作")?;
        if steps.is_empty() {
            return Err("请说明要操作的应用或控件，例如「打开我的浏览器」".into());
        }
        let mut plan = Self::validate(steps)?;
        if plan.0.len() > 6 {
            return Err("模型计划不能超过六步".into());
        }
        let request = app_key(goal);
        let last = plan.0.len() - 1;
        let baidu_query = plan.0.iter().find(|s| s.op == Op::Baidu).and_then(|s| s.text.clone());
        let ops: Vec<Op> = plan.0.iter().map(|s| s.op).collect();
        for (i, step) in plan.0.iter_mut().enumerate() {
            match step.op {
                Op::Open | Op::Switch if i == 0 => {
                    let label = app_label(&step.label);
                    let grounded = if label == DEFAULT_BROWSER {
                        (goal.contains("浏览器") || goal.contains("上网"))
                            && !["chrome", "谷歌", "safari", "火狐", "edge", "firefox", "苹果浏览器"]
                                .iter()
                                .any(|n| request.contains(n))
                    } else {
                        app_query(label).is_some()
                            && (request.contains(&app_key(label))
                                || Self::vendor_stripped(label).is_some_and(|short| request.contains(&short)))
                    };
                    if !grounded {
                        return Err("请明确要打开的应用，未执行模型猜测的目标".into());
                    }
                    step.label = label.to_owned();
                }
                Op::Baidu if i > 0 && (i == last || ops.get(i + 1) == Some(&Op::Digest)) => {
                    let browser = match app_query(app_label(&step.label)).as_deref() {
                        Some(DEFAULT_BROWSER) => DEFAULT_BROWSER,
                        Some("com.microsoft.edgemac") => "Microsoft Edge",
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
                Op::Find | Op::Wait | Op::Press | Op::Enable | Op::Disable | Op::Type | Op::Scroll => {}
                _ => return Err("仅允许首步切换应用，随后操作窗口控件或搜索".into()),
            }
        }
        Ok(plan)
    }
    pub fn literal(op: Op, label: String) -> Result<Self, String> {
        Self::validate(vec![Step { op, label, text: None }])
    }
    pub fn guide_label(&self) -> Option<String> {
        match self.0.as_slice() {
            [
                Step {
                    op: Op::Find, label, ..
                },
            ] => Some(label.clone()),
            _ => None,
        }
    }
    pub fn opening(&self) -> Option<&str> {
        let first = self.0.first()?;
        (first.op == Op::Open).then_some(first.label.as_str())
    }
    pub(crate) fn direct_launch(raw: &str) -> Option<Self> {
        let mut plan = Self::local(raw).ok()?;
        let [step] = plan.0.as_mut_slice() else { return None };
        match step.op {
            Op::Open => Some(plan),
            Op::Baidu if step.text.as_deref() == Some("") => {
                if step.label == "浏览器" {
                    step.label = crate::desktop::navigation::DEFAULT_BROWSER.into();
                }
                Some(plan)
            }
            Op::Web
                if !raw.trim_end_matches('。').contains(['，', '、', '。', '；', ',', ';'])
                    && !raw.contains("然后") =>
            {
                Some(plan)
            }
            _ => None,
        }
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
            label: if image { "看图操作" } else { "看屏操作" }.into(),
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
        (self.last().op == Op::Digest && self.0.len() > 1).then(|| Plan(self.0[..self.0.len() - 1].to_vec()))
    }
    pub fn digest_query(&self) -> Option<String> {
        (self.last().op == Op::Digest)
            .then(|| {
                self.last().text.clone().filter(|t| !t.trim().is_empty()).or_else(|| {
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
    pub fn document(draft: crate::documents::document::Draft) -> Result<Self, String> {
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
                    Op::Press | Op::Find | Op::Type | Op::Wait | Op::Enable | Op::Disable | Op::Scroll
                )
            })
    }
    pub fn local(raw: &str) -> Result<Self, String> {
        let mut remainder = crate::desktop::navigation::command_body(raw);
        if let Some(intent) = crate::services::research::digest_intent(remainder)
            && intent.query.is_some()
        {
            return crate::services::research::plan_for(&intent);
        }
        if let Some((browser, query)) = crate::desktop::navigation::baidu_request(remainder) {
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
            if let Some((label, text)) = crate::desktop::navigation::named_input(remainder) {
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
            let (piece, next) = crate::desktop::navigation::next_clause(remainder);
            remainder = next.trim_start();
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            let (verb, label, mut op) = if let Some(name) = crate::desktop::navigation::object_first_open(piece) {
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
                let app = crate::desktop::navigation::app_label(name);
                if op == Op::Open && crate::desktop::navigation::folder(app).is_some() {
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
            steps.push(Step { op, label, text: None });
        }
        Self::validate(steps)
    }
    pub fn summary(&self) -> String {
        self.0.iter().map(Step::describe).collect::<Vec<_>>().join(" → ")
    }
}
