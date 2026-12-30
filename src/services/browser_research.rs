// [INPUT]: 浏览器页面采集结果。
// [OUTPUT]: 核对来源、时效和跨页事实。
// [POS]: 由 services/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Browser research: source tracking, stale-page and browser-chrome refusal,
// cross-source conflict detection and collision-free downloads. Pure logic
// plus a table builder; the native checks drive the real browser and bridge.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Labels that belong to the browser window chrome rather than page content.
/// A capture whose text is mostly these is a toolbar capture, never a source.
const CHROME_LABELS: &[&str] = &[
    "地址和搜索栏",
    "搜索或输入网址",
    "重新加载此页",
    "打开新的标签页",
    "在此标签页中搜索",
    "收藏此页",
    "扩展程序",
    "浏览器工具栏",
    "标签页列表",
    "后退",
    "前进",
];

/// A page capture read from the target browser window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub url: String,
    pub title: String,
    pub window_title: String,
    pub text: String,
    /// True when the text came from the verified web area, false for OCR.
    pub ax_text: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedPage {
    pub url: String,
    pub title: String,
    pub text: String,
    pub ax_text: bool,
    pub facts: BTreeMap<String, String>,
}

fn chrome_label(line: &str) -> bool {
    let line = line.trim();
    CHROME_LABELS.iter().any(|label| line == *label)
}

/// Validate that a capture is page content of the expected page, not browser
/// toolbar text, an error page, or a capture for some other tab.
pub fn verify_capture(capture: &Capture) -> Result<VerifiedPage, String> {
    let url = reqwest::Url::parse(capture.url.trim()).map_err(|_| "来源网址无效")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("来源必须是单独的 http 或 https 网址，不能带账号或密码".into());
    }
    let title = capture.title.trim();
    if title.is_empty() || title.chars().count() > 200 || title.contains('\n') || title.contains('\r') {
        return Err("来源标题无效，需要当前标签页的完整标题".into());
    }
    if !capture.window_title.contains(title) {
        return Err(format!(
            "页面内容与当前窗口标题不符：期望「{title}」，当前窗口为「{}」，可能是旧画面或其它标签页",
            capture.window_title
        ));
    }
    let text = capture.text.trim();
    if text.is_empty() {
        return Err("页面正文为空，未取得可核对内容".into());
    }
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let chrome_lines = lines.iter().filter(|line| chrome_label(line)).count();
    if lines.len() == chrome_lines {
        return Err("读取到的只有浏览器工具栏文字，不能当作网页正文".into());
    }
    if chrome_lines > 0 && chrome_lines * 3 > lines.len() {
        return Err("读取内容混入过多浏览器工具栏文字，无法确认网页正文范围".into());
    }
    let facts = extract_facts(text);
    Ok(VerifiedPage {
        url: url.to_string(),
        title: title.to_owned(),
        text: text.to_owned(),
        ax_text: capture.ax_text,
        facts,
    })
}

/// Re-check an earlier capture against a fresh reading. A changed page makes
/// the old snapshot stale; callers must re-read and re-locate before using
/// either value in an output.
pub fn ensure_fresh(page: &VerifiedPage, current_window_title: &str, current_text: &str) -> Result<(), String> {
    if !current_window_title.contains(&page.title) {
        return Err(format!(
            "当前窗口已变为「{current_window_title}」，旧快照「{}」失效，需要重新定位页面",
            page.title
        ));
    }
    if current_text.trim() != page.text {
        return Err(format!(
            "「{}」的页面内容已变化，旧快照失效，需要重新读取后再输出",
            page.title
        ));
    }
    Ok(())
}

/// Extract `项目：值` pairs from page text. Lines without a useful separator,
/// bare URLs and values that are just punctuation are ignored.
pub fn extract_facts(text: &str) -> BTreeMap<String, String> {
    let mut facts = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once('：').or_else(|| line.split_once(':')) else {
            continue;
        };
        let key = key.trim();
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        let key_ok = (1..=16).contains(&key.chars().count())
            && !key
                .chars()
                .any(|c| c.is_control() || c == '/' || c == '.' || c.is_ascii_digit())
            && !key.contains("http");
        if !key_ok || value.is_empty() || value.chars().count() > 120 {
            continue;
        }
        if value.chars().all(|c| c.is_ascii_punctuation()) {
            continue;
        }
        facts.entry(key.to_owned()).or_insert(value);
    }
    facts
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agreement {
    Same,
    Conflict,
    Single,
}

