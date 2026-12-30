// [INPUT]: 产物路径和本机文件状态。
// [OUTPUT]: 为后续会话提供最近文件索引。
// [POS]: 由 documents/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! Ledger of user-facing files produced by tasks (Excel, PowerPoint, desktop
//! documents). Later turns — agent runs and chat answers alike — receive the
//! most recent entries as context, so "它 / 刚才那个表格 / 打开刚才的文件"
//! resolves to the file that was actually written instead of a guess.
//!
//! Bounded JSON lines under Application Support; temporary files (CLI checks
//! and tests) are never recorded, and entries whose file has disappeared are
//! skipped when read.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const MAX_ENTRIES: usize = 200;
const MAX_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Excel,
    Slides,
    Document,
}

impl Kind {
    fn code(self) -> &'static str {
        match self {
            Kind::Excel => "excel",
            Kind::Slides => "slides",
            Kind::Document => "document",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Excel => "表格",
            Kind::Slides => "演示文稿",
            Kind::Document => "文档",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "excel" => Some(Kind::Excel),
            "slides" => Some(Kind::Slides),
            "document" => Some(Kind::Document),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    kind: Kind,
    path: PathBuf,
    title: String,
    at_ms: u128,
}

/// Ledger location. `WALI_ARTIFACT_LEDGER` overrides it for isolated checks.
fn ledger_path() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("WALI_ARTIFACT_LEDGER").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(value));
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support/WaLi-Skydive/artifacts.jsonl"))
}

/// Records a file the user received. No-op in unit tests and for files under
/// the system temporary directory so acceptance fixtures never leak in.
pub(crate) fn record(kind: Kind, file: &Path) {
    if cfg!(test) {
        return;
    }
    let temp = std::env::temp_dir();
    if file.starts_with(&temp) || !file.is_file() {
        return;
    }
    let Some(ledger) = ledger_path() else {
        return;
    };
    let entry = Entry {
        kind,
        path: file.to_path_buf(),
        title: title_of(file),
        at_ms: now_ms(),
    };
    let _ = append(&ledger, &entry);
}

fn title_of(file: &Path) -> String {
    file.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.display().to_string())
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn encode(entry: &Entry) -> String {
    json!({
        "kind": entry.kind.code(),
        "path": entry.path.to_string_lossy(),
        "title": entry.title,
        "at_ms": entry.at_ms as u64,
    })
    .to_string()
}

fn decode(line: &str) -> Option<Entry> {
    let value: Value = serde_json::from_str(line).ok()?;
    let kind = Kind::from_code(value.get("kind")?.as_str()?)?;
    let path = PathBuf::from(value.get("path")?.as_str()?);
    if !path.is_absolute() {
        return None;
    }
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| title_of(&path));
    let at_ms = value.get("at_ms").and_then(Value::as_u64).unwrap_or(0) as u128;
    Some(Entry {
        kind,
        path,
        title,
        at_ms,
    })
}

fn append(ledger: &Path, entry: &Entry) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = ledger.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(ledger)?;
    writeln!(file, "{}", encode(entry))?;
    drop(file);
    if std::fs::metadata(ledger).is_ok_and(|meta| meta.len() > MAX_BYTES) {
        let keep = read_entries(ledger, MAX_ENTRIES);
        let text: String = keep.iter().map(|item| format!("{}\n", encode(item))).collect();
        let _ = std::fs::write(ledger, text);
    }
    Ok(())
}

/// Newest first, de-duplicated by path, missing files dropped.
fn read_entries(ledger: &Path, limit: usize) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(ledger) else {
        return Vec::new();
    };
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    for line in text.lines().rev() {
        let Some(entry) = decode(line) else {
            continue;
        };
        if seen.contains(&entry.path) {
            continue;
        }
        seen.push(entry.path.clone());
        if !entry.path.is_file() {
            continue;
        }
        entries.push(entry);
        if entries.len() >= limit {
            break;
        }
    }
    entries.reverse();
    entries
}

/// Prompt-ready context block for the latest artifacts; empty when none.
pub(crate) fn context(limit: usize) -> String {
    let Some(ledger) = ledger_path() else {
        return String::new();
    };
    context_from(&ledger, limit)
}

