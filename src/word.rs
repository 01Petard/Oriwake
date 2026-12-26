//! Creating an editable Word `.docx` document and checking it after saving.
//!
//! The package is written from scratch as Office Open XML parts (no template
//! binary is needed) and then reopened from disk through the saved zip, the
//! same way a user opening the file in Word would. A single title paragraph
//! uses the Word `Title` style; every body paragraph carries its text verbatim.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{coordinator::ActionLease, task::Cancel};

pub(crate) const TOOL: &str = "create_word_document";
const MAX_PARAGRAPHS: usize = 200;
const MAX_PARAGRAPH_CHARS: usize = 2000;
const MAX_BYTES: usize = 128 * 1024;

/// Whether the user asked for a new Word document rather than asking about
/// or editing one that already exists.
pub(crate) fn requested(goal: &str) -> bool {
    let goal = goal.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| goal.contains(word));
    has(&["word", "docx"])
        && has(&[
            "做",
            "制作",
            "创建",
            "新建",
            "生成",
            "写一份",
            "出一份",
            "导出",
        ])
        && !has(&[
            "这份",
            "这个文件",
            "现有",
            "已有",
            "修改",
            "覆盖",
            "如何",
            "怎么",
            "不要",
            "不用",
            "别",
            "？",
            "?",
        ])
}

const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// What reopening the saved document actually found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DocSummary {
    pub heading: bool,
    pub paragraphs: usize,
    pub characters: usize,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Splits every line of a body string into its own Word paragraph so a
/// pasted multi-line value never collapses into one run without breaks.
fn paragraph_runs(text: &str, style: Option<&str>) -> String {
    text.split('\n')
        .map(|line| {
            let line = line.trim_end_matches('\r');
            let props = match style {
                Some(style) => format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#),
                None => String::new(),
            };
            if line.is_empty() {
                format!("<w:p>{props}</w:p>")
            } else {
                format!(
                    r#"<w:p>{props}<w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
                    escape(line)
                )
            }
        })
        .collect()
}

fn document_xml(heading: Option<&str>, paragraphs: &[String]) -> String {
    let mut body = String::new();
    if let Some(heading) = heading.filter(|value| !value.trim().is_empty()) {
        body.push_str(&paragraph_runs(heading.trim(), Some("Title")));
    }
    for paragraph in paragraphs {
        body.push_str(&paragraph_runs(paragraph, None));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WORD_NS}" xmlns:r="{REL_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    )
}

const STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Microsoft YaHei" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:pPr><w:spacing w:after="240"/></w:pPr><w:rPr><w:b/><w:color w:val="175E68"/><w:sz w:val="40"/></w:rPr></w:style></w:styles>"#;

const CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/></Types>"#;

const ROOT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#;

const DOCUMENT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;

const APP_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>WaLi-Skydive</Application></Properties>"#;

fn core_xml(title: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>{}</dc:title><dc:creator>WaLi-Skydive</dc:creator></cp:coreProperties>"#,
        escape(title)
    )
}

fn render(title: &str, heading: Option<&str>, paragraphs: &[String]) -> Result<Vec<u8>, String> {
    let parts: [(&str, Vec<u8>); 7] = [
        ("[Content_Types].xml", CONTENT_TYPES_XML.as_bytes().to_vec()),
        ("_rels/.rels", ROOT_RELS_XML.as_bytes().to_vec()),
        (
            "word/document.xml",
            document_xml(heading, paragraphs).into_bytes(),
        ),
        ("word/styles.xml", STYLES_XML.as_bytes().to_vec()),
        (
            "word/_rels/document.xml.rels",
            DOCUMENT_RELS_XML.as_bytes().to_vec(),
        ),
        ("docProps/core.xml", core_xml(title).into_bytes()),
        ("docProps/app.xml", APP_XML.as_bytes().to_vec()),
    ];
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for (name, data) in &parts {
        writer
            .start_file(*name, options)
            .map_err(|e| format!("无法写入 Word 文档 · {e}"))?;
        writer
            .write_all(data)
            .map_err(|e| format!("无法写入 Word 文档 · {e}"))?;
    }
    let cursor = writer
        .finish()
        .map_err(|e| format!("无法写入 Word 文档 · {e}"))?;
    Ok(cursor.into_inner())
}

