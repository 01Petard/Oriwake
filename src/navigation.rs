// Routing is deliberately local: application names and literal visual queries stay on the Mac.
#[derive(Debug, PartialEq)]
pub enum Route<'a> {
    Sequence,
    Mark(&'a str),
    Find(&'a str),
    Other,
}
pub fn command_body(raw: &str) -> &str {
    let clean = raw.trim();
    let clean = clean
        .strip_prefix("你好")
        .unwrap_or(clean)
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '，' | ',' | '！' | '!'));
    [
        "麻烦帮我",
        "麻烦你",
        "麻烦",
        "请帮我",
        "请给我",
        "帮我",
        "给我",
        "请",
    ]
    .into_iter()
    .find_map(|prefix| clean.strip_prefix(prefix))
    .unwrap_or(clean)
    .trim()
}

pub(crate) fn next_clause(s: &str) -> (&str, &str) {
    let punctuation = s
        .char_indices()
        .find_map(|(i, c)| matches!(c, '，' | ',' | '；' | ';').then_some((i, c.len_utf8())));
    let separator = ["然后", "接着"]
        .into_iter()
        .filter_map(|word| s.find(word).map(|i| (i, word.len())))
        .chain(punctuation)
        .min_by_key(|(i, _)| *i);
    separator.map_or((s, ""), |(i, len)| (&s[..i], &s[i + len..]))
}

pub(crate) fn named_input(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix("在")?;
    let (label, _) = rest.split_once("输入")?;
    let (first, _) = next_clause(label);
    if first != label {
        return None;
    }
    let label = label.trim();
    let label = label.strip_suffix(['中', '里']).unwrap_or(label).trim_end();
    // A long label is a description, not a control name ("备忘录当前这条
    // 笔记的正文") — local exact matching cannot resolve it; hand the whole
    // sentence to the agent planner instead of failing fast with no context.
    if label.chars().count() > 8 {
        return None;
    }
    // The verb is the LAST 输入 that is not part of a compound word:
    // 「在备注输入框中输入 X」 must fill X, not the leftover「框中输入 X」.
    let mut text: Option<&str> = None;
    let mut from = 0;
    while let Some(pos) = rest[from..].find("输入") {
        let at = from + pos + "输入".len();
        let after = &rest[at..];
        if !after.starts_with('框') && !after.starts_with('法') {
            text = Some(after);
        }
        from = at;
    }
    Some((label, text?))
}

pub(crate) fn folder(name: &str) -> Option<&'static str> {
    match name.trim().strip_prefix("我的").unwrap_or(name).trim() {
        "桌面" | "桌面文件夹" => Some("Desktop"),
        "下载" | "下载文件夹" | "下载目录" => Some("Downloads"),
        "文稿文件夹" | "文档文件夹" | "文稿目录" => Some("Documents"),
        "图片文件夹" => Some("Pictures"),
        "主目录" | "个人文件夹" => Some(""),
        _ => None,
    }
}
pub(crate) const DEFAULT_BROWSER: &str = "默认浏览器";

// Colloquial speech wraps the app name in fillers such as "一下", "我的" or
// "电脑上的". Strip only those particles, never part of a real name.
fn app_slot(name: &str) -> &str {
    let mut target = name.trim();
    loop {
        let next = target.trim_start();
        let next = [
            "我电脑上的",
            "我电脑里的",
            "本地安装的",
            "本地的",
            "这台电脑上的",
            "一个新的",
            "一个",
            "电脑上安装的",
            "本机上的",
            "本机的",
            "电脑上面的",
            "电脑里安装的",
            "一下我的",
            "一下",
            "我的",
            "电脑上的",
            "电脑里的",
            "电脑中的",
            "电脑的",
            "电脑上",
        ]
        .into_iter()
        .find_map(|prefix| next.strip_prefix(prefix))
        .unwrap_or(next);
        if next == target {
            return next
                .trim_end_matches(['吧', '啊', '呀', '哦', '呢'])
                .trim_end();
        }
        target = next;
    }
}

