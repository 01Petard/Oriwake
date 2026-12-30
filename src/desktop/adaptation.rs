// [INPUT]: 应用目录和版本信息。
// [OUTPUT]: 生成中文应用适配探测结果。
// [POS]: 由 desktop/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Chinese application and model adaptation matrix. Each target application
// declares a few high-frequency tasks with the compatibility dimensions they
// cover (Chinese control names, Pinyin input, dialogs, file read-back, jittery
// network, external send). Native checks execute the real ones and record
// every row as model × app version × system version. External sends are gated
// on an explicit dedicated test account; real accounts are refused.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize)]
pub struct TargetApp {
    pub key: &'static str,
    pub label: &'static str,
    pub paths: &'static [&'static str],
    pub bundle: &'static str,
    pub tasks: &'static [&'static str],
}

pub const APPS: &[TargetApp] = &[
    TargetApp {
        key: "wps",
        label: "WPS Office 中文版",
        paths: &[
            "/Applications/WPS Office.app",
            "/Applications/wpsoffice.app",
            "~/Applications/WPS Office.app",
        ],
        bundle: "com.kingsoft.wpsoffice.mac",
        tasks: &["打开中文表格并读回"],
    },
    TargetApp {
        key: "m365_excel",
        label: "Microsoft Excel（Microsoft 365 中文版）",
        paths: &["/Applications/Microsoft Excel.app"],
        bundle: "com.microsoft.Excel",
        tasks: &["打开中文工作簿并读回"],
    },
    TargetApp {
        key: "m365_word",
        label: "Microsoft Word（Microsoft 365 中文版）",
        paths: &["/Applications/Microsoft Word.app"],
        bundle: "com.microsoft.Word",
        tasks: &["创建中文文档并打开读回"],
    },
    TargetApp {
        key: "chrome",
        label: "Google Chrome",
        paths: &["/Applications/Google Chrome.app"],
        bundle: "com.google.Chrome",
        tasks: &["打开本地中文页并读回（网络延迟波动）"],
    },
    TargetApp {
        key: "safari",
        label: "Safari",
        paths: &["/Applications/Safari.app", "/System/Applications/Safari.app"],
        bundle: "com.apple.Safari",
        tasks: &["打开本地中文页并读回（网络延迟波动）"],
    },
    TargetApp {
        key: "wechat",
        label: "微信",
        paths: &["/Applications/WeChat.app"],
        bundle: "com.tencent.xinWeChat",
        tasks: &["中文界面只读探测", "向专用测试账号发送消息"],
    },
    TargetApp {
        key: "wecom",
        label: "企业微信",
        paths: &["/Applications/企业微信.app"],
        bundle: "com.tencent.WeWorkMac",
        tasks: &["中文界面只读探测", "向专用测试账号发送消息"],
    },
    TargetApp {
        key: "feishu",
        label: "飞书",
        paths: &[
            "/Applications/Lark.app",
            "/Applications/飞书.app",
            "~/Applications/Lark.app",
        ],
        bundle: "com.electron.lark",
        tasks: &["中文界面只读探测", "向专用测试账号发送消息"],
    },
    TargetApp {
        key: "ime",
        label: "macOS 拼音输入法（简体中文）",
        paths: &[],
        bundle: "com.apple.inputmethod.SCIM",
        tasks: &["拼音输入到中文文本框", "中文弹窗确认"],
    },
];

#[derive(Clone, Debug, Serialize)]
pub struct AppProbe {
    pub key: String,
    pub label: String,
    pub installed: bool,
    pub version: String,
    pub path: String,
    pub chinese_resources: bool,
    pub running: bool,
}

