// Addressing is a local interaction policy, not speaker identification. VAD
// only detects sound; an explicit invocation establishes who it is meant for.
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Speech {
    Ignore,
    Wake,
    Silence,
    Text(String),
}

// The local recognizer has no context for the name "瓦力" and routinely
// writes it with a homophone (瓦丽/瓦砾/wa利), or turns "嘿瓦力" into
// "黑瓦力". Accept those spellings as the same invocation so the wake word
// works reliably offline; ordinary words that only share one character
// (瓦解, 瓦片) never match.
const WAKE_PREFIXES: &[&str] = &["你好", "您好", "嘿", "黑", "嗨", "喂", "哎", "诶"];
const WAKE_STEMS: &[&str] = &[
    "hey wali",
    "小瓦力",
    "小瓦丽",
    "wall-e",
    "wally",
    "walle",
    "wali",
    "小瓦",
    "瓦力",
    "瓦丽",
    "瓦莉",
    "瓦利",
    "瓦砾",
    "瓦里",
    "瓦立",
    "瓦粒",
    "瓦厉",
    "瓦励",
    "瓦历",
    "瓦例",
    "瓦俐",
    "瓦栗",
    "瓦笠",
    "瓦荔",
    "娃力",
    "哇力",
    "挖力",
    "袜力",
    "wa利",
    "wa力",
    "wa丽",
    "wa莉",
    "wa里",
    "wa砾",
];
fn wake_stem(raw: &str) -> Option<usize> {
    for stem in WAKE_STEMS {
        if stem.is_ascii() {
            if raw.len() >= stem.len()
                && raw.is_char_boundary(stem.len())
                && raw[..stem.len()].eq_ignore_ascii_case(stem)
            {
                // Don't treat names such as Waline as an invocation.
                if raw[stem.len()..].starts_with(|c: char| c.is_ascii_alphabetic()) {
                    continue;
                }
                return Some(stem.len());
            }
        } else if raw.starts_with(stem) {
            return Some(stem.len());
        }
    }
    None
}
fn wake_tail(tail: &str) -> &str {
    tail.trim_start_matches(|c: char| c.is_whitespace() || "，,。.!！:：?？、".contains(c))
}
pub fn invocation(raw: &str) -> Option<&str> {
    let raw = raw.trim_start();
    if let Some(len) = wake_stem(raw) {
        return Some(wake_tail(&raw[len..]));
    }
    for prefix in WAKE_PREFIXES {
        if let Some(after) = raw.strip_prefix(prefix) {
            let rest = wake_tail(after);
            if let Some(len) = wake_stem(rest) {
                return Some(wake_tail(&rest[len..]));
            }
        }
    }
    None
}

pub fn silence(raw: &str) -> bool {
    let key: String = raw.chars().filter(|c| c.is_alphanumeric()).collect();
    [
        "别读了",
        "不用读了",
        "停止朗读",
        "暂停朗读",
        "先别读",
        "先别说话",
        "别说了",
        "停止播报",
        "不用念了",
    ]
    .contains(&key.as_str())
}

pub fn hear_during_task(raw: &str, done: bool) -> Speech {
    if !done {
        return Speech::Ignore;
    }
    if let Some(text) = invocation(raw) {
        return if silence(text) {
            Speech::Silence
        } else if text.is_empty() {
            Speech::Wake
        } else if crate::intent::is_ignorable(text) {
            Speech::Ignore
        } else {
            Speech::Text(text.to_owned())
        };
    }
    let command = raw.trim_matches(|c: char| c.is_whitespace() || "，,。.!！?？".contains(c));
    if matches!(command, "停" | "停止" | "停止任务" | "取消任务")
        || command.eq_ignore_ascii_case("stop")
        || silence(raw)
    {
        return if silence(raw) {
            Speech::Silence
        } else {
            Speech::Text(command.to_owned())
        };
    }
    // No wake prefix is required: a complete, actionable instruction spoken
    // during a task is handled directly (queue, correction, pause/resume, or
    // a progress / delivery-format follow-up). Pure chatter and noise still
    // stay out so background conversation cannot steer the desktop task.
    let actionable = match crate::intent::classify(raw) {
        crate::intent::Act::Task(_)
        | crate::intent::Act::Next(_)
        | crate::intent::Act::Pause
        | crate::intent::Act::Resume => true,
        crate::intent::Act::Correction(rest) => !rest.trim().is_empty(),
        crate::intent::Act::Chat(core) => {
            crate::intent::progress_question(raw)
                || crate::intent::concurrent_question(raw)
                || crate::intent::task_delivery_follow_up(&core)
        }
        _ => false,
    };
    if actionable && !crate::intent::is_ignorable(raw) {
        Speech::Text(raw.trim().to_owned())
    } else {
        Speech::Ignore
    }
}

