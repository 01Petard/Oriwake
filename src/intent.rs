// Utterance-level intent for continuous conversation.
//
// One user utterance can be: noise (filler, backchannel, non-speech tag), a
// control word (stop / pause / resume), a correction ("不对，改成…"), an
// additive follow-up meant to run after the current task ("然后打开计算器"),
// a desktop task, or chat. Routing by this act keeps background chatter from
// interrupting work and turns follow-ups into an ordered queue.
//
// Reference behaviour from open-skydive / freefall: whole-utterance stop words,
// backchannels ("mm-hm") never start a turn, and a correction replaces the
// running goal before the next observation.

const FILLER_CHARS: &str = "嗯唔呃额啊哦噢喔哎诶唉嘿哈呵哼呀呐咯啦嘛咦哇啧嘶咳";

// Compact (punctuation and spaces removed, ASCII lower-cased) forms.
const ACK_WORDS: &[&str] = &[
    "好",
    "好的",
    "好哒",
    "好吧",
    "好呀",
    "好好",
    "行了",
    "行",
    "行吧",
    "行啊",
    "可以",
    "可以的",
    "对",
    "对的",
    "对对",
    "对对对",
    "是",
    "是的",
    "是啊",
    "没错",
    "谢谢",
    "谢谢你",
    "谢谢啦",
    "多谢",
    "谢了",
    "辛苦了",
    "麻烦你了",
    "没事",
    "没关系",
    "不客气",
    "收到",
    "明白",
    "明白了",
    "知道",
    "知道了",
    "懂了",
    "了解",
    "了解啦",
    "太好了",
    "真棒",
    "厉害",
    "ok",
    "okay",
    "okk",
    "yeah",
    "yep",
    "yup",
    "yes",
    "sure",
    "thanks",
    "thankyou",
    "thank you",
    "cool",
    "nice",
    "great",
    "alright",
    "all right",
    "gotit",
    "got it",
    "你好",
    "您好",
    "hi",
    "hello",
    "哈喽",
    "嗨",
];

// Chinese acknowledgements that may precede a real request ("好的，打开计算器").
const ACK_LEAD: &[&str] = &[
    "好的",
    "好哒",
    "好吧",
    "行吧",
    "可以的",
    "可以",
    "是的",
    "对的",
    "没错",
    "谢谢",
    "多谢",
    "收到",
    "明白了",
    "知道了",
    "了解",
    "你好",
    "您好",
];

const STOP_WORDS: &[&str] = &[
    "停止",
    "停",
    "停下",
    "停下来",
    "停住",
    "停手",
    "取消",
    "取消任务",
    "别做了",
    "不要做了",
    "别弄了",
    "不要弄了",
    "别干了",
    "终止",
    "结束",
    "结束任务",
    "停止任务",
    "放弃",
    "算了",
    "不用了",
    "不要了",
    "不做了",
    "不弄了",
    "stop",
    "cancel",
    "abort",
    "halt",
    "quit",
    "nevermind",
    "never mind",
];

const PAUSE_WORDS: &[&str] = &[
    "暂停",
    "暂停一下",
    "暂停任务",
    "停一下",
    "等一下",
    "等等",
    "等一等",
    "先停一下",
    "先等等",
    "先停",
    "先暂停",
    "别动",
    "先别动",
    "慢着",
    "稍等",
    "wait",
    "hold on",
    "pause",
];

const RESUME_WORDS: &[&str] = &[
    "继续",
    "继续吧",
    "继续操作",
    "继续任务",
    "继续刚才",
    "继续刚才的",
    "接着",
    "接着来",
    "接着做",
    "接着干",
    "恢复",
    "恢复任务",
    "往下",
    "go on",
    "continue",
    "resume",
    "keep going",
];

// Verbs that start a desktop request; also used to decide whether an
// acknowledgement prefix can be stripped and a clause is a replacement command.
const COMMAND_VERBS: &[&str] = &[
    "打开",
    "启动",
    "调出",
    "切换到",
    "切到",
    "点击",
    "点一下",
    "点开",
    "点它",
    "点",
    "定位",
    "找到",
    "等待",
    "勾选",
    "取消勾选",
    "取消",
    "输入",
    "在",
    "搜索",
    "搜一下",
    "搜",
    "圈出",
    "标注",
    "指给我看",
    "看屏",
    "看图",
    "写",
    "新建",
    "创建",
    "整理",
    "关闭",
    "退出",
    "发送",
    "填写",
    "填",
    "按",
    "选择",
    "查",
    "查询",
    "打开一下",
    "帮我",
    "请",
    "麻烦",
    "把",
    "任务",
    "重新规划",
    "先",
    "再",
];