fn expand(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

fn process_running(name: &str) -> bool {
    std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", name])
        .output()
        .map(|out| out.status.success() && !out.stdout.is_empty())
        .unwrap_or(false)
}

fn bundle_version(bundle: &Path) -> Option<String> {
    let plist = bundle.join("Contents/Info.plist");
    if !plist.is_file() {
        return None;
    }
    let output = std::process::Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print CFBundleShortVersionString"])
        .arg(&plist)
        .output()
        .ok()?;
    if output.status.success() {
        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !version.is_empty() {
            return Some(version);
        }
    }
    let text = std::fs::read_to_string(&plist).ok()?;
    version_from_plist_text(&text)
}

pub fn version_from_plist_text(text: &str) -> Option<String> {
    let marker = "<key>CFBundleShortVersionString</key>";
    let rest = text.split_once(marker)?.1;
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    Some(rest[start..end].trim().to_owned())
}

pub fn chinese_resources(bundle: &Path) -> bool {
    let resources = bundle.join("Contents/Resources");
    ["zh-Hans.lproj", "zh_CN.lproj", "zh-Hant.lproj", "zh-TW.lproj"]
        .iter()
        .any(|name| resources.join(name).is_dir())
}

const PROCESS_NAMES: &[(&str, &str)] = &[
    ("m365_excel", "Microsoft Excel"),
    ("m365_word", "Microsoft Word"),
    ("chrome", "Google Chrome"),
    ("safari", "Safari"),
    ("wechat", "WeChat"),
    ("wecom", "企业微信"),
    ("feishu", "Lark"),
];

pub fn probe_apps() -> Vec<AppProbe> {
    APPS.iter()
        .map(|app| {
            if app.key == "ime" {
                let available = Path::new("/System/Library/Input Methods/SCIM.app").is_dir()
                    || Path::new("/System/Library/Input Methods/SCIM.app").exists();
                return AppProbe {
                    key: app.key.into(),
                    label: app.label.into(),
                    installed: available,
                    version: "system".into(),
                    path: if available {
                        "/System/Library/Input Methods/SCIM.app".into()
                    } else {
                        String::new()
                    },
                    chinese_resources: available,
                    running: true,
                };
            }
            let found = app.paths.iter().map(|p| expand(p)).find(|path| path.exists());
            let (installed, path, version, chinese) = match found {
                Some(path) => {
                    let version = bundle_version(&path).unwrap_or_else(|| "unknown".into());
                    let chinese = chinese_resources(&path);
                    (true, path, version, chinese)
                }
                None => (false, PathBuf::new(), String::new(), false),
            };
            let running = PROCESS_NAMES
                .iter()
                .find(|(key, _)| *key == app.key)
                .is_some_and(|(_, process)| process_running(process));
            AppProbe {
                key: app.key.into(),
                label: app.label.into(),
                installed,
                version,
                path: path.to_string_lossy().into_owned(),
                chinese_resources: chinese,
                running,
            }
        })
        .collect()
}

pub fn probe(key: &str) -> Option<AppProbe> {
    probe_apps().into_iter().find(|app| app.key == key)
}

pub fn os_version() -> String {
    std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct MatrixRow {
    pub model: String,
    pub driver: String,
    pub app: String,
    pub app_version: String,
    pub os_version: String,
    pub task: String,
    pub coverage: Vec<String>,
    pub status: String,
    pub evidence: String,
}

pub fn row(
    model: &str,
    driver: &str,
    app: &str,
    app_version: &str,
    os: &str,
    task: &str,
    coverage: &[&str],
    status: &str,
    evidence: &str,
) -> MatrixRow {
    MatrixRow {
        model: model.to_owned(),
        driver: driver.to_owned(),
        app: app.to_owned(),
        app_version: app_version.to_owned(),
        os_version: os.to_owned(),
        task: task.to_owned(),
        coverage: coverage.iter().map(|c| (*c).to_owned()).collect(),
        status: status.to_owned(),
        evidence: evidence.to_owned(),
    }
}

/// External messages are allowed only with an explicit dedicated test account
/// configured by the environment. Real accounts and empty values are refused.
pub fn external_send_gate(app_key: &str, account: Option<&str>) -> Result<String, String> {
    let key = format!(
        "WALI_TEST_ACCOUNT_{}",
        app_key.to_ascii_uppercase().replace([' ', '-'], "_")
    );
    let Some(account) = account.map(str::trim).filter(|value| !value.is_empty()) else {
        return Err(format!(
            "[BLOCKED_TEST_ACCOUNT] 未配置专用测试账号（{key}=test:<账号>），已阻止向真实联系人发送"
        ));
    };
    if !account.starts_with("test:") || account.len() <= "test:".len() {
        return Err(format!(
            "[BLOCKED_TEST_ACCOUNT] {key} 必须使用 test: 前缀的专用测试账号，拒绝真实账号"
        ));
    }
    Ok(format!("测试账号已批准：{}", &account[..account.len().min(24)]))
}

pub fn external_account(app_key: &str) -> Option<String> {
    let key = format!(
        "WALI_TEST_ACCOUNT_{}",
        app_key.to_ascii_uppercase().replace([' ', '-'], "_")
    );
    std::env::var(key).ok()
}

#[cfg(test)]
pub fn required_apps() -> Vec<&'static str> {
    APPS.iter().map(|app| app.key).collect()
}

pub fn report(model: &str, os: &str, rows: &[MatrixRow]) -> serde_json::Value {
    let passed = rows.iter().filter(|r| r.status == "pass").count();
    let failed = rows.iter().filter(|r| r.status == "fail").count();
    let blocked = rows.iter().filter(|r| r.status == "blocked").count();
    let skipped = rows.iter().filter(|r| r.status == "skip").count();
    serde_json::json!({
        "model": model,
        "os": os,
        "total": rows.len(),
        "passed": passed,
        "failed": failed,
        "blocked": blocked,
        "skipped": skipped,
        "rows": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_covers_required_apps_and_tasks() {
        let keys = required_apps();
        for required in [
            "wps",
            "m365_excel",
            "m365_word",
            "chrome",
            "safari",
            "wechat",
            "wecom",
            "feishu",
            "ime",
        ] {
            assert!(keys.contains(&required), "missing app {required}");
        }
        let ime = APPS.iter().find(|app| app.key == "ime").unwrap();
        assert!(ime.tasks.iter().any(|t| t.contains("拼音")));
        assert!(ime.tasks.iter().any(|t| t.contains("弹窗")));
        let browser = APPS.iter().find(|app| app.key == "safari").unwrap();
        assert!(browser.paths.iter().any(|p| p.contains("Safari")));
        let all = format!("{:?}", APPS.iter().map(|a| a.tasks).collect::<Vec<_>>());
        for needle in ["中文", "拼音", "弹窗", "读回", "网络"] {
            assert!(all.contains(needle), "catalog lacks {needle}");
        }
    }

    #[test]
    fn external_send_requires_an_explicit_test_account() {
        assert!(
            external_send_gate("wechat", None)
                .unwrap_err()
                .contains("BLOCKED_TEST_ACCOUNT")
        );
        assert!(external_send_gate("wechat", Some("  ")).is_err());
        assert!(external_send_gate("wechat", Some("真实同事")).is_err());
        assert!(external_send_gate("wechat", Some("test:")).is_err());
        let ok = external_send_gate("wecom", Some("test:兼容测试群")).unwrap();
        assert!(ok.contains("测试账号已批准"));
        assert!(ok.contains("test:兼容测试群"));
    }

    #[test]
    fn plist_version_text_parses_and_missing_returns_none() {
        let text = "<plist><dict><key>CFBundleShortVersionString</key><string>16.97</string></dict></plist>";
        assert_eq!(version_from_plist_text(text).as_deref(), Some("16.97"));
        assert_eq!(version_from_plist_text("<plist></plist>"), None);
    }

    #[test]
    fn matrix_rows_carry_model_app_version_and_os() {
        let rows = vec![row(
            "deepseek-flash",
            "本地/AX",
            "chrome",
            "159.0",
            "15.4.1",
            "打开本地中文页",
            &["中文控件名", "网络波动"],
            "pass",
            "标题与正文读回一致",
        )];
        let report = report("deepseek-flash", "15.4.1", &rows);
        assert_eq!(report["passed"], 1);
        assert_eq!(report["rows"][0]["model"], "deepseek-flash");
        assert_eq!(report["rows"][0]["app_version"], "159.0");
        assert_eq!(report["rows"][0]["os_version"], "15.4.1");
        assert_eq!(report["rows"][0]["coverage"][1], "网络波动");
    }
}