impl Agreement {
    pub fn label(self) -> &'static str {
        match self {
            Agreement::Same => "一致",
            Agreement::Conflict => "冲突（需人工核实）",
            Agreement::Single => "单一来源",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactRow {
    pub item: String,
    pub values: Vec<Option<String>>,
    pub agreement: Agreement,
    pub sources: Vec<(String, String)>,
}

/// Compare every fact found across the pages. Conflicts are reported, never
/// silently picked from one source.
pub fn compare(pages: &[VerifiedPage]) -> Vec<FactRow> {
    let mut keys: Vec<String> = pages
        .iter()
        .flat_map(|p| p.facts.keys().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    keys.sort();
    keys.into_iter()
        .map(|item| {
            let values: Vec<Option<String>> = pages.iter().map(|p| p.facts.get(&item).cloned()).collect();
            let present: Vec<&String> = values.iter().flatten().collect();
            let agreement = if present.len() <= 1 {
                Agreement::Single
            } else if present.windows(2).all(|pair| pair[0] == pair[1]) {
                Agreement::Same
            } else {
                Agreement::Conflict
            };
            let sources = pages
                .iter()
                .filter(|p| p.facts.contains_key(&item))
                .map(|p| (p.title.clone(), p.url.clone()))
                .collect();
            FactRow {
                item,
                values,
                agreement,
                sources,
            }
        })
        .collect()
}

/// Table arguments for `create_excel_table`: one row per fact, each source
/// column holds that source's value, the verdict column reports agreement or
/// conflict, and the last column lists every source that supports the row.
pub fn table_args(title: &str, pages: &[VerifiedPage]) -> Value {
    let mut headers = vec!["项目".to_owned()];
    for (index, page) in pages.iter().enumerate() {
        headers.push(format!("来源{}<{}>", source_label(index), page.url));
    }
    headers.push("核对结果".into());
    headers.push("来源链接".into());
    let rows = compare(pages)
        .into_iter()
        .map(|row| {
            let mut cells = vec![row.item.clone()];
            for value in &row.values {
                cells.push(value.clone().unwrap_or_else(|| "—".into()));
            }
            cells.push(row.agreement.label().into());
            cells.push(
                row.sources
                    .iter()
                    .map(|(name, url)| format!("{name} {url}"))
                    .collect::<Vec<_>>()
                    .join("；"),
            );
            Value::Array(cells.into_iter().map(Value::String).collect())
        })
        .collect::<Vec<_>>();
    json!({"title": title, "headers": headers, "rows": rows})
}

fn source_label(index: usize) -> &'static str {
    const LABELS: &[&str] = &["甲", "乙", "丙", "丁", "戊", "己"];
    LABELS.get(index).copied().unwrap_or("其他")
}

/// Detect the "please sign in" state so a login page is never used as a
/// source for member-only facts.
pub fn login_wall(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "请先登录",
        "登录后查看",
        "需要登录",
        "sign in to continue",
        "log in to continue",
    ]
    .iter()
    .any(|needle| text.contains(*needle))
}

fn safe_file_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.starts_with('.')
        || name.chars().any(char::is_control)
        || name.chars().count() > 180
    {
        return Err("下载文件名无效".into());
    }
    Ok(name)
}

