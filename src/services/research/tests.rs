// [INPUT]: research.rs的公开与内部接口。
// [OUTPUT]: 验证检索及后续内容转换。
// [POS]: 仅在测试构建中编译，由 services/research.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[test]
fn mixed_search_requests_keep_the_remaining_desktop_actions() {
    for goal in [
        "打开浏览器搜索今天是多少度，切换到日历",
        "打开Chrome搜索天气，告诉我，再打开计算器",
    ] {
        assert!(search_answer(goal).is_none(), "{goal}");
        let (_, query) = crate::desktop::navigation::baidu_request(goal).unwrap();
        assert!(!query.contains("切换") && !query.contains("打开计算器"));
    }
}

#[test]
fn save_follow_up_reuses_the_completed_search_answer() {
    let goal = "把资料保存到我的电脑桌面，新的 md";
    let body = "## 已查到的资料\n\n- 一条结论\n- [来源](https://example.test/)";
    let previous = (
        "打开电脑浏览器，搜索小傅哥。".into(),
        format!(
            "{}{}",
            crate::desktop::outcome::TaskOutcome::Completed.record_prefix(),
            body
        ),
    );
    let draft = previous_search_markdown(goal, &previous).unwrap();
    assert_eq!(draft.content, body);
    assert_eq!(draft.ext, "md");
    let plan = Plan::document(draft).unwrap();
    assert_eq!(plan.last().op, Op::Document);
    assert_eq!(plan.last().label, "小傅哥资料.md");
    assert!(previous_search_markdown("再查一下其他来源，把资料保存到桌面，新的 md", &previous).is_none());
    assert!(
        previous_search_markdown(
            goal,
            &(previous.0, "[桌面任务] 计划：搜索；结果：已向浏览器提交百度搜索".into())
        )
        .is_none()
    );
}

#[test]
fn send_to_excel_follow_up_converts_the_previous_search_result() {
    // 用户原话（曾被拒后反问路径）：指代上一轮搜索结果 + 口语动词「发到」。
    let goal = "把这个天气的信息给我发到本地的 Excel 里。";
    assert_eq!(conversion_tool(goal), Some(crate::documents::workbook::TABLE_TOOL));
    assert_eq!(
        conversion_tool("把这个放到 Excel 里"),
        Some(crate::documents::workbook::TABLE_TOOL)
    );
    // 自带搜索请求的首次交付不走追问复用，仍按「先搜再建表」执行。
    assert_eq!(conversion_tool("打开浏览器搜索小傅哥的信息，发到 Excel 里"), None);
    assert_eq!(conversion_tool("这个信息怎么发到 Excel？"), None);
}

#[test]
fn spoken_search_delivery_uses_planner_and_rejects_unsplit_queries() {
    let goal = "打开百度搜索技术U主小富歌的编程项目课程之后呢，整理一下，放到我的电脑桌面";
    assert!(needs_planning(goal));
    assert!(needs_planning("打开百度搜索 Rust"));
    assert!(needs_planning("搜索一下今天的天气"));
    assert!(!needs_planning("打开计算器"));
    assert!(!needs_planning("在 搜索框 输入 测试文字"));
    let intent = digest_intent(goal).unwrap();
    assert_eq!(intent.query.as_deref(), Some("技术U主小富歌的编程项目课程"));
    assert!(validate_query("技术U主小富歌的编程项目课程之后呢，整理一下，放到我的电脑桌面").is_err());
    assert!(validate_query("技术U主小富歌的编程项目课程").is_ok());
    assert!(validate_query("Rust，Java 对比").is_ok());
    assert!(validate_query("如何把 Markdown 文件保存到桌面").is_ok());
}

#[test]
fn compound_search_then_digest_parses() {
    let i = digest_intent("打开电脑浏览器，搜索一下今天的天气之后呢，把内容整理以后放到我的电脑桌面").unwrap();
    assert_eq!(i.query.as_deref(), Some("今天的天气"));
    let p = plan_for(&i).unwrap();
    assert_eq!(
        p.summary(),
        "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的天气」 → 整理搜索结果并保存到桌面「今天的天气整理」"
    );
}

