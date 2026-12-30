// [INPUT]: navigation.rs的公开与内部接口。
// [OUTPUT]: 验证解析启动目标并排序应用。
// [POS]: 仅在测试构建中编译，由 desktop/navigation.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[test]
fn named_input_splits_at_the_verb_not_the_compound() {
    // 输入框/输入法 inside the field name must not leak into the text.
    assert_eq!(
        named_input("在备注输入框中输入 WALI-FOCUS-2026"),
        Some(("备注", " WALI-FOCUS-2026"))
    );
    assert_eq!(named_input("在备注输入框输入WALI"), Some(("备注", "WALI")));
    assert_eq!(named_input("在 搜索框 输入 你好"), Some(("搜索框", " 你好")));
    assert_eq!(named_input("在搜索框中输入你好"), Some(("搜索框", "你好")));
    // 输入法 inside the text stays data.
    assert_eq!(
        named_input("在搜索框输入苹果输入法很好用"),
        Some(("搜索框", "苹果输入法很好用"))
    );
    assert_eq!(named_input("定位 搜索框，然后输入 你好"), None);
}

#[test]
fn baidu_query_remains_data() {
    let query = "天气 & next=https://example.com/#";
    let url = baidu_url(query);
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("www.baidu.com"));
    assert_eq!(url.path(), "/s");
    assert_eq!(url.query_pairs().collect::<Vec<_>>(), [("wd".into(), query.into())]);
    assert!(url.fragment().is_none());
    assert_eq!(baidu_url("").as_str(), "https://www.baidu.com/");
    assert_eq!(route("打开谷歌浏览器使用百度搜索吗？"), Route::Other);
}

#[test]
fn common_localized_apps_resolve_to_stable_bundles() {
    assert_eq!(app_query("预览").as_deref(), Some("com.apple.preview"));
    assert_eq!(app_query("Preview").as_deref(), Some("com.apple.preview"));
    assert_eq!(app_query("VS Code").as_deref(), Some("com.microsoft.vscode"));
    assert_eq!(app_query("终端").as_deref(), Some("com.apple.terminal"));
    assert_eq!(app_query("Codex").as_deref(), Some("com.openai.codex"));
    assert_eq!(app_query("ChatGPT").as_deref(), Some("com.openai.codex"));
    assert!(rank_app("com.openai.codex", "com.openai.codex", &[]).is_some());
}

#[test]
fn generic_search_verbs_stay_commands() {
    assert_eq!(
        baidu_request("打开一下我的浏览器，搜索一下小富歌技术博客"),
        Some((DEFAULT_BROWSER, "小富歌技术博客"))
    );
    assert_eq!(baidu_request("搜一下天气"), Some(("浏览器", "天气")));
    assert_eq!(baidu_request("打开百度浏览器"), Some(("浏览器", "")));
    assert_eq!(baidu_request("打开百度浏览器吧"), Some(("浏览器", "")));
    assert_eq!(baidu_request("打开百度浏览器搜索天气"), Some(("浏览器", "天气")));
    assert_eq!(
        baidu_request("打开百度搜索技术up主小付哥，把检索结果整理到桌面"),
        Some(("浏览器", "技术up主小付哥"))
    );
    assert_eq!(route("打开百度浏览器"), Route::Sequence);
    assert_eq!(baidu_request("搜索一下"), None);
    assert_eq!(baidu_request("搜索一下怎么打开浏览器"), None);
    assert_eq!(baidu_request("搜索是怎么用的"), None);
    for phrase in ["打开一下我的电脑浏览器", "打开电脑上的浏览器", "打开一下浏览器吧"] {
        assert_eq!(route(phrase), Route::Sequence, "{phrase}");
    }
    assert_eq!(app_label("一下我的电脑浏览器"), DEFAULT_BROWSER);
    assert_eq!(app_query("电脑浏览器").as_deref(), Some(DEFAULT_BROWSER));
    assert_ne!(app_label("我的电脑"), DEFAULT_BROWSER);
    assert_eq!(
        baidu_request("打开一下我的电脑浏览器，搜索一下天气"),
        Some((DEFAULT_BROWSER, "天气"))
    );
    assert_eq!(
        route("你好，打开一下我的浏览器，搜索一下小富歌技术博客"),
        Route::Sequence
    );
}