#[derive(Default)]
pub struct Attention {
    until: Option<Duration>,
    admitted: bool,
    rejected: bool,
}
impl Attention {
    pub fn open(&mut self, now: Duration) {
        self.until = Some(now + Duration::from_secs(180));
        self.admitted = false;
        self.rejected = false;
    }
    pub fn refresh(&mut self, now: Duration) {
        if self.until.is_some() {
            self.open(now);
        }
    }
    pub fn awaiting_invocation(&self) -> bool {
        self.until.is_none()
    }
    pub fn end_utterance(&mut self) {
        self.admitted = false;
        self.rejected = false;
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn hear(&mut self, raw: &str, now: Duration, speaking: bool, done: bool) -> Speech {
        let wake = invocation(raw);
        let text = wake.unwrap_or(raw).trim();
        let explicit_stop = silence(text)
            || matches!(
                crate::intent::classify(text),
                crate::intent::Act::Stop | crate::intent::Act::Pause
            );
        let allowed = wake.is_some()
            || (explicit_stop && done)
            || (!self.rejected
                && (self.admitted || (!speaking && self.until.is_some_and(|until| now <= until))));
        if wake.is_some() {
            self.open(now);
        }
        if !allowed || crate::intent::is_ignorable(text) || text.is_empty() {
            if !allowed && !done {
                self.rejected = true;
            }
            if done {
                self.end_utterance();
            }
            return if wake.is_some() {
                Speech::Wake
            } else {
                Speech::Ignore
            };
        }
        self.admitted = true;
        if done {
            self.open(now);
            self.end_utterance();
        }
        if silence(text) {
            return if done {
                Speech::Silence
            } else if wake.is_some() {
                Speech::Wake
            } else {
                Speech::Ignore
            };
        }
        Speech::Text(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_task_accepts_addressed_finals_and_explicit_stop() {
        for words in ["[BLANK_AUDIO]", "算了", "停止播放电视", "今天天气真好"] {
            assert_eq!(hear_during_task(words, true), Speech::Ignore);
        }
        // No wake prefix is needed for an actionable instruction.
        assert_eq!(
            hear_during_task("你帮我打开微信", false),
            Speech::Ignore
        );
        assert_eq!(
            hear_during_task("你帮我打开微信", true),
            Speech::Text("你帮我打开微信".into())
        );
        assert_eq!(
            hear_during_task("整理成 Excel", true),
            Speech::Text("整理成 Excel".into())
        );
        assert_eq!(
            hear_during_task("进度怎么样", true),
            Speech::Text("进度怎么样".into())
        );
        assert_eq!(
            hear_during_task("瓦力，整理成 Excel", false),
            Speech::Ignore
        );
        assert_eq!(
            hear_during_task("瓦力，整理成 Excel", true),
            Speech::Text("整理成 Excel".into())
        );
        assert_eq!(hear_during_task("瓦力，嗯", true), Speech::Ignore);
        assert_eq!(hear_during_task("停止任务", false), Speech::Ignore);
        assert_eq!(
            hear_during_task("停止任务。", true),
            Speech::Text("停止任务".into())
        );
        assert_eq!(hear_during_task("别读了", true), Speech::Silence);
    }

    #[test]
    fn completion_cannot_reopen_closed_attention() {
        let mut attention = Attention::default();
        attention.open(Duration::ZERO);
        attention.reset();
        attention.refresh(Duration::from_secs(1));
        assert!(attention.awaiting_invocation());
        assert_eq!(
            attention.hear("瓦力，继续", Duration::from_secs(2), false, true),
            Speech::Text("继续".into())
        );
        assert!(!attention.awaiting_invocation());
    }
    #[test]
    fn background_speech_during_reading_never_opens_attention() {
        let mut gate = Attention::default();
        gate.open(Duration::ZERO);
        for text in ["今天晚上吃什么", "打开电视", "嗯", "[BLANK_AUDIO]", "北京"] {
            for done in [false, true] {
                assert_eq!(
                    gate.hear(text, Duration::from_secs(1), true, done),
                    Speech::Ignore
                );
            }
        }
        assert_eq!(
            gate.hear("停止", Duration::from_secs(1), true, false),
            Speech::Ignore
        );
        assert_eq!(
            gate.hear("停止播放电视里的节目", Duration::from_secs(1), true, true),
            Speech::Ignore
        );
        assert_eq!(
            gate.hear("打开", Duration::from_secs(2), true, false),
            Speech::Ignore
        );
        assert_eq!(
            gate.hear("打开电视", Duration::from_secs(3), false, true),
            Speech::Ignore
        );
    }
    #[test]
    fn explicit_invocation_admits_the_whole_utterance() {
        let mut gate = Attention::default();
        assert_eq!(gate.hear("瓦力", Duration::ZERO, true, false), Speech::Wake);
        assert_eq!(
            gate.hear("瓦力，为什么用柱状图？", Duration::ZERO, true, true),
            Speech::Text("为什么用柱状图？".into())
        );
        assert_eq!(
            gate.hear("北京", Duration::from_secs(2), false, true),
            Speech::Text("北京".into())
        );
        assert_eq!(
            gate.hear("打开电视", Duration::from_secs(183), false, true),
            Speech::Ignore
        );
        gate.reset();
        assert_eq!(
            gate.hear("北京", Duration::ZERO, false, true),
            Speech::Ignore
        );
    }
    #[test]
    fn stop_reading_is_separate_from_stopping_the_task() {
        let mut gate = Attention::default();
        assert_eq!(
            gate.hear("别读了", Duration::ZERO, true, true),
            Speech::Silence
        );
        assert_eq!(
            gate.hear("瓦力，停止任务", Duration::ZERO, true, true),
            Speech::Text("停止任务".into())
        );
        assert!(invocation("WALI，打开计算器").is_some());
        assert!(invocation("打开瓦力 API").is_none());
        assert!(invocation("Waline 网站").is_none());
    }
    #[test]
    fn recognizer_homophones_still_invoke_the_wake_word() {
        for (spoken, tail) in [
            ("瓦丽", ""),
            ("wa利", ""),
            ("瓦砾", ""),
            ("娃力", ""),
            ("黑瓦力", ""),
            ("你好，瓦丽", ""),
            ("嘿，瓦力", ""),
            ("瓦丽别读了", "别读了"),
            ("瓦砾停止任务", "停止任务"),
            ("瓦丽，帮我打开计算器", "帮我打开计算器"),
            ("你好，瓦丽，打开计算器", "打开计算器"),
            ("小瓦丽，继续", "继续"),
            ("WaLi，打开计算器", "打开计算器"),
        ] {
            assert_eq!(invocation(spoken), Some(tail), "{spoken}");
        }
        for ordinary in ["瓦解", "瓦片有什么用途", "瓷砖"] {
            assert!(invocation(ordinary).is_none(), "{ordinary}");
        }
        let mut gate = Attention::default();
        assert_eq!(
            gate.hear("瓦丽", Duration::ZERO, true, false),
            Speech::Wake
        );
        assert!(!gate.awaiting_invocation());
        assert_eq!(
            gate.hear("瓦砾，别读了", Duration::ZERO, true, true),
            Speech::Silence
        );
    }
    #[test]
    fn follow_up_after_long_answer_does_not_require_wake_word() {
        let mut gate = Attention::default();
        gate.open(Duration::ZERO);
        assert_eq!(
            gate.hear("再详细一点", Duration::from_secs(90), false, true),
            Speech::Text("再详细一点".into())
        );
        assert_eq!(
            gate.hear("有哪些例子", Duration::from_secs(140), false, true),
            Speech::Text("有哪些例子".into())
        );
    }
    #[test]
    fn expired_or_noise_input_does_not_extend_the_window() {
        let mut gate = Attention::default();
        gate.open(Duration::ZERO);
        assert_eq!(
            gate.hear("嗯", Duration::from_secs(179), false, true),
            Speech::Ignore
        );
        assert_eq!(
            gate.hear("为什么这样", Duration::from_secs(181), false, true),
            Speech::Ignore
        );
        gate.open(Duration::from_secs(182));
        assert_eq!(
            gate.hear("为什么这样", Duration::from_secs(183), false, true),
            Speech::Text("为什么这样".into())
        );
    }
}