/// Reopens a saved document and returns each paragraph's text in order,
/// reconstructed from the stored `w:t` runs. Only `word/document.xml` and the
/// package itself are trusted for the read-back.
pub(crate) fn reopen(path: &Path) -> Result<Vec<String>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("无法读取 Word 文档 · {e}"))?;
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("不是有效的 Word 文件 · {e}"))?;
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .map_err(|e| format!("Word 文档缺少主文档部件 · {e}"))?
        .read_to_string(&mut xml)
        .map_err(|e| format!("Word 文档正文无法读取 · {e}"))?;
    Ok(paragraphs_of(&xml))
}

fn paragraphs_of(xml: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<w:p>").or_else(|| rest.find("<w:p ")) {
        let tail = &rest[start..];
        let Some(end) = tail.find("</w:p>") else {
            break;
        };
        let body = &tail[..end];
        let mut text = String::new();
        let mut runs = body;
        while let Some(at) = runs.find("<w:t") {
            let run = &runs[at..];
            let Some(open) = run.find('>') else { break };
            let Some(close) = run.find("</w:t>") else {
                break;
            };
            text.push_str(&unescape(&run[open + 1..close]));
            runs = &run[close + 5..];
        }
        paragraphs.push(text);
        rest = &tail[end + 6..];
    }
    paragraphs
}

fn validate_title(title: &str) -> Result<String, String> {
    let trimmed = title
        .trim()
        .trim_end_matches(".docx")
        .trim_end_matches(".DOCX")
        .trim();
    crate::document::Draft {
        title: trimmed.to_owned(),
        content: String::new(),
        ext: String::new(),
    }
    .validate()
    .map(|draft| draft.title)
    .map_err(|_| "请使用简短的 Word 文件名（不超过 52 字，不含路径）".into())
}

fn summarize(heading: Option<&str>, paragraphs: &[String]) -> (Vec<String>, DocSummary) {
    let heading = heading.map(str::trim).filter(|value| !value.is_empty());
    let mut expected: Vec<String> = Vec::new();
    if let Some(heading) = heading {
        expected.extend(
            heading
                .split('\n')
                .map(|line| line.trim_end_matches('\r').to_owned()),
        );
    }
    for paragraph in paragraphs {
        expected.extend(
            paragraph
                .split('\n')
                .map(|line| line.trim_end_matches('\r').to_owned()),
        );
    }
    let characters = expected.iter().map(|line| line.chars().count()).sum();
    let summary = DocSummary {
        heading: heading.is_some(),
        paragraphs: paragraphs.len(),
        characters,
    };
    (expected, summary)
}

/// Parses one tool request, validates it, writes the package to `root` and
/// verifies the saved file by reopening it.
pub(crate) fn create_for_action(
    args: &Value,
    root: &Path,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<(PathBuf, DocSummary), String> {
    let title = args["title"].as_str().ok_or("缺少 Word 文件名 title")?;
    let title = validate_title(title)?;
    let heading = args.get("heading").and_then(Value::as_str);
    let paragraphs: Vec<String> = args["paragraphs"]
        .as_array()
        .ok_or("缺少 paragraphs 段落数组")?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or("paragraphs 每项必须是文本".to_owned())
        })
        .collect::<Result<_, _>>()?;
    if paragraphs.is_empty() || paragraphs.len() > MAX_PARAGRAPHS {
        return Err(format!("paragraphs 需要 1 至 {MAX_PARAGRAPHS} 段"));
    }
    if paragraphs
        .iter()
        .any(|p| p.chars().count() > MAX_PARAGRAPH_CHARS)
    {
        return Err(format!("单段最多 {MAX_PARAGRAPH_CHARS} 字"));
    }
    if paragraphs.iter().all(|p| p.trim().is_empty())
        && heading.is_none_or(|value| value.trim().is_empty())
    {
        return Err("文档正文为空".into());
    }
    let total: usize =
        paragraphs.iter().map(|p| p.len()).sum::<usize>() + heading.map_or(0, str::len);
    if total > MAX_BYTES {
        return Err("文档内容过大（最多约 128 KB）".into());
    }
    let clean_heading = heading.map(str::trim).filter(|value| !value.is_empty());
    let bytes = render(&title, clean_heading, &paragraphs)?;

    cancel.check()?;
    cancel.mark_dispatched(lease)?;
    let path = crate::document::create_verified(root, &title, "docx", &bytes)?;

    let saved = reopen(&path)
        .map_err(|error| format!("{} 已创建，但重开核验失败 · {error}", path.display()))?;
    let (expected, summary) = summarize(clean_heading, &paragraphs);
    if saved != expected {
        return Err(format!(
            "{} 已创建，但重开核验失败 · 正文与写入内容不一致（读回 {} 段，预期 {} 段）",
            path.display(),
            saved.len(),
            expected.len()
        ));
    }
    Ok((path, summary))
}

