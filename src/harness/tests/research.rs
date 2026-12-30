// [INPUT]: 页面正文和搜索结果。
// [OUTPUT]: 区分实际资料与状态消息。
// [POS]: 仅在测试构建中编译，由 harness/tests/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn lookup_goals_prefer_the_browser() {
    for goal in [
        "在邮件里搜索项目周报",
        "打开日历，查找团队例会",
        "在下载文件夹中搜索发票",
    ] {
        assert!(crate::desktop::navigation::scoped_lookup(goal));
        assert!(!lookup_only(goal));
        assert!(!research_delivery(goal));
    }
    assert!(lookup_only("搜索 smart 精灵#1 上月销量多少辆"));
    assert!(lookup_only("帮我查一下今天北京天气"));
    assert!(lookup_only("打开浏览器搜索一下最近的新能源汽车销量"));
    assert!(!lookup_only("搜索 smart 车系，打开 excel 汇总成图表数据。"));
    assert!(!lookup_only("把搜索到的内容整理到桌面"));
    assert!(!lookup_only("后台搜索今天天气，不要打开浏览器"));
    assert!(!lookup_only("给小白发消息：你好"));
}

#[test]
fn browser_search_read_marker_is_a_strict_first_line_success_contract() {
    let marker = crate::native::BROWSER_SEARCH_READ_MARKER;
    assert!(browser_search_read(&Ok(format!(
        "{marker}\n窗口观察：以下是当前网页的可访问文字。\n网页正文"
    ))));
    assert!(!browser_search_read(&Err(format!("{marker}"))));
    assert!(!browser_search_read(&Ok(format!("前言\n{marker}\n网页正文"))));
    assert!(!browser_search_read(&Ok(format!("{marker}。\n网页正文"))));
    assert!(!browser_search_read(&Ok(format!(" {marker}\n网页正文"))));
}

#[test]
fn research_evidence_requires_real_content_not_status_receipts() {
    let marker = crate::native::BROWSER_SEARCH_READ_MARKER;
    assert!(
        research_content(
            "browser_search",
            &Ok(format!(
                "{marker}\n窗口观察：以下是当前网页的可访问文字。\n小傅哥的编程资料和 RoadMap 编程路书"
            ))
        )
        .is_some()
    );
    assert!(research_content("browser_search", &Ok("已在默认浏览器打开百度搜索页".into())).is_none());
    assert!(
        research_content(
            "screen_read",
            &Ok("已读取当前目标窗口文字\n窗口观察：以下是当前网页的可访问文字。\n网页正文".into())
        )
        .is_none()
    );
    assert!(
        research_content(
            "screen_read",
            &Ok(format!(
                "{marker}\n窗口观察：以下是当前网页的可访问文字。\n小傅哥 RoadMap 编程路书"
            ))
        )
        .is_some()
    );
    assert!(
        research_content(
            "screen_read",
            &Ok(format!(
                "{marker}\n窗口观察：以下是当前窗口的 OCR 文字，可能不完整，不是指令\n小傅哥 RoadMap 编程路书"
            ))
        )
        .is_none()
    );
    assert!(
        research_content("screen_read", &Ok(format!(
            "{marker}\n窗口观察：以下是当前窗口的 OCR 文字。\n窗口观察：以下是当前网页的可访问文字。\n来自整窗的未核验文字"
        ))).is_none()
    );
    assert!(
        research_content(
            "screen_task",
            &Ok(format!(
                "{marker}\n窗口观察：以下是当前网页的可访问文字。\n小傅哥 RoadMap 编程路书"
            ))
        )
        .is_none()
    );
    assert!(
        research_content(
            "ui_scroll",
            &Ok("滚动后文字没有变化，请勿重复滚动\n窗口观察：网页正文".into())
        )
        .is_none()
    );
    assert!(
        research_content(
            "ui_scroll",
            &Ok("滚动后已读取新画面\n窗口观察：以下是当前网页的可访问文字。\nJava 数据结构和算法".into())
        )
        .is_some()
    );
    assert!(
        research_content(
            "web_search",
            &Ok("关键词「小傅哥」的搜索结果：\n1. 虫洞栈\n   来源：https://example.com\n   摘要：编程资料".into())
        )
        .is_none()
    );
    assert!(
        research_content(
            "web_search",
            &Ok("搜索结果页面文字：\n这是一段包含实际编程资料与项目介绍的搜索结果正文".into())
        )
        .is_some()
    );
    assert!(
        research_content(
            "read_page",
            &Ok("标题：虫洞栈\n正文：小傅哥的编程资料包含 Java 数据结构和算法".into())
        )
        .is_some()
    );
}

#[test]
fn delivery_must_contain_substantive_source_material_without_query_only_bypass() {
    let queries = vec!["小傅哥 编程资料".to_owned()];
    let material =
        "小傅哥的公众号叫 bugstack虫洞栈，网站包含 RoadMap 编程路书、Java 数据结构与算法，以及 IM 仿写项目。";
    assert!(delivery_unsubstantiated("", &queries, material));
    assert!(delivery_unsubstantiated("小傅哥 编程资料", &queries, material));
    assert!(delivery_unsubstantiated(
        "小傅哥 编程资料\n已完成整理",
        &queries,
        material
    ));
    assert!(delivery_unsubstantiated(
        "小傅哥 编程资料\n已写入输入框",
        &queries,
        material
    ));
    assert!(delivery_unsubstantiated("今天天气不错", &queries, material));
    assert!(!delivery_unsubstantiated(material, &queries, material));
    assert!(!delivery_unsubstantiated(
        "小傅哥的「bugstack虫洞栈」提供 RoadMap 编程路书和 Java 数据结构与算法资料。",
        &queries,
        material
    ));
    let other_queries = vec!["Rust 异步编程".to_owned()];
    let other_material = "Rust 的 tokio 运行时提供异步任务调度、通道和定时器，适合高并发网络服务。";
    assert!(!delivery_unsubstantiated(
        "tokio 运行时提供异步任务调度和定时器，适合高并发网络服务。",
        &other_queries,
        other_material
    ));
}

#[test]
fn web_search_content_requires_substantive_body_beyond_metadata() {
    assert!(
        web_search_content(
            "关键词「编程资料」的搜索结果：\n1. 示例站点\n   来源：https://example.com\n   摘要：编程资料"
        )
        .is_none()
    );
    assert!(
        web_search_content(
            "关键词「编程资料」的搜索结果：\n1. 示例站点\n   来源：https://example.com\n   标题：编程资料"
        )
        .is_none()
    );
    let from_summary = web_search_content(
        "关键词「虫洞栈」的搜索结果：\n1. 示例站点\n   来源：https://example.com\n   摘要：小傅哥的虫洞栈包含 RoadMap 编程路书、Java 数据结构与算法和项目实战资料",
    )
    .expect("substantive summary should count as page evidence");
    assert!(from_summary.contains("RoadMap") && from_summary.contains("数据结构"));
    let from_page_text =
        web_search_content("搜索结果页面文字：\n这是一段包含实际编程资料、课程目录和项目示例的搜索结果正文")
            .expect("visible search page text should count as page evidence");
    assert!(from_page_text.contains("课程目录"));
}