#[test]
fn spoken_finder_alias_only_changes_the_application() {
    assert_eq!(
        spoken_app_name("请打开仿打，然后在搜索框输入仿打"),
        "请打开访达，然后在搜索框输入仿打"
    );
    for raw in ["不要打开仿打", "打开仿打软件", "在搜索框输入打开仿打"] {
        assert_eq!(spoken_app_name(raw), raw);
    }
    assert_eq!(app_query("访达").as_deref(), Some("com.apple.finder"));
}
#[test]
fn local_only() {
    assert_eq!(route("帮我点击预览"), Route::Sequence);
    assert_eq!(route("帮我圈出 保存。"), Route::Mark("保存"));
    assert_eq!(route("切换到 Safari，然后定位 下载"), Route::Sequence);
    assert_eq!(route("请问切换到 Safari 是什么？"), Route::Other);
}
#[test]
fn app_names_only() {
    for n in [
        "WaLi API",
        "WaLiAPI.app",
        "waliapi",
        "瓦力接口",
        "瓦砾一片",
        "瓦力艾皮艾",
    ] {
        assert_eq!(app_query(n).as_deref(), Some("waliapi"));
    }
    for n in ["../../a", "https://example.org", "file:foo", "a | b", "a;b", ""] {
        assert!(app_query(n).is_none());
    }
}
#[test]
fn spoken_names_resolve_to_a_single_application() {
    for name in ["Google 浏览器", "Google浏览器", "谷歌浏览器", "Chrome", "Google Chrome"] {
        let query = app_query(name).unwrap();
        assert_eq!(
            rank_app(&query, "com.google.Chrome", &["Google Chrome"]),
            Some(AppRank::Bundle)
        );
        assert_eq!(rank_app(&query, "example.other", &["Google 浏览器"]), None);
        let phrase = format!("打开{name}使用百度搜索 Rust");
        assert_eq!(baidu_request(&phrase), Some(("Google Chrome", "Rust")));
    }
    let query = app_query("Visual Studio").unwrap();
    let code = rank_app(&query, "com.microsoft.VSCode", &["Visual Studio Code"]).unwrap();
    assert_eq!(select_app(vec![(code, "Code")]), Ok(Some("Code")));
    assert!(select_app(vec![(code, "Code"), (code, "Code Insiders")]).is_err());
    assert_eq!(
        select_app(vec![(code, "Code"), (AppRank::Exact, "Visual Studio")]),
        Ok(Some("Visual Studio"))
    );
    assert_eq!(rank_app("v", "", &["Visual Studio Code"]), None);
    assert_eq!(
        rank_app("excel", "com.microsoft.Excel", &["Microsoft Excel"]),
        Some(AppRank::Product)
    );
    assert_eq!(
        rank_app("微信", "com.tencent.xinWeChat", &["WeChat", "微信"]),
        Some(AppRank::Exact)
    );
    // "微信" must not degrade into a substring hit on 企业微信 / 微信读书.
    assert_eq!(rank_app("微信", "com.tencent.workwechat", &["企业微信"]), None);
    assert_eq!(rank_app("微信", "", &["微信读书"]), None);
    assert_eq!(rank_app("音乐", "", &["Apple 音乐"]), Some(AppRank::Contains));
    assert_eq!(rank_app("音乐", "", &["Apple 音乐器"]), None);
    // A prefix match always wins over a loose contained match.
    assert_eq!(
        select_app(vec![
            (AppRank::Contains, "Microsoft Excel"),
            (AppRank::Prefix, "Excel Viewer")
        ]),
        Ok(Some("Excel Viewer"))
    );
}
#[test]
fn local_product_names() {
    for (command, name) in [
        ("打开电脑上的 excel", "excel"),
        ("打开我电脑上的 Excel 软件", "Excel"),
        ("打开一个新的 Word", "Word"),
        ("打开我的电脑上的 PowerPoint", "PowerPoint"),
        ("启动本机上的 WebStorm", "WebStorm"),
    ] {
        let plan = crate::task::Plan::local(command).unwrap();
        assert_eq!(plan.single_open(), Some(name));
    }
    assert_eq!(app_label("我的世界"), "我的世界");
    let product = rank_app("studio", "org.example.Studio", &["Example Studio"]).unwrap();
    let viewer = rank_app("studio", "org.viewer", &["Studio Viewer"]).unwrap();
    assert!(product > viewer);
}
#[test]
fn launch_intent() {
    for phrase in [
        "打开 waliapi",
        "你好打开瓦砾一片",
        "你好，请帮我启动 WaLi API。",
        "帮我打开 WaLi API",
        "请启动计算器。",
        "打开瓦力，然后定位设置",
    ] {
        assert_eq!(route(phrase), Route::Sequence);
    }
    for phrase in ["不要打开 WaLiAPI", "怎么打开 WaLiAPI", "打开 WaLiAPI？", "打开计算器吗"] {
        assert_eq!(route(phrase), Route::Other);
    }
}
#[test]
fn ask_for_guide() {
    assert_eq!(route("预览按钮在哪儿？"), Route::Find("预览"));
    assert_eq!(route("不要点击预览"), Route::Other);
    assert_eq!(route("定位 A，然后点击 B"), Route::Sequence);
}
