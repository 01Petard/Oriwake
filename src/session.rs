use std::collections::VecDeque;
#[derive(Default)]
pub struct Session {
    pub revision: u64,
    pub busy: bool,
    history: VecDeque<(String, String)>,
    pending: String,
}
impl Session {
    pub fn begin(&mut self, text: String) -> (u64, Vec<(String, String)>) {
        self.interrupt();
        self.pending = text;
        self.busy = true;
        (self.revision, self.history.iter().cloned().collect())
    }
    pub fn interrupt(&mut self) {
        self.revision += 1;
        self.pending.clear();
        self.busy = false;
    }
    pub fn finish(&mut self, id: u64, answer: &str) -> bool {
        if !self.busy || id != self.revision {
            return false;
        }
        self.busy = false;
        self.history
            .push_back((std::mem::take(&mut self.pending), answer.into()));
        while self.history.len() > 20 {
            self.history.pop_front();
        }
        true
    }
    pub fn reset(&mut self) {
        self.interrupt();
        self.history.clear();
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
        let (a, _) = s.begin("旧".into());
        let (b, _) = s.begin("新".into());
        assert!(!s.finish(a, "旧回复"));
        assert!(s.finish(b, "好"));
        assert!(!s.finish(b, "重复"));
        assert_eq!(s.begin("继续".into()).1, vec![("新".into(), "好".into())]);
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
