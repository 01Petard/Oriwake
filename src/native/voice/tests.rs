// [INPUT]: voice.rs的公开与内部接口。
// [OUTPUT]: 验证噪声过滤、候选选择和听写超时。
// [POS]: 仅在测试构建中编译，由 native/voice.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn noise_fragments_stay_out_of_auto_submit() {
    for fragment in ["  五。", "5", "嗯嗯", "啊！", "一二三", "车"] {
        assert!(speech_fragment(fragment));
    }
    for complete in [
        "好",
        "停",
        "停止",
        "天津",
        "五点提醒我",
        "打开谷歌浏览器使用百度搜索",
        "你好",
    ] {
        assert!(!speech_fragment(complete));
    }
}
#[test]
fn system_draft_timeout() {
    assert!(!draft_timed_out(650));
    assert!(draft_timed_out(651));
}
#[test]
fn only_rerank_matching_commands() {
    for (top, second, expected) in [
        ("点击玉兰", "点击预览", "点击预览"),
        ("点击玉兰", "定位预览", "点击玉兰"),
        ("不要点击玉兰", "点击预览", "不要点击玉兰"),
        ("点击它", "点击预览", "点击它"),
        ("玉兰", "点击预览", "玉兰"),
        ("点击玉兰然后等待", "点击预览", "点击玉兰然后等待"),
    ] {
        let options = [top.to_string(), second.to_string()];
        assert_eq!(choose(&options, &["预览"]), expected);
        assert_eq!(choose(&options, &[]), top);
    }
    assert!(apple_error("kAFAssistantErrorDomain", 1101).contains("连接失效"));
}