fn context_from(ledger: &Path, limit: usize) -> String {
    let entries = read_entries(ledger, limit);
    if entries.is_empty() {
        return String::new();
    }
    let mut text = String::from("最近产出文件（用户说“它”“刚才那个文件/表格”时优先指这里；修改前请用完整路径）：");
    for entry in entries {
        text.push_str(&format!(
            "\n- {}：{} · {}",
            entry.kind.label(),
            entry.title,
            entry.path.display()
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "wali-artifacts-{name}-{}-{}.jsonl",
            std::process::id(),
            now_ms()
        ))
    }

    fn touch(dir: &Path, name: &str) -> PathBuf {
        let file = dir.join(name);
        std::fs::write(&file, b"x").unwrap();
        file
    }

    #[test]
    fn context_lists_recent_artifacts_newest_last() {
        let dir = std::env::temp_dir().join(format!("wali-artifacts-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ledger = ledger("order");
        let sheet = touch(&dir, "资料.xlsx");
        let deck = touch(&dir, "介绍.pptx");
        append(
            &ledger,
            &Entry {
                kind: Kind::Excel,
                path: sheet.clone(),
                title: title_of(&sheet),
                at_ms: 1,
            },
        )
        .unwrap();
        append(
            &ledger,
            &Entry {
                kind: Kind::Slides,
                path: deck.clone(),
                title: title_of(&deck),
                at_ms: 2,
            },
        )
        .unwrap();
        let text = context_from(&ledger, 3);
        let sheet_at = text.find("资料.xlsx").expect("表格条目");
        let deck_at = text.find("介绍.pptx").expect("演示文稿条目");
        assert!(sheet_at < deck_at, "较早的在前：{text}");
        assert!(text.contains("表格：资料.xlsx · "));
        assert!(text.contains("演示文稿：介绍.pptx · "));
        let _ = std::fs::remove_file(&ledger);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_files_and_duplicates_do_not_reach_context() {
        let dir = std::env::temp_dir().join(format!("wali-artifacts-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ledger = ledger("gone");
        let sheet = touch(&dir, "报表.xlsx");
        let gone = dir.join("已删除.pptx");
        for (kind, path, at) in [
            (Kind::Excel, sheet.clone(), 1),
            (Kind::Slides, gone.clone(), 2),
            (Kind::Excel, sheet.clone(), 3),
        ] {
            append(
                &ledger,
                &Entry {
                    kind,
                    path: path.clone(),
                    title: title_of(&path),
                    at_ms: at,
                },
            )
            .unwrap();
        }
        let text = context_from(&ledger, 5);
        assert!(!text.contains("已删除"), "缺失文件不应出现在上下文：{text}");
        let lines = text.lines().filter(|line| line.contains("报表.xlsx")).count();
        assert_eq!(lines, 1, "同一文件只列一次：{text}");
        let _ = std::fs::remove_file(&ledger);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limit_keeps_the_newest_entries() {
        let dir = std::env::temp_dir().join(format!("wali-artifacts-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ledger = ledger("limit");
        let mut files = Vec::new();
        for index in 0..5 {
            let file = touch(&dir, &format!("文档{index}.txt"));
            append(
                &ledger,
                &Entry {
                    kind: Kind::Document,
                    path: file.clone(),
                    title: title_of(&file),
                    at_ms: index as u128,
                },
            )
            .unwrap();
            files.push(file);
        }
        let text = context_from(&ledger, 2);
        assert!(text.contains("文档4.txt") && text.contains("文档3.txt"), "{text}");
        assert!(!text.contains("文档0.txt") && !text.contains("文档2.txt"), "{text}");
        let listed = text.lines().filter(|line| line.starts_with("- ")).count();
        assert_eq!(listed, 2, "只列最新两条：{text}");
        let _ = std::fs::remove_file(&ledger);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_lines_are_ignored() {
        assert!(decode("not json").is_none());
        assert!(decode(r#"{"kind":"excel","path":"relative.xlsx"}"#).is_none());
        assert!(decode(r#"{"kind":"unknown","path":"/tmp/a.xlsx"}"#).is_none());
        let entry = decode(r#"{"kind":"slides","path":"/tmp/a.pptx","title":"a.pptx","at_ms":9}"#).expect("合法行");
        assert_eq!(entry.kind, Kind::Slides);
        assert_eq!(entry.at_ms, 9);
    }
}
