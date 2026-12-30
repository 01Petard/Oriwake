// [INPUT]: 任务终态和耗时。
// [OUTPUT]: 按环境配置写入验收记录。
// [POS]: 由 diagnostics/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! One machine-readable line per finished task, for the unified acceptance
//! run (`scripts/acceptance.py`).
//!
//! Written synchronously: the acceptance process ends with `exit(0)` as soon as
//! the last task closes, so a queued background logger would lose exactly the
//! record the report is built from. Disabled unless `WALI_ACCEPTANCE_LOG` is
//! set, so normal app runs never grow an extra file.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::desktop::outcome::TaskOutcome;

fn log_path() -> Option<PathBuf> {
    std::env::var_os("WALI_ACCEPTANCE_LOG")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Appends the closing record of one task. Never records the goal text or any
/// page content: the acceptance report joins those from its own task manifest.
pub(crate) fn record(outcome: TaskOutcome, duration_ms: u64) {
    if let Some(path) = log_path() {
        append(&path, outcome, duration_ms);
    }
}

fn append(path: &Path, outcome: TaskOutcome, duration_ms: u64) {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = json!({
        "outcome": outcome.code(),
        "label": outcome.label(),
        "title": outcome.title(),
        "duration_ms": duration_ms,
        "at_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
    });
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_one_parseable_line_per_task() {
        let path = std::env::temp_dir().join(format!(
            "wali-acceptance-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        append(&path, TaskOutcome::Completed, 120);
        append(&path, TaskOutcome::TakenOver, 45);
        let text = std::fs::read_to_string(&path).unwrap();
        let rows: Vec<serde_json::Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let _ = std::fs::remove_file(&path);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["outcome"], "completed");
        assert_eq!(rows[0]["duration_ms"], 120);
        assert_eq!(rows[1]["outcome"], "taken_over");
        assert_eq!(rows[1]["label"], "Oriwake · 已接管");
    }
}