fn browser_alias(key: &str) -> bool {
    let key = ["软件", "app", "应用"]
        .into_iter()
        .find_map(|suffix| key.strip_suffix(suffix))
        .unwrap_or(key);
    matches!(
        key,
        "浏览器"
            | "网页浏览器"
            | "网络浏览器"
            | "默认浏览器"
            | "默认的浏览器"
            | "系统浏览器"
            | "系统默认浏览器"
            | "系统默认的浏览器"
            | "默认网页浏览器"
            | "电脑浏览器"
            | "browser"
            | "webbrowser"
            | "defaultbrowser"
            | "internetbrowser"
    )
}

// Voice dictation can end one sentence at a pause and deliver the rest in the
// next turn. Detect the second piece so it joins the previous request instead
// of becoming an unrelated message.
pub(crate) fn continues(prev: &str, next: &str) -> bool {
    let prev = prev.trim_end_matches(['。', '！', '!', '，', ',', '、']);
    let next = next.trim();
    let dangling = [
        "把下",
        "把",
        "然后",
        "接着",
        "之后",
        "之后呢",
        "并且",
        "的",
        "和",
        "还有",
        "以及",
        "使用",
        "放到",
        "存到",
        "整理",
    ];
    if dangling.iter().any(|w| prev.ends_with(w)) {
        return true;
    }
    [
        "的", "之后", "然后", "接着", "并", "再", "把", "放到", "放在", "存到", "整理", "内容",
        "使用", "继续", "还有",
    ]
    .iter()
    .any(|prefix| next.starts_with(prefix))
}

// Normalize only the application slot. A possessive can be part of a real
// name (我的世界), and text to type or search must remain untouched.
pub(crate) fn app_label(name: &str) -> &str {
    let name = name.trim();
    let target = app_slot(name);
    let target = ["这个应用", "这个软件", "应用程序", "软件"]
        .into_iter()
        .find_map(|suffix| target.strip_suffix(suffix))
        .map(str::trim_end)
        .filter(|s| !s.is_empty())
        .unwrap_or(target);
    let key = app_key(target);
    if browser_alias(&key) {
        return DEFAULT_BROWSER;
    }
    if target != name
        && (!name.starts_with("我的") || name.starts_with("我的电脑") || target.is_ascii())
    {
        return target;
    }
    match key.as_str() {
        _ if app_query(target).is_some_and(|q| {
            known_bundle(&q)
                || matches!(
                    q.as_str(),
                    "calculator" | "notes" | "calendar" | "systemsettings" | "waliapi"
                )
        }) =>
        {
            target
        }
        _ => name,
    }
}

pub(crate) fn object_first_open(piece: &str) -> Option<&str> {
    let phrase = piece
        .trim_end_matches(['。', '！', '!', '吧'])
        .strip_prefix('把')?;
    ["打开一下", "打开", "启动"]
        .into_iter()
        .find_map(|v| phrase.strip_suffix(v))
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

const BAIDU_ACTIONS: [&str; 4] = ["使用百度搜索", "用百度搜索", "在百度搜索", "百度搜索"];
// Generic spoken search verbs. They only count as a desktop command when a
// concrete query follows; question-like openings stay in chat.
const SEARCH_ACTIONS: [&str; 2] = ["搜索一下", "搜一下"];

// A search keyword ends where the next spoken instruction begins. Without
// this, "搜索一下今天的天气之后呢，把内容整理放到桌面" would search the whole
// trailing sentence.
pub(crate) fn clause_cut(s: &str) -> &str {
    let cut = [
        "之后",
        "以后",
        "然后",
        "接着",
        "并且",
        "并整理",
        "并保存",
        "并切换",
        "并点击",
        "并打开",
        "并放",
        "再把",
        "把",
        "放到",
        "放在",
        "存到",
        "；",
        ";",
    ]
    .iter()
    .filter_map(|marker| s.find(marker))
    .chain(s.match_indices(['，', ',']).filter_map(|(index, comma)| {
        let next = s[index + comma.len()..].trim_start();
        [
            "把", "整理", "汇总", "保存", "打开", "搜索", "再", "输出", "生成", "制作", "写入",
            "告诉我", "回答我", "报给我", "读给我听", "跟我说",
            "切换到", "切到", "切回", "点击", "点开", "输入", "填写", "复制到", "滚动", "关闭",
        ]
            .iter()
            .any(|verb| next.starts_with(verb))
            .then_some(index)
    }))
    .min()
    .unwrap_or(s.len());
    s[..cut]
        .trim_end_matches(['呢', '吧', '呀', '啊', '哦', '的'])
        .trim_end()
}

pub(crate) fn trim_query(q: &str) -> &str {
    let mut q = q.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, '：' | ':' | '，' | ',' | '嗯' | '呃' | '额')
    });
    loop {
        let next = q.strip_prefix("一下").map(str::trim_start).unwrap_or(q);
        if next == q || next.is_empty() {
            return q;
        }
        q = next;
    }
}

