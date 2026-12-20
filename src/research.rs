// Web research: turn "搜索 X 并整理到桌面" into real content.
// Search happens over plain HTTPS in the background; the summary is written by
// the configured model and saved as an ordinary editable desktop document.
use crate::document::Draft;
use crate::navigation::{DEFAULT_BROWSER, clause_cut, command_body, trim_query};
use crate::task::{Cancel, Op, Plan, Step};

#[derive(Debug, PartialEq)]
pub struct Intent {
    pub query: Option<String>,
    pub title: String,
}

const DIGEST_VERBS: [&str; 4] = ["整理", "总结", "汇总", "归纳"];
const DESKTOP_WORDS: [&str; 9] = [
    "桌面", "文档", "文本", "文件", "保存", "放到", "存到", "写入", "存在",
];
const SEARCH_VERBS: [&str; 4] = ["百度搜索", "搜索一下", "搜一下", "搜索"];
const PUT_WORDS: [&str; 8] = [
    "放到",
    "放在",
    "存到",
    "保存到",
    "整理到",
    "写入",
    "放到我",
    "存到我",
];
const FOLLOW_UP_WORDS: [&str; 7] = ["搜索", "搜到", "搜的", "查", "刚才", "内容", "资料"];

// Search is a planning task even when a local grammar could open its page.
// Preserve the complete utterance for the LLM, including delivery requirements.
pub fn needs_planning(goal: &str) -> bool {
    crate::navigation::baidu_request(command_body(goal)).is_some() || digest_intent(goal).is_some()
}

// Reject an unsplit tool argument and let the LLM correct it from the full
// request. Do not silently shorten legitimate queries containing punctuation.
pub fn validate_query(query: &str) -> Result<(), String> {
    let delivery = ["桌面", "文档", "文件", "Markdown", "markdown", "MD", "md"];
    let action = ["整理", "汇总", "保存", "放到", "放在", "写入", "存到"];
    if delivery.iter().any(|w| query.contains(w))
        && action.iter().any(|w| query.contains(w))
        && [
            "，",
            ",",
            "之后",
            "然后",
            "接着",
            "并把",
            "把结果",
            "把检索",
            "把搜索",
        ]
        .iter()
        .any(|w| query.contains(w))
    {
        return Err("搜索未执行：query 混入了后续操作。请从用户完整请求提取搜索主题，单独调用搜索工具；整理、保存和文件格式要求留到后续步骤执行。".into());
    }
    Ok(())
}

// Recognise a request whose goal is "search something, then put an organised
// summary on the desktop". A request without its own keyword is a follow-up
// to the last search and leaves query as None.
// Only a search verb at the start of a clause is a command; "你搜索到的"
// refers back to an earlier search instead of naming a new keyword.
fn command_query(s: &str) -> Option<String> {
    for verb in SEARCH_VERBS {
        let mut from = 0;
        while let Some(pos) = s[from..].find(verb) {
            let at = from + pos;
            let before = s[..at].trim_end();
            let starts_clause = before.is_empty()
                || before.ends_with([
                    '，', ',', '；', ';', '。', '！', '!', '呢', '吧', '啊', '后', '的',
                ])
                || [
                    "然后", "接着", "并且", "并", "再", "先", "使用", "用", "去", "来",
                ]
                .iter()
                .any(|w| before.ends_with(w));
            if starts_clause {
                let tail = &s[at + verb.len()..];
                let query = clause_cut(trim_query(tail));
                let query = query
                    .trim_end_matches(['。', '！', '!'])
                    .trim_end_matches("并")
                    .trim();
                if !query.is_empty()
                    && !query.starts_with(['怎', '如', '吗', '到', '的', '了', '过'])
                {
                    return Some(query.to_owned());
                }
            }
            from = at + verb.len();
        }
    }
    None
}

