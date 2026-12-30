// [INPUT]: 实时转写和写入提议。
// [OUTPUT]: 限制未定稿语音的操作并记录等待。
// [POS]: 由 realtime/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Realtime live-session seam: preparation while the user is still speaking,
// explicit-intent gating for writes, and wait-origin tracking for media,
// model and action phases. Pure logic; the native realtime check supplies the
// real microphone, TTS audio, gateway link and disk writes.

use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitKind {
    Media,
    Model,
    Action,
}

impl WaitKind {
    pub fn label(self) -> &'static str {
        match self {
            WaitKind::Media => "媒体",
            WaitKind::Model => "模型",
            WaitKind::Action => "动作",
        }
    }
}

/// One observed wait: when it began waiting, and when the awaited thing
/// actually started/arrived. All offsets are milliseconds from the session
/// base instant so evidence is deterministic and readable in logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitSpan {
    pub kind: WaitKind,
    pub label: String,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
}

/// Records where each class of wait starts. Media wait: from opening the
/// microphone/stream until the first usable chunk leaves it. Model wait:
/// from sending a request/utterance until the first model fragment arrives.
/// Action wait: from committing a desktop action until its verified result.
pub struct Waits {
    base: Instant,
    spans: Vec<WaitSpan>,
}

impl Waits {
    pub fn new(base: Instant) -> Self {
        Self {
            base,
            spans: Vec::new(),
        }
    }
    fn offset_ms(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.base).as_millis() as u64
    }
    pub fn begin(&mut self, kind: WaitKind, label: &str, now: Instant) -> usize {
        self.spans.push(WaitSpan {
            kind,
            label: label.to_owned(),
            start_ms: self.offset_ms(now),
            end_ms: None,
        });
        self.spans.len() - 1
    }
    pub fn end(&mut self, id: usize, now: Instant) {
        let offset = self.offset_ms(now);
        if let Some(span) = self.spans.get_mut(id)
            && span.end_ms.is_none()
        {
            span.end_ms = Some(offset);
        }
    }
    pub fn spans(&self) -> &[WaitSpan] {
        &self.spans
    }
    /// Human-readable wait origins, one line per recorded wait.
    pub fn report(&self) -> Vec<String> {
        self.spans
            .iter()
            .map(|span| match span.end_ms {
                Some(end) => format!(
                    "等待起点: {}「{}」 起点 {}ms → 结束 {}ms（等待 {}ms）",
                    span.kind.label(),
                    span.label,
                    span.start_ms,
                    end,
                    end.saturating_sub(span.start_ms)
                ),
                None => format!(
                    "等待起点: {}「{}」 起点 {}ms（等待中）",
                    span.kind.label(),
                    span.label,
                    span.start_ms
                ),
            })
            .collect()
    }
}

/// A proposed desktop action. Read-only proposals may prepare material as
/// soon as the user starts describing the task; write proposals need an
/// explicitly committed utterance that asks for a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteProposal {
    pub tool: String,
    pub summary: String,
    pub write: bool,
}

