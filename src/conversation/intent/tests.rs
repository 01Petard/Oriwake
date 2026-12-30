// [INPUT]: intent.rs的公开与内部接口。
// [OUTPUT]: 验证归一化命令、纠正和补充语句。
// [POS]: 仅在测试构建中编译，由 conversation/intent.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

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
    assert_eq!(classify("停止打开浏览器"), Act::Chat("停止打开浏览器".into()));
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
    assert_eq!(classify("等等，改成一点五倍"), Act::Correction("一点五倍".into()));
    assert_eq!(classify("不对，应该是点击保存"), Act::Correction("点击保存".into()));
    assert_eq!(
        classify("不是打开浏览器，是打开计算器"),
        Act::Correction("打开计算器".into())
    );
    assert_eq!(classify("别点预览，改成点取消"), Act::Correction("点取消".into()));
    assert_eq!(classify("错了"), Act::Correction(String::new()));
    assert_eq!(classify("不要打开浏览器"), Act::Correction(String::new()));
    assert_eq!(
        classify("打开浏览器，不对，打开计算器"),
        Act::Correction("打开计算器".into())
    );
    assert_eq!(classify("算了"), Act::Stop);
    assert_eq!(classify("算了，打开计算器吧"), Act::Correction("打开计算器吧".into()));
}

#[test]
fn additive_followups_keep_their_connector_and_get_cleaned() {
    assert_eq!(classify("然后打开计算器"), Act::Next("然后打开计算器".into()));
    assert_eq!(classify("顺便查一下天气"), Act::Next("顺便查一下天气".into()));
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
