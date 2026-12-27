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

// 生产输入路径已改为模型路由（harness/runtime）；这组只读问答通道判定仅由
// 验收夹具与测试构造/匹配。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BrowserAnswer {
    Search {
        browser: &'static str,
        query: String,
    },
    ReadCurrent {
        browser: &'static str,
        query: String,
    },
}

#[cfg(test)]
const ANSWER_VERBS: [&str; 5] = ["告诉我", "回答我", "报给我", "读给我听", "跟我说"];

#[cfg(test)]
pub(crate) fn search_answer(goal: &str) -> Option<BrowserAnswer> {
    let (browser, query) = crate::navigation::baidu_request(command_body(goal))?;
    if query.is_empty() || digest_intent(goal).is_some() {
        return None;
    }
    let (_, tail) = goal.rsplit_once(query)?;
    // A read-only answer lane cannot perform a second desktop operation.
    if ["切换", "切到", "切回", "点击", "点开", "打开", "保存", "写入", "填写", "输入",
        "复制", "发送", "下载", "创建", "新建", "关闭", "滚动", "整理", "生成", "移动"]
        .iter().any(|verb| tail.contains(verb))
    {
        return None;
    }
    // A plain search is a request for usable results. Only an explicit
    // navigation-only request should stop at the browser receipt.
    let plain_search = !["做成", "转成", "整理成", "写成", "制作成"].iter().any(|v| query.contains(v)) && tail.trim_matches(|c: char| c.is_whitespace() || "，,。！!吧啊呢".contains(c)).is_empty();
    let wants_answer = plain_search || ANSWER_VERBS.iter().any(|verb| tail.contains(verb))
        || ["多少度", "几度", "是多少", "是什么"]
            .iter()
            .any(|question| query.contains(question));
    wants_answer.then(|| BrowserAnswer::Search {
        browser: if browser == "浏览器" {
            DEFAULT_BROWSER
        } else {
            browser
        },
        query: query.to_owned(),
    })
}

#[cfg(test)]
fn follow_up_subject(goal: &str) -> Option<&str> {
    let goal = command_body(goal).trim_end_matches(['。', '！', '？', '!', '?']);
    if matches!(
        goal,
        "多少度" | "具体多少度" | "几度" | "温度是多少" | "具体是什么温度"
    ) {
        return Some("温度");
    }
    Some(
        ANSWER_VERBS
            .iter()
            .find_map(|verb| goal.strip_suffix(verb))?
            .trim_start_matches('把')
            .trim()
            .trim_end_matches("信息")
            .trim_end_matches("数据"),
    )
}

#[cfg(test)]
pub(crate) fn search_answer_follow_up(
    goal: &str,
    recent: &[(String, String)],
) -> Option<BrowserAnswer> {
    let subject = follow_up_subject(goal)?;
    let (previous, outcome) = recent.iter().rev().find(|(turn, _)| {
        follow_up_subject(turn).is_none()
            || crate::navigation::baidu_request(command_body(turn)).is_some()
    })?;
    let (browser, query) = crate::navigation::baidu_request(command_body(previous))?;
    let related = ["", "结果", "搜索结果", "刚才的结果", "刚才的搜索结果", "它"].contains(&subject)
        || query.contains(subject)
        || (subject == "温度" && query.contains("天气"));
    // A canceled task does not establish which page is on screen.
    (related && !query.is_empty() && !outcome.contains("已中断") && !outcome.contains("未完成"))
        .then(|| BrowserAnswer::ReadCurrent {
            browser: if browser == "浏览器" {
                DEFAULT_BROWSER
            } else {
                browser
            },
            query: query.into(),
        })
}

// Bounded browser evidence is kept in the live session only. A restored
// chat can still use the completed answer, never a dispatch receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SearchMaterial {
    pub query: String,
    pub body: String,
}

pub(crate) fn conversion_tool(goal: &str) -> Option<&'static str> {
    let compact = command_body(goal).to_ascii_lowercase().replace(char::is_whitespace, "");
    if crate::navigation::baidu_request(command_body(goal)).is_some() { return None; }
    let has = |words: &[&str]| words.iter().any(|word| compact.contains(word));
    if has(&["重新搜", "重新查", "再搜", "补充搜索", "联网", "更新资料", "最新", "读取文件", "本地文件", "已有", "现有", "修改", "追加", "覆盖", "插入", "别", "不要", "不用", "怎么", "如何", "教我", "?", "？"])
        || !has(&["搜索结果", "检索结果", "刚才查到", "刚才搜到", "刚才的资料", "上面的资料", "这些资料", "这个结果", "这些内容", "刚才的内容", "上面的内容", "上面这些", "上一轮", "这份资料", "刚才的结果", "查询结果",
            // 「把这个天气的信息发到 Excel 里」：指代上一轮结果的自然说法。
            "的信息", "的资料", "的内容", "这条信息", "这些信息"])
            && !["把资料", "把结果", "把它", "把这个", "把这条", "把这些", "整理成", "整理到", "做成", "转成"].iter().any(|v| compact.starts_with(v))
    { return None; }
    let verb = ["整理到", "整理成", "做成", "制作成", "汇总成", "汇总到", "转成", "生成", "做一", "制作", "输出为", "保存为", "导出为", "放到", "写成", "发到", "放进", "存到", "记到", "录入"]
        .iter().filter_map(|v| compact.find(v).map(|i| i + v.len())).min()?;
    let target = &compact[verb..];
    if target.contains("这份") || target.contains("当前") || target.contains("刚才的") { return None; }
    if ["ppt", "powerpoint", "幻灯片", "演示文稿"].iter().any(|f| target.contains(f)) {
        Some(crate::presentation::TOOL)
    } else if target.contains("word") || target.contains("docx") {
        Some(crate::word::TOOL)
    } else if target.contains("excel") || target.contains("xlsx") {
        Some(crate::workbook::TABLE_TOOL)
    } else { None }
}