/// End-to-end native check used by the acceptance runner.
pub(crate) fn check(root: &Path) -> Result<(), String> {
    let fixture = root.join("季度汇报.docx");
    if fixture.exists() {
        std::fs::remove_file(&fixture).map_err(|e| format!("无法清理旧夹具 · {e}"))?;
    }
    let args = serde_json::json!({
        "title": "季度汇报",
        "heading": "季度工作汇报",
        "paragraphs": ["本季度完成三条验收场景。", "下季度继续补齐 Word 与 Excel 编辑。"]
    });
    let cancel = Cancel::default();
    let lease = cancel.begin_action()?;
    let (path, summary) = create_for_action(&args, root, &cancel, lease)?;
    let reopened = reopen(&path)?;
    if reopened.first().map(String::as_str) != Some("季度工作汇报") {
        return Err("重开后未找到标题段落".into());
    }
    println!(
        "Word 文档创建并重开核验通过：{}（标题{}，{} 段，{} 字）",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("文档"),
        if summary.heading {
            "已设置"
        } else {
            "未设置"
        },
        summary.paragraphs,
        summary.characters
    );
    println!("WALI_WORD_FILE {}", serde_json::json!(path));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wali-word-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_a_reopenable_docx_with_heading_and_paragraphs() {
        let dir = workspace("create");
        let args = serde_json::json!({
            "title": "测试文档",
            "heading": "标题 & <检查>",
            "paragraphs": ["第一段", "第二段\n换行", "含 <尖括号> 与 & 符号"]
        });
        let cancel = Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let (path, summary) = create_for_action(&args, &dir, &cancel, lease).unwrap();
        assert!(path.ends_with("测试文档.docx"));
        assert_eq!(summary.paragraphs, 3);
        assert!(summary.heading);
        let reopened = reopen(&path).unwrap();
        assert_eq!(
            reopened,
            vec![
                "标题 & <检查>",
                "第一段",
                "第二段",
                "换行",
                "含 <尖括号> 与 & 符号"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unsafe_or_empty_requests() {
        let dir = workspace("reject");
        let cancel = Cancel::default();
        let lease = cancel.begin_action().unwrap();
        let bad_path = serde_json::json!({"title": "../坏", "paragraphs": ["x"]});
        assert!(create_for_action(&bad_path, &dir, &cancel, lease).is_err());
        let lease = cancel.begin_action().unwrap();
        let empty = serde_json::json!({"title": "空文档", "paragraphs": ["  "]});
        assert!(create_for_action(&empty, &dir, &cancel, lease).is_err());
        assert!(!dir.join("空文档.docx").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_to_overwrite_an_existing_file() {
        let dir = workspace("duplicate");
        let cancel = Cancel::default();
        let args = serde_json::json!({"title": "同名", "paragraphs": ["一"]});
        let lease = cancel.begin_action().unwrap();
        let (first, _) = create_for_action(&args, &dir, &cancel, lease).unwrap();
        let lease = cancel.begin_action().unwrap();
        let (second, _) = create_for_action(&args, &dir, &cancel, lease).unwrap();
        assert_ne!(first, second);
        assert!(second.ends_with("同名 2.docx"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