// Leading connectors that mark an additive follow-up ("然后…", "顺便…").
const CONNECTORS: &[&str] = &[
    "做完之后",
    "做完后",
    "完成之后",
    "完成后",
    "紧接着",
    "顺便",
    "顺带",
    "然后",
    "接着",
    "随后",
    "之后",
    "另外",
    "还有",
    "同时",
    "并且",
    "下一步",
    "最后",
    "别忘了",
    "记得",
    "再帮我",
    "再帮忙",
    "再",
];

// Replacements that turn a correction marker into the new request.
const REPLACERS: &[&str] = &[
    "改成",
    "换成",
    "改为",
    "换为",
    "应该是",
    "应该",
    "而是",
    "重来",
    "重新说",
    "重新",
    "改一下",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    // Pure filler or non-speech: never send, never interrupt.
    Filler,
    // Acknowledgement: ignored while busy, briefly answered when idle.
    Ack,
    Stop,
    Pause,
    Resume,
    // Correction(new request). Empty means retract: stop the current work.
    Correction(String),
    // Additive follow-up, carried with its connector.
    Next(String),
    Task(String),
    Chat(String),
}

fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn noise_bracket(inner: &str) -> bool {
    let t = inner.trim();
    if t.is_empty() {
        return true;
    }
    if t.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ' | '.' | ':'))
    {
        return true;
    }
    [
        "笑",
        "咳",
        "噪",
        "静音",
        "音乐",
        "掌声",
        "喘",
        "叹",
        "哭",
        "杂音",
        "沉默",
        "背景",
        "听不清",
        "无声",
        "空白",
        "嗯",
        "啊",
        "哦",
    ]
    .iter()
    .any(|w| t.contains(w))
}

