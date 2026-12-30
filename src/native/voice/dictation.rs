// [INPUT]: 候选文字和停顿时长。
// [OUTPUT]: 过滤片段并判断听写提交时机。
// [POS]: 由 native/voice.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// Rerank only equivalent single-command alternatives. Never turn a question,
// negation or multi-step instruction into a click.
pub(super) fn choose<'a>(options: &'a [String], targets: &[&str]) -> &'a str {
    let first = options.first().map(String::as_str).unwrap_or("");
    let Some(verb) = ["点击", "定位", "找到", "请点击", "帮我点击", "请帮我点击"]
        .into_iter()
        .find(|v| first.starts_with(v))
    else {
        return first;
    };
    let label = &first[verb.len()..];
    if label.is_empty()
        || label.contains(['，', ',', '。', '？', '?', '不', '别'])
        || label.contains("然后")
        || label.contains("接着")
        || targets.contains(&label)
    {
        return first;
    }
    let mut choice = None;
    for other in options.iter().skip(1) {
        if let Some(candidate) = other.strip_prefix(verb)
            && candidate.chars().count() == label.chars().count()
            && targets.contains(&candidate)
        {
            if choice.is_some_and(|prev| prev != other.as_str()) {
                return first;
            }
            choice = Some(other.as_str());
        }
    }
    choice.unwrap_or(first)
}

pub(in crate::native) struct Draft {
    pub text: String,
    pub changed: Instant,
    pub inline: bool,
}
pub(in crate::native) fn speech_fragment(s: &str) -> bool {
    let words = s.trim_matches(|c: char| c.is_whitespace() || "，。！？、…,.!?".contains(c));
    words.is_empty()
        || (words.chars().count() == 1
            && !matches!(
                crate::conversation::intent::classify(words),
                crate::conversation::intent::Act::Stop
                    | crate::conversation::intent::Act::Pause
                    | crate::conversation::intent::Act::Resume
                    | crate::conversation::intent::Act::Ack
                    | crate::conversation::intent::Act::Correction(_)
            ))
        || words.chars().all(|c| "嗯呃啊哦唔欸".contains(c))
        || (words.chars().count() <= 3
            && words
                .chars()
                .all(|c| c.is_ascii_digit() || "零〇一二两三四五六七八九十".contains(c)))
}

pub(in crate::native) fn draft_timed_out(since_partial_ms: u128) -> bool {
    since_partial_ms > 650
}