pub fn digest_intent(raw: &str) -> Option<Intent> {
    let s = command_body(raw);
    let wants_digest = DIGEST_VERBS.iter().any(|v| s.contains(v))
        || (SEARCH_VERBS.iter().any(|v| s.contains(v)) && PUT_WORDS.iter().any(|v| s.contains(v)));
    let wants_desktop = DESKTOP_WORDS.iter().any(|v| s.contains(v));
    if !wants_digest || !wants_desktop {
        return None;
    }
    let query = crate::navigation::baidu_request(s)
        .map(|(_, query)| query)
        .filter(|query| !query.is_empty())
        .map(str::to_owned)
        .or_else(|| command_query(s));
    if query.is_none() && !FOLLOW_UP_WORDS.iter().any(|w| s.contains(w)) {
        return None;
    }
    let title = query
        .as_deref()
        .map(|q| {
            let short: String = q.chars().take(18).collect();
            format!("{short}整理")
        })
        .unwrap_or_else(|| "搜索内容整理".into());
    Some(Intent { query, title })
}

// Extract the search keyword from an agent tool-call log line such as
// `browser_search {"query":"天气"}` so later turns can refer to it.
pub fn logged_query(detail: &str) -> Option<String> {
    let (tool, rest) = detail.split_once(' ')?;
    if !matches!(tool, "browser_search" | "web_search") {
        return None;
    }
    let rest = rest.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(rest)
        && let Some(query) = value["query"].as_str()
        && !query.is_empty()
    {
        return Some(query.to_owned());
    }
    let start = rest.find("\"query\":\"")? + "\"query\":\"".len();
    let tail = &rest[start..];
    let end = tail.find('"')?;
    let query = &tail[..end];
    (!query.is_empty()).then(|| query.to_owned())
}

pub fn plan_for(intent: &Intent) -> Result<Plan, String> {
    let query = intent.query.as_deref().ok_or("还没有可整理的搜索内容")?;
    Plan::from_steps(vec![
        Step {
            op: Op::Open,
            label: DEFAULT_BROWSER.into(),
            text: None,
        },
        Step {
            op: Op::Baidu,
            label: DEFAULT_BROWSER.into(),
            text: Some(query.into()),
        },
        Step {
            op: Op::Digest,
            label: intent.title.clone(),
            text: Some(query.into()),
        },
    ])
}

const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut tag = String::new();
    let mut in_tag = false;
    let mut skip = false;
    let mut closing = false;
    for c in html.chars() {
        if in_tag {
            if c == '>' {
                let name = tag.trim_start_matches('/').trim().to_ascii_lowercase();
                if closing || name.starts_with('/') {
                    if name.starts_with("script") || name.starts_with("style") {
                        skip = false;
                    }
                } else if name.starts_with("script") || name.starts_with("style") {
                    skip = true;
                }
                if !skip && !closing && !name.starts_with('/') {
                    out.push(' ');
                }
                in_tag = false;
                tag.clear();
                closing = false;
            } else {
                if c == '/' && tag.is_empty() {
                    closing = true;
                }
                tag.push(c);
            }
            continue;
        }
        if c == '<' {
            in_tag = true;
            closing = false;
            continue;
        }
        if !skip {
            out.push(c);
        }
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&ensp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#x2F;", "/");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr<'a>(block: &'a str, key: &str) -> Option<&'a str> {
    let start = block.find(key)? + key.len();
    let rest = &block[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = s.find(open)? + open.len();
    let rest = &s[start..];
    let end = rest.find(close)?;
    Some(&rest[..end])
}

// Extract titles and snippets from a Bing result page without external crates.
pub fn parse_results(html: &str) -> Vec<(String, String, String)> {
    let mut results = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("class=\"b_algo\"") {
        rest = &rest[i + 13..];
        let mut end = rest.len().min(7000);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let block = &rest[..end];
        let Some(anchor) = between(block, "<h2", "</h2>") else {
            continue;
        };
        let anchor = anchor
            .split_once('>')
            .map(|(_, rest)| rest)
            .unwrap_or(anchor);
        let Some(url) = attr(anchor, "href=\"") else {
            continue;
        };
        let title = strip_tags(anchor);
        let snippet = between(block, "<p", "</p>")
            .map(|s| s.split_once('>').map(|(_, rest)| rest).unwrap_or(s))
            .map(strip_tags)
            .unwrap_or_default();
        if !title.is_empty() && url.starts_with("http") {
            results.push((title.clone(), url.to_owned(), snippet));
        }
        if results.len() >= 6 {
            break;
        }
    }
    results
}

pub fn format_results(results: &[(String, String, String)]) -> String {
    let mut out = String::new();
    for (i, (title, url, snippet)) in results.iter().enumerate() {
        let bounded: String = snippet.chars().take(320).collect();
        out.push_str(&format!(
            "{}. {}\n   来源：{url}\n   摘要：{bounded}\n",
            i + 1,
            title
        ));
    }
    out
}

async fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(UA)
        .timeout(std::time::Duration::from_secs(15))
        .connect_timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|_| "无法建立网络连接".to_string())
}