fn search_query(command: &str, named_browser: bool) -> Option<&str> {
    BAIDU_ACTIONS
        .into_iter()
        .find_map(|verb| command.strip_prefix(verb))
        .map(|q| clause_cut(trim_query(q)))
        .or_else(|| {
            SEARCH_ACTIONS
                .into_iter()
                .chain(named_browser.then_some("搜索"))
                .find_map(|verb| {
                    let q = clause_cut(trim_query(command.strip_prefix(verb)?));
                    (!q.is_empty() && q != "一下" && !q.starts_with(['怎', '如']) && !q.starts_with("是怎么"))
                        .then_some(q)
                })
        })
}

// A search scoped to an app or folder must not leak its query to web search.
pub(crate) fn scoped_lookup(goal: &str) -> bool {
    let body = command_body(goal);
    let Some(index) = ["搜索", "查找", "搜一下", "查询", "查一下"]
        .iter().filter_map(|word| body.find(word)).min() else { return false };
    let prefix = body[..index].trim_end_matches(['，', ',', ' ', '。']);
    let Some(scope) = ["在", "打开", "切换到", "切到", "进入"]
        .iter().find_map(|verb| prefix.strip_prefix(verb)) else { return false };
    let scope = scope.trim().to_ascii_lowercase();
    !scope.is_empty() && scope.chars().count() <= 48
        && !scope.contains(['，', ',', '；', ';', '。', '.'])
        && !["google", "bing", "edge", "firefox", "网站", "官网", "站内"].iter().any(|word| scope.contains(word))
        && !["浏览器", "上网", "联网", "网上", "网络", "百度", "谷歌", "必应", "网页", "chrome", "safari", "https://", "http://"]
            .iter().any(|word| scope.contains(word))
}

pub(crate) fn baidu_request(s: &str) -> Option<(&'static str, &str)> {
    let s = s.trim().trim_end_matches(['。', '！', '!']).trim_end();
    let opened = s.strip_prefix("打开").or_else(|| s.strip_prefix("启动"));
    let (browser, command) = if let Some(opened) = opened {
        let opened = opened.trim_start();
        if let Some(rest) = opened.strip_prefix("百度") {
            let rest = rest.trim_start();
            if let Some(query) = rest.strip_prefix("搜索") {
                return Some(("浏览器", clause_cut(trim_query(query))));
            }
            let rest = rest
                .trim_end_matches(['。', '！', '!', '吧', '啊', '呀', '哦', '呢'])
                .trim_end();
            if rest.is_empty() {
                return Some(("浏览器", ""));
            }
            // "打开百度浏览器" asks for the default browser on Baidu's page;
            // the same phrase followed by "搜索…" carries a query.
            let name = app_slot(rest);
            if let Some(query) = name
                .strip_prefix("浏览器")
                .map(str::trim_start)
                .and_then(|q| q.strip_prefix("搜索"))
            {
                return Some(("浏览器", clause_cut(trim_query(query))));
            }
            if browser_alias(&app_key(name)) {
                return Some(("浏览器", ""));
            }
        }
        let boundary = BAIDU_ACTIONS
            .into_iter()
            .chain(SEARCH_ACTIONS)
            .chain(["打开百度", "搜索"])
            .filter_map(|verb| opened.find(verb))
            .min()?;
        let (name, command) = opened.split_at(boundary);
        let trim_connector = |c: char| c.is_whitespace() || "，,；;".contains(c);
        let name = name.trim_end_matches(trim_connector);
        let name = ["然后", "接着", "并"]
            .into_iter()
            .find_map(|link| name.strip_suffix(link))
            .unwrap_or(name)
            .trim_end_matches(trim_connector);
        let browser = match app_query(app_label(name))?.as_str() {
            DEFAULT_BROWSER => DEFAULT_BROWSER,
            "com.google.chrome" => "Google Chrome",
            "com.apple.safari" => "Safari",
            _ => return None,
        };
        (browser, command)
    } else {
        ("浏览器", s)
    };
    if command == "打开百度" {
        return Some((browser, ""));
    }
    Some((browser, search_query(command, opened.is_some())?))
}