// Drop speech-to-text noise tags such as [BLANK_AUDIO], (coughing), (笑声),
// *laughs* and musical notes, keeping real bracketed content like （1.5倍）.
pub fn spoken_text(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let close = match c {
            '[' => Some(']'),
            '(' => Some(')'),
            '（' => Some('）'),
            '【' => Some('】'),
            '*' => Some('*'),
            _ => None,
        };
        if let Some(close) = close
            && let Some(end) = chars[i + 1..].iter().position(|&x| x == close)
        {
            let inner: String = chars[i + 1..i + 1 + end].iter().collect();
            if noise_bracket(&inner) || c == '*' {
                i = i + end + 2;
                continue;
            }
        }
        if matches!(c, '♪' | '♫') {
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn has_word(s: &str) -> bool {
    s.chars().any(|c| c.is_alphanumeric())
}

fn is_filler(cc: &str) -> bool {
    if cc.is_empty() {
        return true;
    }
    if cc.chars().all(|ch| FILLER_CHARS.contains(ch)) {
        return true;
    }
    matches!(
        cc,
        "uh" | "um"
            | "umm"
            | "er"
            | "erm"
            | "ermm"
            | "ah"
            | "oh"
            | "eh"
            | "hmm"
            | "hm"
            | "hmmm"
            | "mm"
            | "mmm"
            | "mhm"
            | "uhhuh"
            | "mmhmm"
            | "huh"
            | "ugh"
    )
}

fn in_words(list: &[&str], cc: &str) -> bool {
    list.iter().any(|w| compact(w) == cc)
}

fn strip_particles(s: &str) -> &str {
    s.trim_end_matches(['吧', '啊', '呀', '哦', '嘛', '啦', '呗', '哈', '呢'])
        .trim_end()
}

fn is_ack(cc: &str) -> bool {
    let tail = cc.trim_start_matches(|c: char| FILLER_CHARS.contains(c));
    !tail.is_empty() && in_words(ACK_WORDS, tail)
}

fn strip_separators(s: &str) -> &str {
    s.trim_start_matches(|c: char| c.is_whitespace() || "，,。.！!、…；;：:".contains(c))
}

fn starts_with_verb(s: &str) -> bool {
    COMMAND_VERBS.iter().any(|v| s.starts_with(v))
        || crate::agent::wants_action(s)
        || !matches!(crate::navigation::route(s), crate::navigation::Route::Other)
        || crate::research::digest_intent(s).is_some()
}

// Strip leading interjections ("嗯，", "好的，") so the request underneath is
// routed like a plain one; never strips part of a real name ("好友").
fn strip_leading_noise(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    loop {
        let trimmed = strip_separators(&s)
            .trim_start_matches(|c: char| FILLER_CHARS.contains(c))
            .trim_start();
        let trimmed = strip_separators(trimmed);
        let mut next = trimmed.to_owned();
        let mut changed = next.len() != s.len();
        for w in ACK_LEAD {
            if let Some(rest) = next.strip_prefix(w) {
                let rest_trim = strip_separators(rest);
                let separated = rest_trim.len() != rest.len();
                if separated || starts_with_verb(rest_trim) {
                    next = rest_trim.to_owned();
                    changed = true;
                    break;
                }
            }
        }
        for w in ["ok", "okay", "hello", "hi"] {
            if next.len() > w.len()
                && next.is_char_boundary(w.len())
                && next[..w.len()].eq_ignore_ascii_case(w)
            {
                let rest = &next[w.len()..];
                if rest.starts_with([' ', ',', '，', '。', '!', '！']) {
                    next = strip_separators(rest).to_owned();
                    changed = true;
                    break;
                }
            }
        }
        s = next;
        if !changed {
            return s;
        }
    }
}

fn is_question(core: &str) -> bool {
    let t = core.trim_end_matches(['。', '！', '!']);
    t.ends_with(['吗', '么', '呢', '？', '?'])
        || [
            "怎么",
            "如何",
            "为什么",
            "能不能",
            "可以吗",
            "是什么",
            "谁是",
            "哪个",
            "在哪儿",
            "哪里",
            "是什么",
        ]
        .iter()
        .any(|w| core.contains(w))
}

fn replacement(rest: &str) -> String {
    let mut t = strip_separators(rest).trim();
    loop {
        let next = REPLACERS
            .iter()
            .find_map(|w| t.strip_prefix(w).map(|r| strip_separators(r).trim()))
            .unwrap_or(t);
        if next == t {
            break;
        }
        t = next;
    }
    let t = t.trim_matches(|c: char| c.is_whitespace() || "，,。.！!？?".contains(c));
    if t.is_empty() {
        return String::new();
    }
    if starts_with_verb(t) {
        t.to_owned()
    } else {
        strip_separators(rest)
            .trim()
            .trim_matches(|c: char| "，,。.！!？?".contains(c))
            .to_owned()
    }
}

fn marker_tail(s: &str) -> Option<String> {
    let mut best: Option<(usize, &str)> = None;
    for w in ["改成", "换成", "改为", "换为", "而是", "应该是", "应该"] {
        if let Some(pos) = s.find(w)
            && pos > 0
            && best.is_none_or(|(at, _)| pos < at)
        {
            best = Some((pos, w));
        }
    }
    let (pos, w) = best?;
    let tail = replacement(&s[pos + w.len()..]);
    (!tail.is_empty()).then_some(tail)
}

fn second_clause(rest: &str) -> Option<&str> {
    let pos = rest.find(['，', ',', '；', ';'])?;
    let tail = strip_separators(&rest[pos..]).trim();
    (!tail.is_empty()).then_some(tail)
}

fn correction(core: &str) -> Option<Act> {
    let l = strip_separators(core);
    for w in ["先别", "不要", "不用", "不想", "不需要", "别"] {
        if let Some(rest) = l.strip_prefix(w) {
            if let Some(tail) = marker_tail(l) {
                return Some(Act::Correction(tail));
            }
            if let Some(tail) = second_clause(rest)
                && starts_with_verb(tail)
            {
                return Some(Act::Correction(replacement(tail)));
            }
            return Some(Act::Correction(String::new()));
        }
    }
    for w in [
        "不对不对",
        "不对",
        "搞错了",
        "弄错了",
        "错了",
        "不是这样",
        "不是的",
        "不是",
    ] {
        if let Some(rest) = l.strip_prefix(w) {
            if let Some(tail) = marker_tail(l) {
                return Some(Act::Correction(tail));
            }
            if !w.starts_with("不是")
                && let Some(tail) = second_clause(rest)
                && starts_with_verb(tail)
            {
                return Some(Act::Correction(replacement(tail)));
            }
            if w.starts_with("不是")
                && let Some(tail) = second_clause(rest)
            {
                if starts_with_verb(tail) {
                    return Some(Act::Correction(replacement(tail)));
                }
                // "不是X，是Y": strip a leading 是/要/应该 on the second clause.
                let t = ["而是", "应该是", "应该", "是", "要"]
                    .iter()
                    .find_map(|k| tail.strip_prefix(k).map(str::trim))
                    .unwrap_or(tail);
                let t = replacement(t);
                if !t.is_empty() {
                    return Some(Act::Correction(t));
                }
            }
            return Some(Act::Correction(String::new()));
        }
    }
    for w in ["等等", "等一下", "先等等", "慢着", "算了"] {
        if let Some(rest) = l.strip_prefix(w) {
            let rest_t = strip_separators(rest);
            if rest_t.is_empty() {
                continue;
            }
            if w == "算了" && in_words(STOP_WORDS, &compact(strip_particles(rest_t))) {
                return Some(Act::Stop);
            }
            if let Some(tail) = marker_tail(l) {
                return Some(Act::Correction(tail));
            }
            return Some(Act::Correction(replacement(rest_t)));
        }
    }
    // Mid-sentence correction: "打开浏览器，不对，打开计算器".
    for w in [
        "，不对",
        "，错了",
        "，不是，",
        "，而是",
        "，改成",
        "，换成",
        "，改为",
    ] {
        if let Some(pos) = l.find(w)
            && pos > 0
        {
            let tail = strip_separators(&l[pos..]);
            let tail = tail
                .trim_start_matches(['不', '对', '错', '了', '是', '，', ','])
                .trim();
            let tail = replacement(tail);
            if !tail.is_empty() {
                return Some(Act::Correction(tail));
            }
        }
    }
    for w in [
        "改主意了",
        "我改主意了",
        "换一个",
        "换个",
        "重新来",
        "重新说",
        "改一下",
    ] {
        if let Some(rest) = l.strip_prefix(w) {
            let rest_t = strip_separators(rest);
            if rest_t.is_empty() {
                return Some(Act::Correction(String::new()));
            }
            if w.starts_with("换") {
                return Some(Act::Correction(format!("换成{rest_t}")));
            }
            return Some(Act::Correction(replacement(rest_t)));
        }
    }
    None
}

fn additive(core: &str) -> Option<String> {
    for w in CONNECTORS {
        if let Some(rest) = core.strip_prefix(w) {
            let rest_t = strip_separators(rest);
            if rest_t.is_empty() {
                return None;
            }
            if *w == "再" && !starts_with_verb(rest_t) {
                return None;
            }
            if ["还有", "另外"].contains(w) && is_question(core) {
                return None;
            }
            return Some(core.to_owned());
        }
    }
    None
}

const STRONG_VERBS: &[&str] = &[
    "打开",
    "启动",
    "调出",
    "切换到",
    "切到",
    "点击",
    "点一下",
    "点开",
    "点它",
    "定位",
    "找到",
    "等待",
    "勾选",
    "取消勾选",
    "输入",
    "搜索",
    "搜一下",
    "圈出",
    "标注",
    "指给我看",
    "看屏",
    "看图",
    "新建",
    "创建",
    "整理",
    "关闭",
    "退出",
    "发送",
    "发消息",
    "发个消息",
    "发一条消息",
    "发微信",
    "回复",
    "填写",
    "重新规划",
    "电脑权限",
    "权限设置",
];

fn task_body(core: &str) -> &str {
    let mut t = core.trim();
    loop {
        let next = [
            "请帮我",
            "麻烦帮我",
            "麻烦你",
            "你能帮我",
            "你帮我",
            "能帮我",
            "请给我",
            "帮我",
            "给我",
            "麻烦",
            "请",
        ]
        .iter()
        .find_map(|p| t.strip_prefix(p))
        .map(|r| r.trim_start_matches([' ', '，', ',']))
        .unwrap_or(t);
        if next == t || next.is_empty() {
            return t;
        }
        t = next;
    }
}

fn looks_like_task(core: &str) -> bool {
    if ["任务：", "任务:", "任务 "]
        .iter()
        .any(|p| core.starts_with(p))
    {
        return true;
    }
    let body = task_body(core);
    STRONG_VERBS.iter().any(|v| body.starts_with(v))
        || [
            "看屏操作",
            "看图操作",
            "看屏执行",
            "帮我看屏",
            "电脑权限",
            "权限设置",
        ]
        .iter()
        .any(|p| core.starts_with(p))
        || crate::navigation::scoped_lookup(core)
        || crate::agent::wants_action(core)
        || !matches!(
            crate::navigation::route(core),
            crate::navigation::Route::Other
        )
        || crate::research::digest_intent(core).is_some()
        || crate::document::requested(core)
        || crate::research::conversion_tool(core).is_some()
        || crate::presentation::requested(core)
}

pub fn classify(raw: &str) -> Act {
    let spoken = spoken_text(raw);
    if !has_word(&spoken) {
        return Act::Filler;
    }
    let whole = compact(&spoken);
    if is_filler(&whole) {
        return Act::Filler;
    }
    if is_ack(&whole) {
        return Act::Ack;
    }
    let cleaned = strip_leading_noise(&spoken);
    let core = cleaned
        .trim()
        .trim_matches(|c: char| c.is_whitespace() || "，,。.！!？?；;：:、…~～".contains(c));
    let cc = compact(strip_particles(core));
    if cc.is_empty() || is_filler(&cc) {
        return Act::Filler;
    }
    if is_ack(&cc) {
        return Act::Ack;
    }
    if in_words(STOP_WORDS, &cc) || cc.chars().all(|c| c == '停') && !cc.is_empty() {
        return Act::Stop;
    }
    if in_words(PAUSE_WORDS, &cc) {
        return Act::Pause;
    }
    if in_words(RESUME_WORDS, &cc) {
        return Act::Resume;
    }
    if let Some(act) = correction(core) {
        return act;
    }
    let question = is_question(core) || dialogue_follow_up(core);
    if !question && let Some(next) = additive(core) {
        return Act::Next(next);
    }
    if !question && looks_like_task(core) {
        return Act::Task(core.to_owned());
    }
    Act::Chat(core.to_owned())
}

// Greeting-only acknowledgements get a short hello instead of "好的".
pub fn is_greeting(raw: &str) -> bool {
    let c = compact(&spoken_text(raw));
    ["你好", "您好", "hello", "hi", "哈喽", "嗨"]
        .iter()
        .any(|g| c.contains(g))
}

// True for filler and acknowledgements: utterances that must never interrupt a
// task or reach a model.
pub fn is_ignorable(raw: &str) -> bool {
    matches!(classify(raw), Act::Filler | Act::Ack)
}

// Questions use a read-only conversation lane while a task is running.
// Short parameters (cities, dates, names) still belong to the active goal.
pub fn concurrent_question(raw: &str) -> bool {
    matches!(classify(raw), Act::Chat(_)) && (is_question(raw) || dialogue_follow_up(raw))
}

pub fn task_delivery_follow_up(core: &str) -> bool {
    let body = task_body(core).to_ascii_lowercase();
    ["整理成", "汇总成", "输出为", "保存为", "做成"]
        .iter()
        .find_map(|prefix| body.strip_prefix(prefix))
        .is_some_and(|format| {
            matches!(
                compact(format).as_str(),
                "excel" | "excel表格" | "excel文件" | "表格" | "xlsx" | "markdown" | "md" | "csv"
            )
        })
}

// Questions about a completed, already recorded task can be answered from
// conversation history without opening another desktop tool session.
#[cfg(test)]
pub fn retrospective_question(raw: &str) -> bool {
    let spoken = spoken_text(raw);
    let question = is_question(&spoken) || dialogue_follow_up(&spoken);
    question
        && ["刚才", "刚刚", "上次", "之前", "前面", "上一轮"]
            .iter()
            .any(|word| spoken.contains(word))
        && ![
            "现在",
            "当前",
            "重新",
            "再看",
            "再读",
            "再查",
            "再打开",
            "刷新",
            "更新",
            "变化",
            "点击",
            "输入",
            "填写",
            "发送",
            "下载",
            "保存",
            "写入",
            "继续操作",
        ]
        .iter()
        .any(|word| spoken.contains(word))
}
fn dialogue_follow_up(raw: &str) -> bool {
    [
        "解释一下",
        "讲讲",
        "聊聊",
        "你觉得",
        "说详细",
        "再详细",
        "详细说",
        "具体说",
        "展开说",
        "再说说",
        "还有哪些",
        "还有什么",
        "有什么区别",
        "举个例子",
        "举例",
        "接下来呢",
        "继续讲",
        "继续说",
        "再讲讲",
    ]
    .iter()
    .any(|p| raw.trim_start().starts_with(p))
}

pub fn progress_question(raw: &str) -> bool {
    let key = compact(raw);
    [
        "进度怎么样",
        "现在进度",
        "做到哪了",
        "做到哪一步了",
        "你在做什么",
        "你在干什么",
        "完成了吗",
        "做好了吗",
        "做完了吗",
        "还在执行吗",
    ]
    .contains(&key.as_str())
}

#[test]
fn questions_and_task_parameters_use_different_lanes() {
    for goal in [
        "打开浏览器，搜索小傅哥，编程资料，之后放到 codex 输入框里。",
        "帮我把刚才搜到的资料放到 Codex 输入框。",
    ] {
        assert!(
            matches!(classify(goal), Act::Task(_)),
            "desktop request was misrouted: {goal}"
        );
    }
    for question in [
        "为什么用柱状图？",
        "这是什么意思",
        "聊聊 Rust",
        "你觉得怎么样",
        "进度怎么样？",
        "再详细一点",
        "举个例子",
        "再讲讲这个结果",
        "继续说",
    ] {
        assert!(concurrent_question(question), "{question}");
    }
    for parameter in [
        "天津",
        "明天",
        "2026年12月22日",
        "不对，改成北京",
        "然后打开计算器",
        "嗯",
        "停止",
    ] {
        assert!(!concurrent_question(parameter), "{parameter}");
    }
    assert!(progress_question("做到哪一步了？"));
    assert!(progress_question("你在做什么"));
    assert!(!progress_question("完成了吗？然后打开浏览器"));
}

#[test]
fn completed_task_questions_do_not_trigger_new_desktop_observations() {
    assert!(retrospective_question(
        "刚才打开的网页识别码是什么？只回复识别码。"
    ));
    assert!(retrospective_question("上次搜索得到的结论是什么？"));
    assert!(retrospective_question("刚才在浏览器里看到的识别码是什么？"));
    assert!(retrospective_question("上次网页读取到的编号是多少？"));
    for live in [
        "刚才的网页现在更新了吗？",
        "刚才的网页能再读一下吗？",
        "请点击刚才网页里的链接",
        "当前网页识别码是什么？",
    ] {
        assert!(!retrospective_question(live), "{live}");
    }
}

fn strip_connector_once(s: &str) -> Option<&str> {
    for w in CONNECTORS {
        if let Some(rest) = s.strip_prefix(w) {
            let rest_t = strip_separators(rest);
            if rest_t.is_empty() {
                continue;
            }
            if *w == "再" && !starts_with_verb(rest_t) {
                continue;
            }
            return Some(rest_t);
        }
    }
    None
}

// Dispatch text for a queued follow-up: drop "然后/接着/顺便/再" connectors
// and leading acknowledgements; the order is kept by the queue itself.
pub fn strip_connector(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    loop {
        let cleaned = strip_leading_noise(&s);
        let mut next = strip_connector_once(&cleaned)
            .unwrap_or(&cleaned)
            .to_owned();
        for w in ["麻烦你", "麻烦帮我", "麻烦", "请帮我", "请", "帮我"] {
            if let Some(rest) = next.strip_prefix(w) {
                let rest_t = strip_separators(rest);
                if !rest_t.is_empty() && !matches!(rest_t, "打开" | "启动") {
                    next = rest_t.to_owned();
                    break;
                }
            }
        }
        if next == s {
            return s;
        }
        s = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_noise_and_backchannels() {
        for raw in [
            "",
            "  。",
            "嗯",
            "嗯嗯嗯",
            "啊？",
            "呃……",
            "哦",
            "[BLANK_AUDIO]",
            "(coughing)",
            "（笑声）",
            "♪♪",
            "*laughs*",
            "uh",
            "umm",
            "hm",
            "mm-hmm",
        ] {
            assert_eq!(classify(raw), Act::Filler, "{raw}");
        }
        for raw in ["好的", "嗯，好的", "OK.", "谢谢！", "行", "收到", "yeah"] {
            assert_eq!(classify(raw), Act::Ack, "{raw}");
        }
        assert!(is_ignorable("好的。"));
        assert!(!is_ignorable("好的，打开计算器"));
        assert!(!is_ignorable("继续"));
        // Bracketed content that carries meaning is kept.
        assert_eq!(spoken_text("改成（1.5倍）"), "改成（1.5倍）");
    }

    #[test]
    fn control_words_are_whole_utterances() {
        for raw in ["停止", "停", "取消任务", "别做了", "算了。", "stop"] {
            assert_eq!(classify(raw), Act::Stop, "{raw}");
        }
        for raw in ["暂停", "停一下", "等一下", "等等", "先停一下"] {
            assert_eq!(classify(raw), Act::Pause, "{raw}");
        }
        for raw in ["继续", "继续吧", "接着来", "继续刚才的", "continue"] {
            assert_eq!(classify(raw), Act::Resume, "{raw}");
        }
        assert_eq!(
            classify("停止打开浏览器"),
            Act::Chat("停止打开浏览器".into())
        );
    }

    #[test]
    fn delivery_format_can_refine_the_current_task() {
        for words in ["整理成 Excel", "汇总成 Excel 表格", "输出为 Markdown"] {
            assert!(task_delivery_follow_up(words), "{words}");
        }
        for words in ["打开 Excel", "整理成 Excel 后打开微信", "整理桌面文件"] {
            assert!(!task_delivery_follow_up(words), "{words}");
        }
    }

    #[test]
    fn corrections_replace_the_request() {
        assert_eq!(
            classify("等等，改成一点五倍"),
            Act::Correction("一点五倍".into())
        );
        assert_eq!(
            classify("不对，应该是点击保存"),
            Act::Correction("点击保存".into())
        );
        assert_eq!(
            classify("不是打开浏览器，是打开计算器"),
            Act::Correction("打开计算器".into())
        );
        assert_eq!(
            classify("别点预览，改成点取消"),
            Act::Correction("点取消".into())
        );
        assert_eq!(classify("错了"), Act::Correction(String::new()));
        assert_eq!(classify("不要打开浏览器"), Act::Correction(String::new()));
        assert_eq!(
            classify("打开浏览器，不对，打开计算器"),
            Act::Correction("打开计算器".into())
        );
        assert_eq!(classify("算了"), Act::Stop);
        assert_eq!(
            classify("算了，打开计算器吧"),
            Act::Correction("打开计算器吧".into())
        );
    }

    #[test]
    fn additive_followups_keep_their_connector_and_get_cleaned() {
        assert_eq!(
            classify("然后打开计算器"),
            Act::Next("然后打开计算器".into())
        );
        assert_eq!(
            classify("顺便查一下天气"),
            Act::Next("顺便查一下天气".into())
        );
        assert_eq!(classify("再打开计算器"), Act::Next("再打开计算器".into()));
        assert_eq!(classify("然后呢？"), Act::Chat("然后呢".into()));
        assert_eq!(strip_connector("然后打开计算器"), "打开计算器");
        assert_eq!(strip_connector("接着，帮我定位 保存"), "定位 保存");
        assert_eq!(strip_connector("顺便再点击 预览"), "点击 预览");
        assert_eq!(strip_connector("再帮我打开浏览器"), "打开浏览器");
    }

    #[test]
    fn tasks_and_chat_stay_apart() {
        for raw in [
            "打开计算器",
            "嗯，打开计算器",
            "好的，打开计算器",
            "帮我点击预览",
            "在搜索框输入 你好",
            "任务：整理桌面",
            "点击它",
            "好友小白给他发一个消息，你好",
            "现在就操作，直接给这个好友小白发个消息",
        ] {
            assert!(matches!(classify(raw), Act::Task(_)), "{raw}");
        }
        for raw in [
            "怎么打开计算器？",
            "打开计算器吗",
            "今天天气怎么样",
            "帮我写代码打开浏览器",
        ] {
            assert!(matches!(classify(raw), Act::Chat(_)), "{raw}");
        }
        assert_eq!(classify("好的，打开计算器"), Act::Task("打开计算器".into()));
    }
}
