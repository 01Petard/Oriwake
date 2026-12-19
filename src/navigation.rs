// Routing is deliberately local: application names and literal visual queries stay on the Mac.
#[derive(Debug, PartialEq)]
pub enum Route<'a> {
    Sequence,
    Mark(&'a str),
    Find(&'a str),
    Other,
}
pub fn route(raw: &str) -> Route<'_> {
    let clean = raw.trim().trim_end_matches(['。', '！', '？', '?']);
    let s = ["请帮我", "帮我", "请"]
        .iter()
        .find_map(|p| clean.strip_prefix(p))
        .unwrap_or(clean)
        .trim();
    if ["打开", "启动"].iter().any(|v| s.starts_with(v)) {
        // Keep questions out of the local execution path. Don't trim a question
        // mark into an imperative.
        if raw.trim().ends_with(['？', '?', '吗', '么', '呢'])
            || s.contains("怎么")
            || s.contains("如何")
        {
            return Route::Other;
        }
        return Route::Sequence;
    }
    if (s != clean && s.starts_with("点击"))
        || s.starts_with("切换到")
        || ((s.contains(['，', ',', '；', ';']) || s.contains("然后") || s.contains("接着"))
            && [
                "标注",
                "圈出",
                "指给我看",
                "定位",
                "找到",
                "点击",
                "等待",
                "勾选",
                "取消勾选",
            ]
            .iter()
            .any(|prefix| s.starts_with(prefix)))
    {
        return Route::Sequence;
    }
    if let Some(label) = ["标注", "圈出", "指给我看"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
    {
        return Route::Mark(label.trim());
    }
    if let Some(label) = ["在哪里", "在哪儿", "在哪"]
        .iter()
        .find_map(|p| s.strip_suffix(p))
    {
        let Some(label) = label.trim().strip_suffix("按钮").map(str::trim) else {
            return Route::Other;
        };
        if !label.is_empty() {
            return Route::Find(label);
        }
    }
    if let Some(label) = s.strip_prefix("找到").or_else(|| s.strip_prefix("定位"))
        && !s.contains(['，', ',', ';', '；'])
        && !s.contains("然后")
        && !s.contains("接着")
    {
        return Route::Find(label.trim());
    }
    Route::Other
}
// Match full names. Never interpret user input as a path, a URL, or shell syntax.
pub fn app_key(name: &str) -> String {
    let mut key: String = name
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if key.ends_with(".app") {
        key.truncate(key.len() - 4)
    }
    key
}
pub fn app_query(name: &str) -> Option<String> {
    if name.contains(['/', ':', '\\', '?', '？', ';', '|', '&', '$', '\u{60}'])
        || name.chars().any(char::is_control)
    {
        return None;
    }
    let key = app_key(name);
    match key.as_str() {
        "" | "." | ".." => None,
        "瓦力" | "瓦力接口" | "瓦力api" => Some("waliapi".into()),
        "计算器" => Some("calculator".into()),
        "备忘录" => Some("notes".into()),
        "日历" => Some("calendar".into()),
        "系统设置" => Some("systemsettings".into()),
        _ => Some(key),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_only() {
        assert_eq!(route("帮我点击预览"), Route::Sequence);
        assert_eq!(route("帮我圈出 保存。"), Route::Mark("保存"));
        assert_eq!(route("切换到 Safari，然后定位 下载"), Route::Sequence);
        assert_eq!(route("请问切换到 Safari 是什么？"), Route::Other);
    }
    #[test]
    fn app_names_only() {
        for n in ["WaLi API", "WaLiAPI.app", "waliapi", "瓦力接口"] {
            assert_eq!(app_query(n).as_deref(), Some("waliapi"));
        }
        for n in [
            "../../a",
            "https://example.org",
            "file:foo",
            "a | b",
            "a;b",
            "",
        ] {
            assert!(app_query(n).is_none());
        }
    }
    #[test]
    fn launch_intent() {
        for phrase in [
            "打开 waliapi",
            "帮我打开 WaLi API",
            "请启动计算器。",
            "打开瓦力，然后定位设置",
        ] {
            assert_eq!(route(phrase), Route::Sequence);
        }
        for phrase in [
            "不要打开 WaLiAPI",
            "怎么打开 WaLiAPI",
            "打开 WaLiAPI？",
            "打开计算器吗",
        ] {
            assert_eq!(route(phrase), Route::Other);
        }
    }
    #[test]
    fn ask_for_guide() {
        assert_eq!(route("预览按钮在哪儿？"), Route::Find("预览"));
        assert_eq!(route("不要点击预览"), Route::Other);
        assert_eq!(route("定位 A，然后点击 B"), Route::Sequence);
    }
}