pub(crate) fn previous_search_markdown(goal: &str, previous: &(String, String)) -> Option<Draft> {
    let goal = command_body(goal).trim_end_matches(['。', '！', '!']);
    let personal = ["我的电脑桌面", "我电脑桌面", "我的桌面", "电脑桌面", "桌面"];
    let reference = [
        "把资料",
        "把这些资料",
        "把刚才的资料",
        "把上面的资料",
        "把刚才查到的资料",
        "把搜索结果",
        "把刚才的搜索结果",
        "把上面的搜索结果",
        "把内容",
        "把刚才的内容",
    ];
    let target = reference
        .iter()
        .find_map(|reference| goal.strip_prefix(reference))?
        .trim_start();
    let target = ["保存到", "存到", "写到", "放到"]
        .iter()
        .find_map(|verb| target.strip_prefix(verb))?
        .trim_start();
    let format = personal
        .iter()
        .find_map(|place| target.strip_prefix(place))?
        .trim_start_matches(|c: char| c.is_whitespace() || "，,；;".contains(c))
        .to_ascii_lowercase();
    let format = [
        "新的",
        "新建一个",
        "新建",
        "另存为",
        "另存",
        "保存为",
        "存成",
        "作为",
    ]
    .iter()
    .find_map(|lead| format.strip_prefix(lead))
    .unwrap_or(&format)
    .trim();
    if !matches!(
        format,
        "md" | ".md" | "markdown" | "md文件" | "md 文件" | "markdown 文件" | "markdown 文档"
    ) {
        return None;
    }

    let (_, query) = crate::navigation::baidu_request(command_body(&previous.0))?;
    let content = previous
        .1
        .strip_prefix(crate::outcome::TaskOutcome::Completed.record_prefix())?
        .trim();
    // A prior browser launch/search receipt is never the material to save.
    if query.is_empty()
        || content.is_empty()
        || content.starts_with("已向浏览器提交")
        || content.starts_with("已打开百度搜索")
        || content.starts_with("浏览器已打开，但")
    {
        return None;
    }

    let title: String = query
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '.' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(44)
        .collect();
    Some(Draft {
        title: format!("{}资料", title.trim()),
        content: content.to_owned(),
        ext: "md".into(),
    })
}

// Search is a planning task even when a local grammar could open its page.
// Preserve the complete utterance for the LLM, including delivery requirements.
pub fn needs_planning(goal: &str) -> bool {
    crate::navigation::scoped_lookup(goal) || crate::navigation::baidu_request(command_body(goal)).is_some() || digest_intent(goal).is_some()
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
    fn mixed_search_requests_keep_the_remaining_desktop_actions() {
        for goal in ["打开浏览器搜索今天是多少度，切换到日历", "打开Chrome搜索天气，告诉我，再打开计算器"] {
            assert!(search_answer(goal).is_none(), "{goal}");
            let (_, query) = crate::navigation::baidu_request(goal).unwrap();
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
                crate::outcome::TaskOutcome::Completed.record_prefix(),
                body
            ),
        );
        let draft = previous_search_markdown(goal, &previous).unwrap();
        assert_eq!(draft.content, body);
        assert_eq!(draft.ext, "md");
        let plan = Plan::document(draft).unwrap();
        assert_eq!(plan.last().op, Op::Document);
        assert_eq!(plan.last().label, "小傅哥资料.md");
        assert!(
            previous_search_markdown("再查一下其他来源，把资料保存到桌面，新的 md", &previous)
                .is_none()
        );
        assert!(
            previous_search_markdown(
                goal,
                &(
                    previous.0,
                    "[桌面任务] 计划：搜索；结果：已向浏览器提交百度搜索".into()
                )
            )
            .is_none()
        );
    }

    #[test]
    fn send_to_excel_follow_up_converts_the_previous_search_result() {
        // 用户原话（曾被拒后反问路径）：指代上一轮搜索结果 + 口语动词「发到」。
        let goal = "把这个天气的信息给我发到本地的 Excel 里。";
        assert_eq!(conversion_tool(goal), Some(crate::workbook::TABLE_TOOL));
        assert_eq!(
            conversion_tool("把这个放到 Excel 里"),
            Some(crate::workbook::TABLE_TOOL)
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