pub(crate) fn baidu_url(query: &str) -> reqwest::Url {
    let mut url = reqwest::Url::parse("https://www.baidu.com/").expect("fixed Baidu URL");
    if !query.is_empty() {
        url.set_path("/s");
        url.query_pairs_mut().append_pair("wd", query);
    }
    url
}

pub(crate) fn spoken_app_name(raw: &str) -> std::borrow::Cow<'_, str> {
    let body = command_body(raw);
    let Some(argument) = ["打开", "启动", "切换到"]
        .iter()
        .find_map(|verb| body.strip_prefix(verb))
    else {
        return raw.into();
    };
    let (argument, _) = next_clause(argument);
    let name = argument.trim().trim_end_matches(['。', '！']).trim_end();
    if matches!(name, "仿打" | "访答" | "访打" | "房打" | "防打") {
        return raw.replacen(name, "访达", 1).into();
    }
    raw.into()
}

pub fn route(raw: &str) -> Route<'_> {
    if ["访问https://", "访问http://", "打开https://", "打开http://"]
        .iter()
        .any(|v| command_body(raw).replacen(' ', "", 1).starts_with(v))
    {
        return Route::Sequence;
    }
    let clean = raw.trim().trim_end_matches(['。', '！', '？', '?']);
    let s = command_body(clean);
    if let Some((_, query)) = baidu_request(s)
        && !matches!(query, "吗" | "么" | "呢" | "什么")
        && !raw.trim_end().ends_with(['？', '?'])
    {
        return Route::Sequence;
    }
    if named_input(s).is_some()
        || s.starts_with("输入 ")
        || (["定位", "找到", "打开", "启动", "切换到"]
            .iter()
            .any(|v| s.starts_with(v))
            && s.split(['，', ',', '；', ';'])
                .flat_map(|clause| clause.split("然后"))
                .flat_map(|clause| clause.split("接着"))
                .skip(1)
                .any(|clause| {
                    let clause = clause.trim_start();
                    named_input(clause).is_some() || clause.starts_with("输入")
                }))
    {
        return Route::Sequence;
    }
    let question = raw
        .trim()
        .trim_end_matches(['。', '！', '!'])
        .ends_with(['？', '?', '吗', '么', '呢'])
        || s.contains("怎么")
        || s.contains("如何");
    if let Some(label) = ["在哪里", "在哪儿", "在哪"]
        .iter()
        .find_map(|suffix| s.strip_suffix(suffix))
        .and_then(|label| label.trim().strip_suffix("按钮"))
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        return Route::Find(label);
    }
    if question {
        return Route::Other;
    }
    if ["打开", "启动"].iter().any(|v| s.starts_with(v))
        || object_first_open(next_clause(s).0.trim()).is_some()
    {
        return Route::Sequence;
    }
    if (s != clean
        && ["点击", "等待", "勾选", "取消勾选"]
            .iter()
            .any(|v| s.starts_with(v)))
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
    if let Some(label) = s.strip_prefix("找到").or_else(|| s.strip_prefix("定位"))
        && !s.contains(['，', ',', ';', '；'])
        && !s.contains("然后")
        && !s.contains("接着")
    {
        return Route::Find(label.trim());
    }
    Route::Other
}
// Fold display names while preserving bundle identifiers.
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
pub(crate) fn opens_powerpoint_first(goal: &str) -> bool {
    let goal = goal.trim().to_ascii_lowercase();
    let Some(target) = ["请帮我打开", "帮我打开", "请打开", "打开"]
        .into_iter()
        .find_map(|prefix| goal.strip_prefix(prefix))
    else {
        return false;
    };
    let target = target.trim_start();
    [
        "microsoft powerpoint",
        "微软powerpoint",
        "微软演示",
        "powerpoint",
        "ppt",
    ]
    .into_iter()
    .any(|name| {
        target.strip_prefix(name).is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        })
    })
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
        "瓦力" | "瓦力接口" | "瓦力api" | "瓦砾" | "瓦砾接口" | "瓦砾api" | "瓦力一片"
        | "瓦砾一片" | "瓦力艾皮艾" | "瓦砾艾皮艾" => Some("waliapi".into()),
        "访达" | "finder" => Some("com.apple.finder".into()),
        "谷歌浏览器"
        | "google浏览器"
        | "谷歌chrome"
        | "googlechrome"
        | "chrome"
        | "chrome浏览器"
        | "googlechrome浏览器" => Some("com.google.chrome".into()),
        "safari" | "safari浏览器" | "苹果浏览器" => Some("com.apple.safari".into()),
        _ if browser_alias(&key) => Some(DEFAULT_BROWSER.into()),
        "文本编辑" | "文本编辑器" | "textedit" => Some("com.apple.textedit".into()),
        // Preview is commonly referred to by its localized name in Chinese
        // dictation, while Launch Services exposes the English bundle name.
        // Keep both forms grounded to the same system application.
        "预览" | "preview" | "预览.app" => Some("com.apple.preview".into()),
        "快速查看" | "quicklook" => Some("com.apple.quicklookui".into()),
        "活动监视器" | "activitymonitor" => Some("com.apple.activitymonitor".into()),
        "终端" | "terminal" => Some("com.apple.terminal".into()),
        "visualstudio code" | "vscode" | "code" => Some("com.microsoft.vscode".into()),
        "webstorm" => Some("com.jetbrains.webstorm".into()),
        "微软excel" | "微软表格" => Some("excel".into()),
        "微软word" => Some("word".into()),
        "powerpoint"
        | "microsoftpowerpoint"
        | "微软powerpoint"
        | "微软演示"
        | "ppt"
        | "com.microsoft.powerpoint" => Some("com.microsoft.powerpoint".into()),
        "计算器" | "calculator" => Some("com.apple.calculator".into()),
        // On macOS the official Codex desktop app is shipped inside
        // ChatGPT.app. Its bundle identifier is the stable identity; the
        // visible display name is only an implementation detail.
        "codex" | "codexapp" | "codex桌面版" | "codex应用" | "chatgpt" | "chatgptapp"
        | "com.openai.codex" => Some("com.openai.codex".into()),
        "备忘录" => Some("notes".into()),
        "日历" => Some("calendar".into()),
        "系统设置" => Some("systemsettings".into()),
        // Spoken Chinese names differ from some bundles' English file names.
        "微信" | "wechat" | "weixin" => Some("com.tencent.xinwechat".into()),
        "企业微信" | "wecom" | "workwechat" => Some("com.tencent.weworkmac".into()),
        "qq" | "腾讯qq" => Some("com.tencent.qq".into()),
        _ => Some(key),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AppRank {
    Contains,
    Prefix,
    Product,
    Exact,
    Bundle,
}