#[test]
fn tool_log_records_last_search_query() {
    assert_eq!(logged_query("browser_search {\"query\":\"天气\"}"), Some("天气".into()));
    assert_eq!(
        logged_query("web_search {\"query\":\"今天天气 天气预报\"}"),
        Some("今天天气 天气预报".into())
    );
    assert_eq!(logged_query("open_app {\"name\":\"Safari\"}"), None);
    assert_eq!(logged_query("web_search {\"query\":\"被截断…"), None);
}

#[test]
fn split_voice_sentence_merges_and_parses() {
    let first = "打开我的电脑浏览器之后呢，使用百度搜索一下小福哥的资料把下";
    let second = "的内容呢放到嗯我的桌面";
    assert!(crate::desktop::navigation::continues(first, second));
    let merged = format!("{first}{second}");
    let i = digest_intent(&merged).unwrap_or_else(|| panic!("{merged}"));
    assert_eq!(i.query.as_deref(), Some("小福哥的资料"));
    let p = plan_for(&i).unwrap();
    assert_eq!(p.last().op, Op::Digest);
    // A desktop folder question stays ordinary; searching here is not a digest.
    assert!(digest_intent("在桌面搜索文件").is_none());
    // A complete utterance is not glued onto an earlier one.
    assert!(!crate::desktop::navigation::continues(
        "打开计算器",
        "帮我写一首关于秋天的诗"
    ));
}

#[test]
fn follow_up_digest_has_no_query() {
    for s in [
        "把你搜索到的这个内容整理一下，放到我的电脑桌面",
        "把刚才搜索到的内容整理一下放到桌面",
        "整理一下刚才搜到的内容，存到电脑桌面",
    ] {
        let i = digest_intent(s).unwrap_or_else(|| panic!("{s}"));
        assert!(i.query.is_none(), "{s}");
    }
    assert!(digest_intent("把桌面整理一下").is_none());
    assert!(digest_intent("在桌面新建一个文件").is_none());
}

#[test]
#[ignore = "requires network access"]
fn live_search_returns_material() {
    let text = crate::services::model::block_on(search("今天的天气")).unwrap();
    assert!(text.chars().count() > 60, "{text}");
    println!("{}", text.chars().take(300).collect::<String>());
}

#[test]
fn parses_360_blocks_and_detects_irrelevant_results() {
    let html = r##"<li class="res-list" data-result-type="normal"><h3 class="res-title "><a href="https://www.so.com/link?m=x" data-mdurl="https://bugstack.cn/md/about/me/about-me.html" target="_blank"><em>小傅哥</em> bugstack 虫洞栈</a></h3><p class="res-desc"><span>小傅哥 bugstack 虫洞栈，博客</span></p></li>"##;
    let r = parse_so_results(html);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].0, "小傅哥 bugstack 虫洞栈");
    assert_eq!(r[0].1, "https://bugstack.cn/md/about/me/about-me.html");
    assert!(r[0].2.contains("虫洞栈"));
    let junk = vec![(
        "小红书".into(),
        "https://www.xiaohongshu.com/".into(),
        "生活方式平台".into(),
    )];
    assert!(!relevant(&junk, "小傅哥 bugstack 博客"));
    assert!(relevant(&r, "小傅哥 bugstack"));
}

#[test]
fn parses_bing_blocks() {
    let html = r##"<ol><li class="b_algo"><h2><a href="https://example.com/a">今天的天气 &amp; 预报</a></h2><div class="b_caption"><p>北京今天晴，气温 3 度。</p></div></li><li class="b_algo"><h2><a href="https://example.com/b">第二结果</a></h2><p>明天多云。</p></li></ol>"##;
    let r = parse_results(html);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].0, "今天的天气 & 预报");
    assert_eq!(r[0].1, "https://example.com/a");
    assert!(r[0].2.contains("北京今天晴"));
    assert_eq!(r[1].0, "第二结果");
    let text = format_results(&r);
    assert!(text.contains("1. 今天的天气 & 预报") && text.contains("摘要：明天多云"));
}