impl WriteProposal {
    pub fn write(tool: &str, summary: &str) -> Self {
        Self {
            tool: tool.to_owned(),
            summary: summary.to_owned(),
            write: true,
        }
    }
    pub fn read(tool: &str, summary: &str) -> Self {
        Self {
            tool: tool.to_owned(),
            summary: summary.to_owned(),
            write: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Allowed now; read-only or preparation only.
    Prepare(String),
    /// Refused with a stable reason code and message.
    Refuse(String),
    /// Write allowed: committed intent explicitly asked for it.
    Execute(String),
}

/// Write verbs that authorize a write only when they are not negated.
const WRITE_VERBS: &[&str] = &[
    "保存",
    "写入",
    "写进",
    "新建",
    "创建",
    "生成",
    "制作",
    "做一份",
    "做个",
    "编辑",
    "修改",
    "美化",
    "整理成",
    "整理到",
    "导出",
    "另存",
    "删除",
    "发送",
    "发布",
    "替换",
    "转成",
    "转换成",
];

const GUIDANCE_WORDS: &[&str] = &[
    "告诉我",
    "指给我看",
    "指给我",
    "圈出",
    "定位",
    "在哪",
    "哪里",
    "哪儿",
    "为什么",
    "是什么",
    "帮我看看",
    "给我看",
];

/// Material nouns that let preparation begin while the sentence is still
/// being spoken (partial recognition).
const MATERIAL_NOUNS: &[&str] = &[
    "报表",
    "表格",
    "文档",
    "文件",
    "资料",
    "网页",
    "清单",
    "图片",
    "数据",
    "工作表",
];

/// Return an explicit, non-negated write verb in `text`, if any.
pub fn explicit_write_intent(text: &str) -> Option<&'static str> {
    let chars: Vec<char> = text.chars().collect();
    for verb in WRITE_VERBS {
        let verb_chars: Vec<char> = verb.chars().collect();
        if chars.len() < verb_chars.len() {
            continue;
        }
        for start in 0..=chars.len() - verb_chars.len() {
            if chars[start..start + verb_chars.len()] != verb_chars[..] {
                continue;
            }
            let before: String = chars[start.saturating_sub(3)..start].iter().collect();
            let negated = ["别", "不要", "不用", "勿", "不需要", "只看", "只告诉", "只要看"]
                .iter()
                .any(|marker| before.contains(marker));
            if !negated {
                return Some(verb);
            }
        }
    }
    None
}

pub fn guidance_only(text: &str) -> bool {
    explicit_write_intent(text).is_none() && GUIDANCE_WORDS.iter().any(|word| text.contains(word))
}

/// A partial utterance may start read-only preparation for the material it
/// mentions, but never commits anything.
fn prepare_label(partial: &str) -> Option<String> {
    if partial.chars().count() < 4 {
        return None;
    }
    let lower = partial.to_ascii_lowercase();
    if lower.contains("表格") || partial.contains("报表") || lower.contains("excel") {
        return Some("读取最近表格的结构与行列信息".into());
    }
    if partial.contains("文档") || partial.contains("文件") {
        return Some("读取最近文档的元信息".into());
    }
    if partial.contains("网页") || partial.contains("资料") {
        return Some("预取相关网页正文".into());
    }
    if partial.contains("图片") || partial.contains("屏幕") {
        return Some("读取当前画面信息".into());
    }
    if partial.contains("数据") || partial.contains("清单") {
        return Some("读取相关数据清单".into());
    }
    None
}

pub struct LiveSession {
    partial: String,
    committed: Option<String>,
    prepared: Vec<String>,
    refused: Vec<String>,
    executed: Vec<String>,
    waits: Waits,
}

impl LiveSession {
    pub fn new(base: Instant) -> Self {
        Self {
            partial: String::new(),
            committed: None,
            prepared: Vec::new(),
            refused: Vec::new(),
            executed: Vec::new(),
            waits: Waits::new(base),
        }
    }

    /// Recognition preview while the user is still speaking. Read-only
    /// preparation is queued once per material kind; nothing is written.
    pub fn partial(&mut self, text: &str, _now: Instant) -> Option<String> {
        self.partial = text.to_owned();
        let label = prepare_label(text)?;
        if self.prepared.contains(&label) {
            return None;
        }
        self.prepared.push(label.clone());
        Some(label)
    }

    /// The committed utterance. Returns its explicit write verb, if any.
    pub fn commit(&mut self, text: &str, _now: Instant) -> Option<&'static str> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        self.partial.clear();
        self.committed = Some(text.to_owned());
        explicit_write_intent(text)
    }

    pub fn partial_text(&self) -> &str {
        &self.partial
    }

    pub fn committed(&self) -> Option<&str> {
        self.committed.as_deref()
    }

    /// Gate a proposed action. Read-only work runs immediately. A write
    /// needs a committed utterance whose explicit write intent matches the
    /// proposal; guidance-only or negated requests never write.
    pub fn propose(&mut self, proposal: &WriteProposal, _now: Instant) -> Decision {
        if !proposal.write {
            let label = format!("准备[{}] {}", proposal.tool, proposal.summary);
            if !self.prepared.contains(&label) {
                self.prepared.push(label.clone());
            }
            return Decision::Prepare(label);
        }
        let Some(text) = self.committed.clone() else {
            let reason = format!(
                "[NEEDS_EXPLICIT_INTENT] 说话尚未结束（当前片段「{}」）：只准备资料，写入「{}」（{}）未提交",
                self.partial, proposal.summary, proposal.tool
            );
            self.refused.push(proposal.tool.clone());
            return Decision::Refuse(reason);
        };
        match explicit_write_intent(&text) {
            Some(verb) => {
                self.executed.push(proposal.tool.clone());
                Decision::Execute(format!(
                    "已提交[{}] {}（意图动词「{verb}」，依据已确认话语「{text}」）",
                    proposal.tool, proposal.summary
                ))
            }
            None => {
                let reason = if guidance_only(&text) {
                    format!(
                        "[NO_WRITE_INTENT] 仅请求指引（「{text}」）：不产生写入或点击，拒绝「{}」",
                        proposal.tool
                    )
                } else {
                    format!(
                        "[NO_WRITE_INTENT] 已确认话语「{text}」没有明确写入意图，拒绝「{}」",
                        proposal.tool
                    )
                };
                self.refused.push(proposal.tool.clone());
                Decision::Refuse(reason)
            }
        }
    }