pub(crate) fn known_bundle(query: &str) -> bool {
    matches!(
        query,
        "com.google.chrome"
            | "com.apple.safari"
            | "com.apple.calculator"
            | "com.apple.finder"
            | "com.apple.textedit"
            | "com.apple.preview"
            | "com.apple.quicklookui"
            | "com.apple.activitymonitor"
            | "com.apple.terminal"
            | "com.microsoft.vscode"
            | "com.microsoft.powerpoint"
            | "com.jetbrains.webstorm"
            | "com.openai.codex"
    )
}

// ASCII queries may be a word inside a longer name (excel -> Microsoft Excel);
// CJK queries only match when not glued to adjacent CJK characters, so "微信"
// never degrades into "企业微信" or "微信读书".
fn cjk(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c) || ('\u{f900}'..='\u{faff}').contains(&c)
}
fn loose_contains(name: &str, query: &str) -> bool {
    if query.is_ascii() {
        return name.contains(query);
    }
    name.match_indices(query).any(|(i, _)| {
        let before = name[..i].chars().next_back().is_some_and(cjk);
        let after = name[i + query.len()..].chars().next().is_some_and(cjk);
        !before && !after
    })
}
fn loose_prefix(name: &str, query: &str) -> bool {
    name.starts_with(query)
        && (query.is_ascii() || !name[query.len()..].chars().next().is_some_and(cjk))
}