fn relevant(results: &[(String, String, String)], query: &str) -> bool {
    if results.is_empty() {
        return false;
    }
    // Chinese queries have no spaces; check two-character windows against the
    // titles and snippets so obviously unrelated engine padding is detected.
    let tokens: Vec<String> = query
        .split(|c: char| c.is_whitespace() || "，,。.！!？?、".contains(c))
        .filter(|t| t.chars().count() >= 2)
        .map(str::to_owned)
        .collect();
    let chars: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    let windows: Vec<String> = chars
        .windows(2)
        .filter(|w| w.iter().all(|c| c.is_alphanumeric()))
        .map(|w| w.iter().collect())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    results.iter().any(|(title, _, snippet)| {
        let hay = format!("{title} {snippet}");
        tokens.iter().any(|t| hay.contains(t.as_str()))
            || windows.iter().any(|w| hay.contains(w.as_str()))
    })
}

async fn fetch_text(client: &reqwest::Client, url: reqwest::Url) -> Result<String, String> {
    let res = client
        .get(url)
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .send()
        .await
        .map_err(|_| "联网搜索失败，请检查网络连接".to_string())?;
    if !res.status().is_success() {
        return Err(format!(
            "搜索服务暂时不可用 · HTTP {}",
            res.status().as_u16()
        ));
    }
    res.text().await.map_err(|_| "搜索响应不完整".to_string())
}

// 360 search uses a different markup; read the real URL from data-mdurl so
// redirector links never reach read_page.
pub fn parse_so_results(html: &str) -> Vec<(String, String, String)> {
    let mut results = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("class=\"res-list") {
        rest = &rest[i + 14..];
        let mut end = rest.len().min(9000);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let block = &rest[..end];
        let Some(h3) = between(block, "<h3", "</h3>") else {
            continue;
        };
        let title = strip_tags(h3.split_once('>').map(|(_, r)| r).unwrap_or(h3));
        let Some(anchor) = between(h3, "<a", ">").map(|a| format!("<a{a}>")) else {
            continue;
        };
        let url = attr(&anchor, "data-mdurl=\"")
            .or_else(|| attr(&anchor, "href=\""))
            .unwrap_or_default()
            .to_owned();
        let snippet = between(block, "class=\"res-desc", "</p>")
            .map(|s| s.split_once('>').map(|(_, r)| r).unwrap_or(s))
            .map(strip_tags)
            .unwrap_or_default();
        if !title.is_empty() && (url.starts_with("http")) {
            results.push((title, url, snippet));
        }
        if results.len() >= 6 {
            break;
        }
    }
    results
}

