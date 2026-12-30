// [INPUT]: 归一化文本与Act。
// [OUTPUT]: 区分任务、追问与闲聊。
// [POS]: 由 conversation/intent.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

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
pub(super) fn dialogue_follow_up(raw: &str) -> bool {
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
pub(super) fn questions_and_task_parameters_use_different_lanes() {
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
pub(super) fn completed_task_questions_do_not_trigger_new_desktop_observations() {
    assert!(retrospective_question("刚才打开的网页识别码是什么？只回复识别码。"));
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

pub(super) fn strip_connector_once(s: &str) -> Option<&str> {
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
        let mut next = strip_connector_once(&cleaned).unwrap_or(&cleaned).to_owned();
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
