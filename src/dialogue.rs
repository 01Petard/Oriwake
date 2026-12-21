// Keep speech segmentation independent of AppKit and provider-specific token boundaries.
use std::collections::VecDeque;
#[derive(Default)]
pub struct Playback {
    pending: String,
    queue: VecDeque<String>,
    recent: String,
}
impl Playback {
    pub fn feed(&mut self, text: &str, done: bool) {
        for c in text.chars() {
            self.pending.push(c);
            if matches!(c, '。' | '？' | '！' | '\n' | '!' | '?' | '；')
                || self.pending.chars().count() >= 100
            {
                self.flush()
            }
        }
        if done {
            self.flush()
        }
    }
    fn flush(&mut self) {
        let s = std::mem::take(&mut self.pending);
        let t = s.trim().trim_matches(['#', '*', '`', ' ']);
        if !t.is_empty() && self.queue.len() < 64 {
            self.queue.push_back(t.to_owned())
        }
    }
    pub fn next(&mut self) -> Option<String> {
        let part = self.queue.pop_front()?;
        self.recent.push_str(&normalize(&part));
        if let Some((i, _)) = self.recent.char_indices().rev().nth(280) {
            self.recent.drain(..i);
        }
        Some(part)
    }
    pub fn echo(&self, spoken: &str) -> bool {
        let input = normalize(spoken);
        !self.recent.is_empty()
            && !input.is_empty()
            && self.recent.contains(&input)
            && !matches!(
                crate::intent::classify(spoken),
                crate::intent::Act::Stop | crate::intent::Act::Pause
            )
            && !crate::attention::silence(spoken)
            && crate::attention::invocation(spoken).is_none()
    }
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty() || !self.queue.is_empty()
    }
}
fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streams_before_final() {
        let mut p = Playback::default();
        p.feed("第一", false);
        assert!(p.next().is_none());
        p.feed("句。第二", false);
        assert_eq!(p.next().as_deref(), Some("第一句。"));
        p.feed("句", true);
        assert_eq!(p.next().as_deref(), Some("第二句"));
        assert!(p.next().is_none());
    }
    #[test]
    fn echo_or_correction() {
        let mut p = Playback::default();
        p.feed("打开 WaLi。暂停", true);
        p.next();
        p.next();
        assert!(p.echo("打开wali"));
        assert!(!p.echo("暂停"));
        assert!(!p.echo("改成另一个"));
    }
    #[test]
    fn no_stale_playback() {
        let mut p = Playback::default();
        p.feed("旧。余下", true);
        p.next();
        assert!(p.echo("旧"));
        p = Playback::default();
        assert!(p.next().is_none());
        assert!(!p.echo("旧"));
    }
}