async fn bing_search(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<(String, String, String)>, String> {
    // The cn.bing.com endpoint degrades to off-topic results for some Chinese
    // queries; the international host with zh-CN market keeps real hits.
    let url = reqwest::Url::parse_with_params(
        "https://www.bing.com/search",
        &[("q", query), ("setmkt", "zh-CN"), ("setlang", "zh-Hans")],
    )
    .map_err(|_| "搜索词无效".to_string())?;
    let body = fetch_text(client, url).await?;
    Ok(parse_results(&body))
}

async fn so_search(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<(String, String, String)>, String> {
    let url = reqwest::Url::parse_with_params("https://www.so.com/s", &[("q", query)])
        .map_err(|_| "搜索词无效".to_string())?;
    let body = fetch_text(client, url).await?;
    Ok(parse_so_results(&body))
}

pub async fn search(query: &str) -> Result<String, String> {
    let client = http().await?;
    let mut results = bing_search(&client, query).await.unwrap_or_default();
    if !relevant(&results, query) {
        // Try the second engine before handing back unrelated hits.
        if let Ok(alt) = so_search(&client, query).await
            && (relevant(&alt, query) || results.is_empty())
        {
            results = alt;
        }
    }
    if results.is_empty() {
        // Last resort: raw text from the Bing page, bounded.
        let url = reqwest::Url::parse_with_params(
            "https://www.bing.com/search",
            &[("q", query), ("setmkt", "zh-CN")],
        )
        .map_err(|_| "搜索词无效".to_string())?;
        let body = fetch_text(&client, url).await?;
        let text: String = strip_tags(&body).chars().take(1500).collect();
        if text.trim().chars().count() < 30 {
            return Err("搜索没有返回可整理的内容，请换个说法再试".into());
        }
        return Ok(format!("搜索结果页面文字：\n{text}"));
    }
    let suspicious = !relevant(&results, query);
    // Enrich the first result with the page body when it is readable.
    if let Some((_, url, _)) = results.first().cloned()
        && let Ok(page) = read_page(&url).await
    {
        results
            .first_mut()
            .unwrap()
            .2
            .push_str(&format!(" 详情：{page}"));
    }
    let mut out = format_results(&results);
    if suspicious {
        out.push_str("（注意：以上结果与搜索词关联很弱，可能是同音字或口语叫法导致的。请修正关键词或加上领域词后重新 web_search，不要根据无关结果写文档。）\n");
    }
    Ok(out)
}

pub async fn read_page(url: &str) -> Result<String, String> {
    let client = http().await?;
    let res = client
        .get(url)
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .send()
        .await
        .map_err(|_| "页面读取失败".to_string())?;
    let status = res.status().as_u16();
    if !res.status().is_success() {
        return Err(format!(
            "页面不可用（HTTP {status}），请换搜索结果中的其他链接或该站首页"
        ));
    }
    let body = res.text().await.map_err(|_| "页面不完整".to_string())?;
    if body.len() > 1_500_000 {
        return Err("页面过大".into());
    }
    let title = body
        .find("<title")
        .and_then(|i| body[i..].find('>').map(|j| i + j + 1))
        .and_then(|start| {
            body[start..]
                .find("</title>")
                .map(|end| strip_tags(&body[start..start + end]))
        })
        .filter(|t| !t.is_empty());
    let text = strip_tags(&body);
    let text: String = text.chars().take(1800).collect();
    if text.chars().count() < 40 {
        return Err("页面正文过少".into());
    }
    Ok(match title {
        Some(title) => format!("标题：{title}\n正文：{text}"),
        None => text,
    })
}

pub async fn digest(
    profile: &crate::connection::Profile,
    query: &str,
    instruction: &str,
    cancel: &Cancel,
) -> Result<Draft, String> {
    cancel.check()?;
    let material = search(query).await?;
    cancel.check()?;
    profile.summarize(query, instruction, &material).await
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(
            validate_query("技术U主小富歌的编程项目课程之后呢，整理一下，放到我的电脑桌面")
                .is_err()
        );
        assert!(validate_query("技术U主小富歌的编程项目课程").is_ok());
        assert!(validate_query("Rust，Java 对比").is_ok());
        assert!(validate_query("如何把 Markdown 文件保存到桌面").is_ok());
    }

    #[test]
    fn compound_search_then_digest_parses() {
        let i = digest_intent(
            "打开电脑浏览器，搜索一下今天的天气之后呢，把内容整理以后放到我的电脑桌面",
        )
        .unwrap();
        assert_eq!(i.query.as_deref(), Some("今天的天气"));
        let p = plan_for(&i).unwrap();
        assert_eq!(
            p.summary(),
            "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的天气」 → 整理搜索结果并保存到桌面「今天的天气整理」"
        );
    }

    #[test]
    fn tool_log_records_last_search_query() {
        assert_eq!(
            logged_query("browser_search {\"query\":\"天气\"}"),
            Some("天气".into())
        );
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
        assert!(crate::navigation::continues(first, second));
        let merged = format!("{first}{second}");
        let i = digest_intent(&merged).unwrap_or_else(|| panic!("{merged}"));
        assert_eq!(i.query.as_deref(), Some("小福哥的资料"));
        let p = plan_for(&i).unwrap();
        assert_eq!(p.last().op, Op::Digest);
        // A desktop folder question stays ordinary; searching here is not a digest.
        assert!(digest_intent("在桌面搜索文件").is_none());
        // A complete utterance is not glued onto an earlier one.
        assert!(!crate::navigation::continues(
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
        let text = crate::model::block_on(search("今天的天气")).unwrap();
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
}