/// Pick a path that does not exist yet: `report.csv`, `report (1).csv`, ...
pub fn unique_download_path(dir: &Path, filename: &str) -> Result<PathBuf, String> {
    let filename = safe_file_name(filename)?;
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return Ok(candidate);
    }
    let path = Path::new(filename);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(filename);
    let extension = path.extension().and_then(|s| s.to_str());
    for index in 1..=9999 {
        let name = match extension {
            Some(ext) => format!("{stem} ({index}).{ext}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err("同名下载文件过多，无法分配新文件名".into())
}

/// Write a downloaded file without ever overwriting an existing one. On a
/// same-name collision the new content gets a numbered name instead.
pub fn save_download(dir: &Path, filename: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建下载目录：{e}"))?;
    let filename = safe_file_name(filename)?;
    let mut candidate = unique_download_path(dir, filename)?;
    for _ in 0..64 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(bytes).map_err(|e| format!("写入下载文件失败：{e}"))?;
                file.flush().map_err(|e| format!("写入下载文件失败：{e}"))?;
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = unique_download_path(dir, filename)?;
            }
            Err(error) => return Err(format!("写入下载文件失败：{error}")),
        }
    }
    Err("同名下载冲突过多，未写入".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(title: &str, text: &str) -> Capture {
        Capture {
            url: format!("http://127.0.0.1:9/{title}"),
            title: title.into(),
            window_title: format!("{title} - Google Chrome"),
            text: text.into(),
            ax_text: true,
        }
    }

    #[test]
    fn verifies_page_title_against_window_and_extracts_facts() {
        let page = verify_capture(&capture("WALI 来源甲", "版本：3.2\n价格：199 元\n备注说明")).unwrap();
        assert_eq!(page.facts.get("版本").map(String::as_str), Some("3.2"));
        assert_eq!(page.facts.get("价格").map(String::as_str), Some("199 元"));
        assert!(!page.facts.contains_key("备注说明"));
    }

    #[test]
    fn refuses_toolbar_text_and_mismatched_or_stale_pages() {
        let toolbar = capture("WALI 来源甲", "地址和搜索栏\n重新加载此页\n打开新的标签页\n收藏此页");
        assert!(verify_capture(&toolbar).unwrap_err().contains("工具栏"));
        let mut wrong = capture("WALI 来源甲", "版本：3.2");
        wrong.window_title = "别的页面 - Google Chrome".into();
        assert!(verify_capture(&wrong).unwrap_err().contains("窗口标题"));
        let page = verify_capture(&capture("WALI 来源甲", "版本：3.2")).unwrap();
        assert!(ensure_fresh(&page, "WALI 来源甲 - Google Chrome", "版本：3.2").is_ok());
        assert!(
            ensure_fresh(&page, "WALI 来源甲 - Google Chrome", "版本：3.3")
                .unwrap_err()
                .contains("已变化")
        );
        assert!(ensure_fresh(&page, "别的页面 - Google Chrome", "版本：3.2").is_err());
    }

    #[test]
    fn reports_conflicts_without_picking_a_winner() {
        let alpha = verify_capture(&capture("来源甲", "版本：3.2\n价格：199 元\n库存：12")).unwrap();
        let beta = verify_capture(&capture("来源乙", "版本：3.2\n价格：219 元\n库存：12")).unwrap();
        let rows = compare(&[alpha.clone(), beta.clone()]);
        let price = rows.iter().find(|r| r.item == "价格").unwrap();
        assert_eq!(price.agreement, Agreement::Conflict);
        assert_eq!(price.values, vec![Some("199 元".into()), Some("219 元".into())]);
        assert_eq!(price.sources.len(), 2);
        let version = rows.iter().find(|r| r.item == "版本").unwrap();
        assert_eq!(version.agreement, Agreement::Same);
        let args = table_args("来源核对", &[alpha, beta]);
        let headers = args["headers"].as_array().unwrap();
        assert_eq!(headers[0], "项目");
        assert!(headers.last().unwrap().as_str().unwrap() == "来源链接");
        let table_rows = args["rows"].as_array().unwrap();
        let price_row = table_rows.iter().find(|row| row[0] == "价格").unwrap();
        assert_eq!(price_row[headers.len() - 2], "冲突（需人工核实）");
        assert!(price_row[headers.len() - 1].as_str().unwrap().contains("来源甲"));
        assert!(price_row[headers.len() - 1].as_str().unwrap().contains("来源乙"));
    }

    #[test]
    fn login_wall_is_detected() {
        assert!(login_wall("请先登录后查看会员价格"));
        assert!(!login_wall("会员价格：219 元"));
    }

    #[test]
    fn downloads_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("wali-browse-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = save_download(&dir, "report.csv", b"a").unwrap();
        let second = save_download(&dir, "report.csv", b"b").unwrap();
        let third = save_download(&dir, "report.csv", b"c").unwrap();
        assert_eq!(first.file_name().unwrap(), "report.csv");
        assert_eq!(second.file_name().unwrap(), "report (1).csv");
        assert_eq!(third.file_name().unwrap(), "report (2).csv");
        assert_eq!(std::fs::read(&first).unwrap(), b"a");
        assert_eq!(std::fs::read(&second).unwrap(), b"b");
        assert!(save_download(&dir, "../x", b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
