use crate::coordinator::{IntentId, SessionId};
use std::collections::VecDeque;

pub struct Session {
    session_id: SessionId,
    intent_id: IntentId,
    pub revision: u64,
    pub busy: bool,
    history: VecDeque<(String, String)>,
    search: Option<(String, crate::research::SearchMaterial)>,
    pending: String,
    // Corrections and unfinished items survive history trimming so long
    // conversations keep what the user changed and what is still open.
    notes: VecDeque<String>,
    // Follow-ups waiting for their turn, in arrival order.
    queue: VecDeque<(String, String)>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            session_id: SessionId::next(),
            intent_id: IntentId::next(),
            revision: 0,
            busy: false,
            history: VecDeque::new(),
            search: None,
            pending: String::new(),
            notes: VecDeque::new(),
            queue: VecDeque::new(),
        }
    }
}

impl Session {
    pub fn with_session_id(session_id: SessionId) -> Self {
        Self {
            session_id,
            ..Self::default()
        }
    }
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }
    pub fn intent_id(&self) -> IntentId {
        self.intent_id
    }
    pub fn checkpoint(&self) -> String {
        serde_json::to_string(&(&self.history, &self.notes)).unwrap_or_default()
    }
    pub fn restore_checkpoint(&mut self, raw: &str) {
        self.reset();
        if let Ok((history, notes)) = serde_json::from_str(raw) {
            self.history = history;
            self.notes = notes;
        }
    }
    pub fn begin(&mut self, text: String) -> (u64, Vec<(String, String)>) {
        self.interrupt();
        self.pending = text;
        self.busy = true;
        (self.revision, self.history.iter().cloned().collect())
    }
    pub fn interrupt(&mut self) {
        self.revision += 1;
        self.intent_id = IntentId::next();
        self.pending.clear();
        self.busy = false;
    }
    pub fn finish(&mut self, id: u64, answer: &str) -> bool {
        if !self.busy || id != self.revision {
            return false;
        }
        self.busy = false;
        let request = std::mem::take(&mut self.pending);
        self.push_history(request, answer.into());
        true
    }
    fn push_history(&mut self, request: String, answer: String) {
        if answer.contains("未完成") || answer.contains("已中断") || answer.contains("没有执行")
        {
            self.pin(format!("未完成：{request}"));
        } else {
            let open = format!("未完成：{request}");
            if let Some(i) = self.notes.iter().position(|n| *n == open) {
                self.notes.remove(i);
            }
        }
        if self.search.as_ref().is_some_and(|(goal,_)| goal == &request) || crate::navigation::baidu_request(crate::navigation::command_body(&request)).is_some() {
            self.search = None;
        }
        self.history.push_back((request, answer));
        while self.history.len() > 20 {
            self.history.pop_front();
        }
    }
    fn pin(&mut self, note: String) {
        if note.trim().is_empty() || self.notes.contains(&note) {
            return;
        }
        self.notes.push_back(note);
        while self.notes.len() > 8 {
            self.notes.pop_front();
        }
    }
    // Record a completed desktop task so later turns can refer back to it.
    pub fn remember(&mut self, request: &str, outcome: &str) {
        self.push_history(request.into(), outcome.into());
    }
    pub fn remember_search(&mut self, material: crate::research::SearchMaterial) {
        self.search = self.history.back().map(|(goal,_)| (goal.clone(),material));
    }

    pub fn search_source(&self) -> Option<crate::research::SearchMaterial> {
        use crate::research::SearchMaterial;
        for (goal, answer) in self.history.iter().rev().take(6) {
            if let Some((request, source)) = &self.search
                && request == goal && answer.starts_with(crate::outcome::TaskOutcome::Completed.record_prefix())
            {
                return Some(source.clone());
            }
            if let Some((_, query)) = crate::navigation::baidu_request(crate::navigation::command_body(goal)) {
                if query.is_empty() { return None; }
                if let Some(body) = answer.strip_prefix(crate::outcome::TaskOutcome::Completed.record_prefix()) {
                    if !body.starts_with("已向浏览器提交") && !body.starts_with("已打开百度搜索")
                        && !body.starts_with("浏览器已打开") && body.trim().chars().count() >= 20 {
                        return Some(SearchMaterial { query: query.into(), body: body.into() });
                    }
                }
                // Older versions opened the browser without reading. Only
                // allow a fresh, query-matched page read in this case.
                return answer.contains("已向浏览器提交百度搜索").then(|| SearchMaterial {
                    query: query.into(), body: String::new()
                });
            }
            if crate::research::conversion_tool(goal).is_none()
                && !["没有具体要求", "你决定", "好看就行", "按默认", "你看着办"]
                    .iter().any(|v| goal.contains(v)) { break; }
        }
        None
    }

    // A correction replaces the running goal; keep it in the conversation
    // context even after the old turns fall out of the window.
    pub fn note_correction(&mut self, old: &str, utterance: &str) {
        let old = old.trim();
        if !old.is_empty() {
            self.pin(format!("用户改口：原目标「{old}」；用户说「{utterance}」"));
        }
    }
    pub fn enqueue(&mut self, shown: String, text: String) {
        if self.queue.len() < 16 {
            self.queue.push_back((shown, text));
        }
    }
    pub fn next_queued(&mut self) -> Option<(String, String)> {
        self.queue.pop_front()
    }
    pub fn queued(&self) -> usize {
        self.queue.len()
    }
    pub fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }
    pub fn clear_queue(&mut self) {
        self.queue.clear();
    }
    pub fn recent(&self, count: usize) -> String {
        let skip = self.history.len().saturating_sub(count);
        let mut lines: Vec<String> = self
            .history
            .iter()
            .skip(skip)
            .map(|(q, a)| format!("用户：{q}\n结果：{a}"))
            .collect();
        if !self.notes.is_empty() {
            lines.insert(
                0,
                format!(
                    "重要记录（近期改口与未决事项，优先遵守）：{}",
                    self.notes.iter().cloned().collect::<Vec<_>>().join("；")
                ),
            );
        }
        lines.join("\n")
    }
    // Ordinary completed user/assistant turns are sent as real chat messages.
    // Durable corrections and open items stay in recent_notes() instead.
    pub fn recent_turns(&self, count: usize) -> Vec<(String, String)> {
        let skip = self.history.len().saturating_sub(count);
        self.history.iter().skip(skip).cloned().collect()
    }
    pub fn recent_notes(&self) -> String {
        if self.notes.is_empty() {
            String::new()
        } else {
            format!(
                "重要记录（近期改口与未决事项，优先遵守）：{}",
                self.notes.iter().cloned().collect::<Vec<_>>().join("；")
            )
        }
    }
    pub fn reset(&mut self) {
        self.interrupt();
        self.history.clear();
        self.search = None;
        self.notes.clear();
        self.queue.clear();
    }
}
#[derive(Debug, PartialEq)]
pub enum Local<'a> {
    Stop,
    Find(&'a str),
    Press(&'a str),
    Ask,
}
pub fn classify(s: &str) -> Local<'_> {
    let s = s.trim().trim_end_matches(['。', '！']);
    if matches!(s, "停止" | "停一下" | "暂停") {
        return Local::Stop;
    }
    for (prefix, press) in [("定位", false), ("找到", false), ("点击", true)] {
        if let Some(label) = s
            .strip_prefix(prefix)
            .map(str::trim)
            .filter(|x| !x.is_empty())
        {
            return if press {
                Local::Press(label)
            } else {
                Local::Find(label)
            };
        }
    }
    Local::Ask
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revision_wins() {
        let mut s = Session::default();
        let session_id = s.session_id();
        let (a, _) = s.begin("旧".into());
        let old_intent = s.intent_id();
        let (b, _) = s.begin("新".into());
        assert_ne!(old_intent, s.intent_id());
        assert!(!s.finish(a, "旧回复"));
        assert!(s.finish(b, "好"));
        assert!(!s.finish(b, "重复"));
        assert_eq!(s.begin("继续".into()).1, vec![("新".into(), "好".into())]);
        s.reset();
        assert_eq!(s.session_id(), session_id);
    }
    #[test]
    fn explicit_session_identity_keeps_independent_revision_and_busy_state() {
        let main = Session::default();
        let shared = main.session_id();
        let mut channel = Session::with_session_id(shared);
        channel.busy = true;

        assert_eq!(main.session_id(), channel.session_id());
        assert_ne!(main.intent_id(), channel.intent_id());
        assert!(!main.busy);
        assert_eq!(main.revision, channel.revision);

        let (revision, _) = channel.begin("独立对话".into());
        assert_eq!(channel.revision, revision);
        assert!(channel.busy);
        assert!(!main.busy);
        assert_eq!(main.revision, 0);
    }
    #[test]
    fn remembers_desktop_tasks_for_later_turns() {
        let mut s = Session::default();
        let (id, _) = s.begin("你好".into()).clone();
        assert!(s.finish(id, "你好"));
        s.remember("打开浏览器搜索今天的天气", "[桌面任务] 已搜索");
        assert_eq!(s.begin("继续".into()).1.len(), 2);
        assert!(s.recent(1).contains("今天的天气"));
    }
    #[test]
    fn real_history_and_durable_notes_stay_separate() {
        let mut s = Session::default();
        s.remember("请打开网页并读取识别码", "[桌面任务] 结果：BLUE 42");
        let (id, _) = s.begin("刚才的识别码是什么？".into());
        assert!(s.finish(id, "BLUE 42"));
        s.note_correction("打开浏览器", "等等，改成打开计算器");

        assert_eq!(
            s.recent_turns(6),
            vec![
                (
                    "请打开网页并读取识别码".into(),
                    "[桌面任务] 结果：BLUE 42".into()
                ),
                ("刚才的识别码是什么？".into(), "BLUE 42".into()),
            ]
        );
        let notes = s.recent_notes();
        assert!(notes.contains("改成打开计算器"));
        assert!(!notes.contains("BLUE 42"));
    }
    #[test]
    fn queue_runs_in_order_and_clears() {
        let mut s = Session::default();
        s.enqueue("然后打开计算器".into(), "打开计算器".into());
        s.enqueue("顺便查天气".into(), "查天气".into());
        assert_eq!(s.queued(), 2);
        assert_eq!(
            s.next_queued(),
            Some(("然后打开计算器".into(), "打开计算器".into()))
        );
        assert_eq!(s.queued(), 1);
        s.clear_queue();
        assert!(!s.has_queued());
        s.enqueue("一".into(), "一".into());
        s.reset();
        assert!(!s.has_queued());
    }
    #[test]
    fn corrections_and_unfinished_survive_trimming() {
        let mut s = Session::default();
        for i in 0..24 {
            s.remember(
                &format!("任务{i}"),
                if i == 2 {
                    "[桌面任务] 未完成：找不到控件"
                } else {
                    "[桌面任务] 已完成"
                },
            );
        }
        s.note_correction("打开浏览器", "等等，改成打开计算器");
        let ctx = s.recent(3);
        assert!(ctx.contains("重要记录"), "{ctx}");
        assert!(ctx.contains("任务2"), "{ctx}");
        assert!(ctx.contains("改成打开计算器"), "{ctx}");
        // A later successful run of the same request clears its open note.
        s.remember("任务2", "[桌面任务] 已完成");
        assert!(!s.recent(20).contains("未完成：任务2"));
    }
    #[test]
    fn reset_invalidates() {
        let mut s = Session::default();
        let (a, _) = s.begin("A".into());
        s.reset();
        assert!(!s.finish(a, "B"));
        assert!(s.begin("C".into()).1.is_empty());
    }
    #[test]
    fn commands() {
        assert_eq!(classify("点击 保存。"), Local::Press("保存"));
        assert_eq!(classify("别点击 保存"), Local::Ask);
        assert_eq!(classify("定位"), Local::Ask);
    }
}