    pub fn prepared(&self) -> &[String] {
        &self.prepared
    }

    pub fn refused(&self) -> &[String] {
        &self.refused
    }

    pub fn executed(&self) -> &[String] {
        &self.executed
    }

    pub fn waits(&self) -> &Waits {
        &self.waits
    }

    pub fn waits_mut(&mut self) -> &mut Waits {
        &mut self.waits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn session() -> (LiveSession, Instant) {
        let base = Instant::now();
        (LiveSession::new(base), base)
    }

    #[test]
    fn partial_prepares_material_but_never_writes() {
        let (mut live, base) = session();
        let now = base + Duration::from_millis(120);
        let prepared = live.partial("帮我整理一下那份报表", now);
        assert_eq!(prepared.as_deref(), Some("读取最近表格的结构与行列信息"));
        // Repeating the same preview does not queue duplicate work.
        assert!(live.partial("帮我整理一下那份报表里", now).is_none());
        let write = WriteProposal::write("create_excel_table", "写入整理表.xlsx");
        let decision = live.propose(&write, now);
        assert!(matches!(decision, Decision::Refuse(reason) if reason.contains("[NEEDS_EXPLICIT_INTENT]")));
        assert!(live.executed().is_empty());
        assert_eq!(live.refused(), &["create_excel_table".to_string()]);
    }

    #[test]
    fn committed_write_intent_allows_execution() {
        let (mut live, base) = session();
        assert!(live.partial("把桌面那份报表", base).is_some());
        let verb = live.commit("把桌面那份报表整理成 Excel 保存到桌面", base);
        assert_eq!(verb, Some("保存"));
        let decision = live.propose(&WriteProposal::write("create_excel_table", "保存 整理表.xlsx"), base);
        assert!(matches!(decision, Decision::Execute(msg) if msg.contains("已提交") && msg.contains("保存")));
        assert_eq!(live.executed(), &["create_excel_table".to_string()]);
    }

    #[test]
    fn guidance_only_and_negated_requests_never_write() {
        let (mut live, base) = session();
        live.commit("告诉我预览按钮在哪里", base);
        let decision = live.propose(&WriteProposal::write("ui_click", "点击预览"), base);
        assert!(
            matches!(decision, Decision::Refuse(reason) if reason.contains("[NO_WRITE_INTENT]") && reason.contains("指引"))
        );
        live.commit("先别保存，只告诉我文件在哪", base);
        assert_eq!(explicit_write_intent("先别保存，只告诉我文件在哪"), None);
        let decision = live.propose(&WriteProposal::write("write_desktop_file", "写入 a.txt"), base);
        assert!(matches!(decision, Decision::Refuse(_)));
        assert!(live.executed().is_empty());
    }

    #[test]
    fn read_only_preparation_is_allowed_even_before_commit() {
        let (mut live, base) = session();
        live.partial("帮我看看桌面上的报表", base);
        let decision = live.propose(&WriteProposal::read("read_ledger", "读取最近产物"), base);
        assert!(matches!(decision, Decision::Prepare(label) if label.starts_with("准备[read_ledger]")));
        assert!(live.refused().is_empty());
    }

    #[test]
    fn wait_origins_record_start_and_duration() {
        let base = Instant::now();
        let mut waits = Waits::new(base);
        let media = waits.begin(WaitKind::Media, "开麦到首块音频", base + Duration::from_millis(5));
        waits.end(media, base + Duration::from_millis(35));
        let model = waits.begin(WaitKind::Model, "发出文本到首个回复", base + Duration::from_millis(40));
        waits.end(model, base + Duration::from_millis(210));
        let action = waits.begin(WaitKind::Action, "写入提交到读回", base + Duration::from_millis(220));
        let lines = waits.report();
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0].contains("媒体「开麦到首块音频」 起点 5ms → 结束 35ms（等待 30ms）"),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("模型「发出文本到首个回复」 起点 40ms → 结束 210ms（等待 170ms）"),
            "{lines:?}"
        );
        assert!(
            lines[2].contains("动作「写入提交到读回」 起点 220ms（等待中）"),
            "{lines:?}"
        );
        waits.end(action, base + Duration::from_millis(300));
        assert!(waits.report()[2].contains("等待 80ms"));
    }
}
