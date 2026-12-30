// [INPUT]: 流式文本与播报记录。
// [OUTPUT]: 生成朗读分句并识别回声。
// [POS]: 由 conversation/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Keep speech segmentation independent of AppKit and provider-specific token boundaries.
use std::collections::VecDeque;
#[derive(Default)]
pub struct Playback {
    pending: String,
    queue: VecDeque<String>,
    recent: String,
    // Fenced code is display content, not spoken prose; skip it whole.
    fence: bool,
    fence_line: String,
}
// Shortest pending run that may be cut at a comma-like pause on its own.
// Shorter clauses stay attached so the synthesizer keeps a natural phrase
// instead of emitting isolated fragments.
const WEAK_FLUSH: usize = 12;
const HARD_FLUSH: usize = 80;
impl Playback {
    pub fn feed(&mut self, text: &str, done: bool) {
        for c in text.chars() {
            if self.fence {
                if c == '\n' {
                    let marker = self.fence_line.trim_start();
                    if marker.starts_with("```") || marker.starts_with("~~~") {
                        self.fence = false;
                    }
                    self.fence_line.clear();
                } else if self.fence_line.len() < 16 {
                    self.fence_line.push(c);
                }
                continue;
            }
            self.pending.push(c);
            if inside_link(&self.pending) {
                continue;
            }
            let strong = matches!(c, '。' | '？' | '！' | '\n' | '!' | '?' | '；' | ';');
            let weak = matches!(c, '，' | ',' | '：' | ':' | '、');
            let len = self.pending.chars().count();
            if strong || (weak && len >= WEAK_FLUSH) || len >= HARD_FLUSH {
                self.flush()
            }
        }
        if done {
            self.flush()
        }
    }
    fn flush(&mut self) {
        let s = std::mem::take(&mut self.pending);
        let marker = s.trim_start();
        if marker.starts_with("```") || marker.starts_with("~~~") {
            self.fence = true;
            self.fence_line.clear();
            return;
        }
        let t = speech_text(&s);
        if !t.is_empty() && self.queue.len() < 64 {
            self.queue.push_back(t)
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
                crate::conversation::intent::classify(spoken),
                crate::conversation::intent::Act::Stop | crate::conversation::intent::Act::Pause
            )
            && !crate::conversation::attention::silence(spoken)
            && crate::conversation::attention::invocation(spoken).is_none()
    }
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty() || !self.queue.is_empty()
    }
}
// Punctuation inside an in-progress URL is not a sentence boundary.
fn inside_link(pending: &str) -> bool {
    let tail = pending
        .rsplit(|c: char| c.is_whitespace() || c == '\n')
        .next()
        .unwrap_or(pending);
    // The colon of "http:" arrives before the slashes do, so match the scheme
    // itself; anything left of the closing ")" is still part of the URL.
    let Some(start) = tail.find("https:").or_else(|| tail.find("http:")) else {
        return false;
    };
    !tail[start..].contains(')')
}
fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
// Turn a marked-up fragment into the words a reader should actually say:
// list bullets, emphasis markers, code fences, headings, links and table
// pipes are display syntax, not speech. Left untouched they were read as
// stray symbols or produced isolated one-word utterances at every line break.
fn speech_text(raw: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let line = strip_prefixes(line);
        if line.is_empty() {
            continue;
        }
        let cleaned = if line.starts_with('|') || line.ends_with('|') {
            let cells: Vec<String> = line
                .trim_matches('|')
                .split('|')
                .map(clean_inline)
                .filter(|c| c.chars().any(|ch| ch.is_alphanumeric()))
                .collect();
            cells.join("，")
        } else {
            clean_inline(line)
        };
        let mut tidy = cleaned.trim().trim_start_matches(['，', ',', '、']).trim().to_owned();
        if !tidy.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        if tidy.ends_with('、') || tidy.ends_with(',') || tidy.ends_with('：') {
            tidy.pop();
            tidy.push('，');
        }
        out.push(tidy);
    }
    out.join("，")
}
fn clean_inline(line: &str) -> String {
    let mut kept = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '`' | '#' | '~' | '_' => {}
            '[' => {
                for inner in chars.by_ref() {
                    if inner == ']' {
                        break;
                    }
                    kept.push(inner);
                }
                if chars.peek() == Some(&'(') {
                    chars.next();
                    for inner in chars.by_ref() {
                        if inner == ')' {
                            break;
                        }
                    }
                }
            }
            '：' => kept.push('，'),
            '|' => kept.push('，'),
            '•' | '·' => {}
            _ => kept.push(c),
        }
    }
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn strip_prefixes(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        let start = s;
        for mark in ["> ", ">", "• ", "•", "· ", "·", "- ", "* ", "+ "] {
            if let Some(rest) = s.strip_prefix(mark) {
                s = rest.trim_start();
                break;
            }
        }
        // Ordered list prefixes such as "1. " / "2、" / "3)".
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let rest = &s[digits..];
            if let Some(r) = rest
                .strip_prefix('.')
                .or_else(|| rest.strip_prefix('、'))
                .or_else(|| rest.strip_prefix(')'))
                .or_else(|| rest.strip_prefix('）'))
            {
                let listed = rest.starts_with('、')
                    || rest.starts_with(')')
                    || rest.starts_with('）')
                    || r.starts_with(char::is_whitespace);
                if listed {
                    s = r.trim_start();
                }
            }
        }
        // Markdown headings: "# Title".
        let hashes = s.bytes().take_while(|&b| b == b'#').count();
        if hashes > 0 {
            s = s[hashes..].trim_start();
        }
        if s == start {
            return s;
        }
    }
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
        p.feed("打开 Oriwake。暂停", true);
        p.next();
        p.next();
        assert!(p.echo("打开oriwake"));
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
    #[test]
    fn cuts_at_commas_only_after_a_phrase() {
        let mut p = Playback::default();
        p.feed("好的，", false);
        assert!(p.next().is_none(), "过短的逗号片段不应单独合成");
        p.feed("没问题。", false);
        assert_eq!(p.next().as_deref(), Some("好的，没问题。"));
        let mut p = Playback::default();
        p.feed("日常问答、解释概念、写作、翻译、总结", false);
        assert_eq!(p.next().as_deref(), Some("日常问答、解释概念、写作，"));
        p.feed("、头脑风暴\n", false);
        assert_eq!(p.next().as_deref(), Some("翻译、总结、头脑风暴"));
    }
    #[test]
    fn strips_markup_before_speaking() {
        let mut p = Playback::default();
        p.feed(
            "- **日常** 问答 `代码`\n1. [链接](https://example.com/a) 和 说明\n| 表 | 格 |\n```\nlet x = 1;\n```\n",
            true,
        );
        let parts: Vec<_> = std::iter::from_fn(|| p.next()).collect();
        assert_eq!(parts, vec!["日常 问答 代码", "链接 和 说明", "表，格"]);
        assert!(
            parts
                .iter()
                .all(|s| !s.contains("http") && !s.contains('*') && !s.contains('`'))
        );
    }
}
