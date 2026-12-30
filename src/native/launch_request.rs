// [INPUT]: LaunchServices启动请求。
// [OUTPUT]: 读取并过滤命令参数与环境项。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! One-shot local request file so automated acceptance can drive the app
//! through LaunchServices (the identity macOS grants Accessibility to).
//! Spawning the binary directly from a terminal or an IDE attributes TCC
//! permission to the parent process, and `open --args` is not reliable
//! across GUI/non-GUI sessions, so the request carries argv, the two log
//! paths and a stdout redirect instead.
//!
//! The hook only accepts a regular file owned by the current user, readable
//! by nobody else, and is deleted as soon as it is read. Arguments must be
//! `--`-prefixed CLI modes; environment keys are limited to the two log
//! variables below.

use std::path::PathBuf;

use std::os::unix::fs::MetadataExt;

pub(super) const REQUEST_PATH: &str = "/tmp/wali-skydive-request.json";
const ENV_KEYS: [&str; 2] = ["WALI_PERF_LOG", "WALI_ACCEPTANCE_LOG"];

unsafe extern "C" {
    fn geteuid() -> u32;
}

pub(super) struct Request {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub stdout: Option<String>,
}

pub(super) fn take() -> Option<Request> {
    let path = PathBuf::from(REQUEST_PATH);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mine = unsafe { geteuid() } == meta.uid();
    if !mine || meta.mode() & 0o077 != 0 {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    parse(&text)
}

fn parse(text: &str) -> Option<Request> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let args: Vec<String> = value
        .get("args")?
        .as_array()?
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect();
    // The first argument selects a CLI mode; later ones are its parameters.
    if args.is_empty() || !args[0].starts_with("--") {
        return None;
    }
    let env = value
        .get("env")
        .and_then(|item| item.as_object())
        .map(|map| {
            map.iter()
                .filter(|(key, _)| ENV_KEYS.contains(&key.as_str()))
                .filter_map(|(key, item)| item.as_str().map(|value| (key.clone(), value.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let stdout = value.get("stdout").and_then(|item| item.as_str()).map(str::to_string);
    Some(Request { args, env, stdout })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_requests_not_opening_with_a_mode() {
        assert!(parse(r#"{"args":["--run","/tmp/r","go"]}"#).is_some());
        assert!(parse(r#"{"args":["/etc/passwd","--run"]}"#).is_none());
        assert!(parse(r#"{"args":[]}"#).is_none());
        assert!(parse("not json").is_none());
    }

    #[test]
    fn keeps_only_known_env_keys() {
        let request = parse(
            r#"{"args":["--check-presentation"],"env":{"WALI_ACCEPTANCE_LOG":"/tmp/a","DYLD_INSERT_LIBRARIES":"/tmp/x"}}"#,
        )
        .expect("合法请求");
        assert_eq!(request.env, vec![("WALI_ACCEPTANCE_LOG".into(), "/tmp/a".into())]);
    }
}