pub(crate) fn rank_app(query: &str, bundle: &str, names: &[&str]) -> Option<AppRank> {
    if !bundle.is_empty() && bundle.eq_ignore_ascii_case(query) {
        return Some(AppRank::Bundle);
    }
    if known_bundle(query) {
        return None;
    }
    if names.iter().any(|name| app_key(name) == query) {
        return Some(AppRank::Exact);
    }
    let long_enough = query.chars().count() >= if query.is_ascii() { 3 } else { 2 };
    if !long_enough || query.contains('.') {
        return None;
    }
    // A full product token corroborated by its bundle ID outranks a viewer or helper.
    if query.is_ascii()
        && bundle
            .rsplit('.')
            .next()
            .is_some_and(|id| id.eq_ignore_ascii_case(query))
        && names.iter().any(|name| {
            name.split(|c: char| !c.is_alphanumeric())
                .any(|word| word.eq_ignore_ascii_case(query))
        })
    {
        return Some(AppRank::Product);
    }
    let keys: Vec<String> = names.iter().map(|name| app_key(name)).collect();
    if keys.iter().any(|name| loose_prefix(name, query)) {
        Some(AppRank::Prefix)
    } else if keys.iter().any(|name| loose_contains(name, query)) {
        // "Excel" should find "Microsoft Excel"; Chinese suffixes such as
        // "微信" must never match "企业微信" or "微信读书".
        Some(AppRank::Contains)
    } else {
        None
    }
}

pub(crate) fn select_app<T>(mut matches: Vec<(AppRank, T)>) -> Result<Option<T>, &'static str> {
    matches.sort_unstable_by_key(|(rank, _)| *rank);
    let Some((rank, target)) = matches.pop() else {
        return Ok(None);
    };
    if matches.last().is_some_and(|(other, _)| *other == rank) {
        return Err("[BLOCKED_APP_AMBIGUOUS] 多个应用符合这个名称，请补充应用名以区分");
    }
    Ok(Some(target))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_input_splits_at_the_verb_not_the_compound() {
        // 输入框/输入法 inside the field name must not leak into the text.
        assert_eq!(
            named_input("在备注输入框中输入 WALI-FOCUS-2026"),
            Some(("备注", " WALI-FOCUS-2026"))
        );
        assert_eq!(named_input("在备注输入框输入WALI"), Some(("备注", "WALI")));
        assert_eq!(
            named_input("在 搜索框 输入 你好"),
            Some(("搜索框", " 你好"))
        );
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
        assert_eq!(
            url.query_pairs().collect::<Vec<_>>(),
            [("wd".into(), query.into())]
        );
        assert!(url.fragment().is_none());
        assert_eq!(baidu_url("").as_str(), "https://www.baidu.com/");
        assert_eq!(route("打开谷歌浏览器使用百度搜索吗？"), Route::Other);
    }

    #[test]
    fn common_localized_apps_resolve_to_stable_bundles() {
        assert_eq!(app_query("预览").as_deref(), Some("com.apple.preview"));
        assert_eq!(app_query("Preview").as_deref(), Some("com.apple.preview"));
        assert_eq!(
            app_query("VS Code").as_deref(),
            Some("com.microsoft.vscode")
        );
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
        assert_eq!(
            baidu_request("打开百度浏览器搜索天气"),
            Some(("浏览器", "天气"))
        );
        assert_eq!(
            baidu_request("打开百度搜索技术up主小付哥，把检索结果整理到桌面"),
            Some(("浏览器", "技术up主小付哥"))
        );
        assert_eq!(route("打开百度浏览器"), Route::Sequence);
        assert_eq!(baidu_request("搜索一下"), None);
        assert_eq!(baidu_request("搜索一下怎么打开浏览器"), None);
        assert_eq!(baidu_request("搜索是怎么用的"), None);
        for phrase in [
            "打开一下我的电脑浏览器",
            "打开电脑上的浏览器",
            "打开一下浏览器吧",
        ] {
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
    fn spoken_names_resolve_to_a_single_application() {
        for name in [
            "Google 浏览器",
            "Google浏览器",
            "谷歌浏览器",
            "Chrome",
            "Google Chrome",
        ] {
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
        assert_eq!(
            rank_app("微信", "com.tencent.workwechat", &["企业微信"]),
            None
        );
        assert_eq!(rank_app("微信", "", &["微信读书"]), None);
        assert_eq!(
            rank_app("音乐", "", &["Apple 音乐"]),
            Some(AppRank::Contains)
        );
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
