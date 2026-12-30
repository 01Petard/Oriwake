// [INPUT]: 应用目录与系统窗口状态。
// [OUTPUT]: 解析本机应用和可用编辑器，判断切换条件。
// [POS]: 连接应用匹配规则与系统启动请求。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use crate::desktop::navigation::{
    AppRank, DEFAULT_BROWSER, Route, app_key, app_query, known_bundle, rank_app, route, select_app,
};
use std::collections::HashSet;
use std::path::PathBuf;
pub(super) type Reply = Sender<Result<i32, String>>;
pub(super) enum Resource {
    Running(String),
    Document(PathBuf),
    Workbook(PathBuf),
    Presentation(PathBuf),
    Editor(PathBuf, String),
    File(PathBuf),
    Folder(PathBuf),
    Web(String, &'static str),
}
pub(super) struct Switch {
    pub pid: i32,
    cancel: crate::task::Cancel,
    lease: crate::desktop::coordinator::ActionLease,
    committed: bool,
    pending: Option<Receiver<i32>>,
    launch: bool,
    name: String,
    reply: Reply,
    start: Instant,
    last_activation: Option<Instant>,
    front_since: Option<Instant>,
    // 上次尝试还原最小化窗口的时间：activate 不会还原 Dock 里的最小化窗口，
    // 等待就绪期间按节奏主动执行 AXDeminiaturize，而不是等到截止直接报错。
    last_restore: Option<Instant>,
    running_only: bool,
    verify_window: bool,
}

unsafe fn activate(app: Obj, running_only: bool) {
    let own: Obj = msg_send![class!(NSApplication), sharedApplication];
    let _: () = msg_send![own,yieldActivationToApplication:app];
    // activateIgnoringOtherApps: the request often comes from a background
    // process, and without the flag macOS refuses to steal focus from the
    // active app. A false return is not conclusive; the caller verifies the
    // frontmost PID and retries at a bounded rate.
    let _: Bool = msg_send![app,activateWithOptions:2usize];
    if running_only {
        let pid: i32 = msg_send![app, processIdentifier];
        controls::request_frontmost(pid);
        return;
    }
    // Reinforce with LaunchServices (the `open -a` path): plain activate()
    // is refused for some apps even with the ignoring-other-apps flag.
    let bundle: Obj = msg_send![app, bundleURL];
    if !bundle.is_null() {
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let config: Obj = msg_send![class!(NSWorkspaceOpenConfiguration), configuration];
        let _: () = msg_send![
            ws,
            openApplicationAtURL: bundle,
            configuration: config,
            completionHandler: NIL
        ];
    }
}

fn commit_switch(
    cancel: &crate::task::Cancel,
    lease: crate::desktop::coordinator::ActionLease,
    committed: &mut bool,
) -> Result<(), String> {
    cancel.check()?;
    if *committed {
        return cancel
            .lease_is_current(lease)
            .and_then(|current| current.then_some(()).ok_or_else(|| "动作票据已失效".to_owned()));
    }
    cancel.mark_dispatched(lease)?;
    *committed = true;
    Ok(())
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> Obj;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Obj);
}

fn screen_lock_state(value: Option<bool>) -> bool {
    value == Some(true)
}

// A locked console cannot activate an application or expose a usable front
// window. Detect it directly instead of spending the normal launch deadline
// retrying an activation that macOS will refuse.
pub(super) unsafe fn screen_locked() -> bool {
    let session = CGSessionCopyCurrentDictionary();
    if session.is_null() {
        return false;
    }
    let key = ns("CGSSessionScreenIsLocked");
    let value: Obj = msg_send![session, objectForKey:Retained::as_ptr(&key)];
    let locked = if value.is_null() {
        None
    } else {
        let flag: Bool = msg_send![value, boolValue];
        Some(flag.as_bool())
    };
    CFRelease(session);
    screen_lock_state(locked)
}

fn locked_error() -> &'static str {
    "[BLOCKED_SCREEN_LOCKED] 屏幕已锁定，解锁后重试"
}

pub(super) unsafe fn running_name(pid: i32) -> Option<String> {
    let process: Obj = msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:pid];
    if process.is_null() {
        return None;
    }
    let name: *const NSString = msg_send![process, localizedName];
    (!name.is_null()).then(|| (*name).to_string())
}

// No window titles or document contents are needed for app discovery.
pub(super) fn running_apps() -> String {
    objc2::rc::autoreleasepool(|_| unsafe {
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let items: Obj = msg_send![ws, runningApplications];
        let count: usize = msg_send![items, count];
        let front = active();
        let mut apps = Vec::new();
        for i in 0..count {
            let app: Obj = msg_send![items, objectAtIndex:i];
            let pid: i32 = msg_send![app, processIdentifier];
            let policy: isize = msg_send![app, activationPolicy];
            if policy != 0 || pid == std::process::id() as i32 {
                continue;
            }
            if let Some(name) = running_name(pid) {
                apps.push(serde_json::json!({"name": name, "frontmost": pid == front}));
            }
        }
        apps.sort_by_key(|app| app["frontmost"] != true);
        serde_json::json!({"running": apps}).to_string()
    })
}

unsafe fn bundle_rank(path: &std::path::Path, key: &str, literal: &str, running_name: &str) -> Option<AppRank> {
    let file = path.to_str()?;
    let bundle: Obj = msg_send![class!(NSBundle),bundleWithPath:&*ns(file)];
    if bundle.is_null() {
        return None;
    }
    let string = |value: Obj| {
        if value.is_null() {
            return String::new();
        }
        let valid: Bool = msg_send![value,isKindOfClass:class!(NSString)];
        if valid.as_bool() {
            (*(value as *const NSString)).to_string()
        } else {
            String::new()
        }
    };
    let value = |key: &str| {
        let value: Obj = msg_send![bundle,objectForInfoDictionaryKey:&*ns(key)];
        string(value)
    };
    let values = |key: &str| -> Vec<String> {
        let raw: Obj = msg_send![bundle,objectForInfoDictionaryKey:&*ns(key)];
        if raw.is_null() {
            return Vec::new();
        }
        let as_string = |value: Obj| {
            if value.is_null() {
                return String::new();
            }
            let valid: Bool = msg_send![value,isKindOfClass:class!(NSString)];
            if valid.as_bool() {
                (*(value as *const NSString)).to_string()
            } else {
                String::new()
            }
        };
        let one = as_string(raw);
        if !one.is_empty() {
            return vec![one];
        }
        let is_array: Bool = msg_send![raw,isKindOfClass:class!(NSArray)];
        if !is_array.as_bool() {
            return Vec::new();
        }
        let count: usize = msg_send![raw, count];
        (0..count.min(32))
            .map(|i| {
                let item: Obj = msg_send![raw,objectAtIndex:i];
                as_string(item)
            })
            .filter(|item| !item.is_empty())
            .collect()
    };
    let id = value("CFBundleIdentifier");
    if known_bundle(key) || key == "com.apple.textedit" {
        return rank_app(key, &id, &[]);
    }
    let manager: Obj = msg_send![class!(NSFileManager), defaultManager];
    let display: Obj = msg_send![manager,displayNameAtPath:&*ns(file)];
    let display = string(display);
    let local_name = value("CFBundleDisplayName");
    let bundle_name = value("CFBundleName");
    let executable = value("CFBundleExecutable");
    let mut names = [
        path.file_stem().and_then(|stem| stem.to_str()).unwrap_or(""),
        display.as_str(),
        local_name.as_str(),
        bundle_name.as_str(),
        executable.as_str(),
        running_name,
    ]
    .into_iter()
    .filter(|name| !name.is_empty())
    .map(str::to_owned)
    .collect::<Vec<_>>();
    // The official Codex app is named ChatGPT.app on disk but declares its
    // real identity through these standard Info.plist fields. Consult them
    // for every bundle, without treating an unrelated similar display name
    // as an alias.
    names.extend(values("CFBundleAlternateNames"));
    let signing = value("BundleSigningBaseName");
    if !signing.is_empty() {
        names.push(signing);
    }
    names.extend(values("MDItemKeywords"));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    rank_app(key, &id, &names).max(rank_app(literal, &id, &names))
}

unsafe fn browser_path(browser: Obj) -> Result<PathBuf, &'static str> {
    if browser.is_null() {
        return Err("[BLOCKED_APP_NOT_FOUND] 未找到浏览器，请在系统设置中选择默认网页浏览器或指定应用名称");
    }
    let file: *const NSString = msg_send![browser, path];
    if file.is_null() {
        return Err("[BLOCKED_APP_NOT_FOUND] 无法读取浏览器路径");
    }
    PathBuf::from((*file).to_string())
        .canonicalize()
        .map_err(|_| "[BLOCKED_APP_NOT_FOUND] 无法找到浏览器")
}

// Only ask Launch Services for the HTTPS handler. Never open the probe URL.
unsafe fn default_browser() -> Result<PathBuf, &'static str> {
    let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
    let probe: Obj = msg_send![class!(NSURL),URLWithString:&*ns("https://example.com/")];
    browser_path(msg_send![ws,URLForApplicationToOpenURL:probe])
}

pub(super) const MISSING: &str = "[BLOCKED_APP_NOT_FOUND] 找不到匹配的已安装应用，请核对名称或安装位置";
pub(super) unsafe fn installed(name: &str) -> Result<PathBuf, &'static str> {
    if name == DEFAULT_BROWSER {
        return default_browser();
    }
    select_app(candidates(name)?)?.ok_or(MISSING)
}
// 编辑器仅按注册的包标识解析，避免模糊名称命中其他应用。
const EDITORS: &[(&str, &str)] = &[
    ("IntelliJ IDEA", "com.jetbrains.intellij"),
    ("IntelliJ IDEA CE", "com.jetbrains.intellij.ce"),
    ("Visual Studio Code", "com.microsoft.VSCode"),
    ("Cursor", "com.todesktop.230313mzl4w4u92"),
    ("Xcode", "com.apple.dt.Xcode"),
    ("WebStorm", "com.jetbrains.WebStorm"),
    ("PyCharm", "com.jetbrains.pycharm"),
    ("Zed", "dev.zed.Zed"),
];
unsafe fn editor_path(name: &str) -> Result<PathBuf, &'static str> {
    let (_, id) = EDITORS
        .iter()
        .find(|(label, _)| label.eq_ignore_ascii_case(name))
        .ok_or("请先用 find_apps 查询 IDE 并选择返回的编辑器名称")?;
    let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
    let url: Obj = msg_send![ws,URLForApplicationWithBundleIdentifier:&*ns(id)];
    let path = browser_path(url).map_err(|_| "未找到指定的本机编辑器")?;
    let bundle: Obj = msg_send![class!(NSBundle),bundleWithURL:url];
    if bundle.is_null() {
        return Err("编辑器应用包无效");
    }
    let actual: *const NSString = msg_send![bundle, bundleIdentifier];
    if actual.is_null() || !(*actual).to_string().eq_ignore_ascii_case(id) {
        return Err("编辑器标识与目标不一致");
    }
    Ok(path)
}
pub(super) fn installed_names(keyword: &str) -> Vec<String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        if keyword.trim().eq_ignore_ascii_case("IDE") {
            return EDITORS
                .iter()
                .filter(|(name, _)| editor_path(name).is_ok())
                .map(|(name, _)| name.to_string())
                .collect();
        }
        let mut matches = candidates(crate::desktop::navigation::app_label(keyword)).unwrap_or_default();
        matches.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        matches
            .into_iter()
            .filter_map(|(_, p)| {
                let stem = p.file_stem()?.to_str()?;
                let is_codex = bundle_rank(&p, "com.openai.codex", "com.openai.codex", "").is_some();
                Some(if is_codex {
                    format!("{stem}（Codex，com.openai.codex）")
                } else {
                    stem.to_owned()
                })
            })
            .collect()
    })
}
unsafe fn candidates(name: &str) -> Result<Vec<(AppRank, PathBuf)>, &'static str> {
    let key = if name.is_empty() {
        String::new()
    } else {
        app_query(name).ok_or("请输入应用名称")?
    };
    let literal = app_key(name);
    let mut folders = vec![PathBuf::from("/Applications"), PathBuf::from("/System/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(PathBuf::from(home).join("Applications"));
    }
    let mut seen = HashSet::new();
    let mut matches = Vec::new();
    let mut consider = |path: PathBuf| {
        if path.extension().is_none_or(|e| e != "app") || !path.join("Contents/Info.plist").is_file() {
            return;
        }
        if let Ok(path) = path.canonicalize()
            && seen.insert(path.clone())
            && let Some(rank) = if key.is_empty() {
                Some(AppRank::Contains)
            } else {
                bundle_rank(&path, &key, &literal, "")
            }
        {
            matches.push((rank, path));
        }
    };
    if key.contains('.') {
        let id = match key.as_str() {
            "com.microsoft.edgemac" => "com.microsoft.edgemac",
            "com.jetbrains.intellij" => "com.jetbrains.intellij",
            "com.google.chrome" => "com.google.Chrome",
            "com.apple.safari" => "com.apple.Safari",
            "com.apple.calculator" => "com.apple.calculator",
            "com.apple.finder" => "com.apple.finder",
            "com.apple.textedit" => "com.apple.TextEdit",
            "com.tencent.xinwechat" => "com.tencent.xinWeChat",
            "com.tencent.weworkmac" => "com.tencent.WeWorkMac",
            "com.apple.preview" => "com.apple.Preview",
            "com.apple.quicklookui" => "com.apple.quicklook.ui.helper",
            "com.apple.activitymonitor" => "com.apple.ActivityMonitor",
            "com.apple.terminal" => "com.apple.Terminal",
            "com.microsoft.vscode" => "com.microsoft.VSCode",
            "com.jetbrains.webstorm" => "com.jetbrains.WebStorm",
            "com.openai.codex" => "com.openai.codex",
            _ => name.trim(),
        };
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let url: Obj = msg_send![ws,URLForApplicationWithBundleIdentifier:&*ns(id)];
        if !url.is_null() {
            let file: *const NSString = msg_send![url, path];
            if !file.is_null() {
                consider(PathBuf::from((*file).to_string()));
            }
        }
    }
    if key == "com.apple.finder" {
        consider(PathBuf::from("/System/Library/CoreServices/Finder.app"));
    }
    // Inspect one level of vendor folders. Never descend into an app package.
    for root in folders {
        let Ok(items) = std::fs::read_dir(root) else {
            continue;
        };
        for item in items.flatten() {
            let path = item.path();
            if path.extension().is_some_and(|e| e == "app") {
                consider(path);
            } else if item.file_type().is_ok_and(|t| t.is_dir())
                && !item.file_name().to_string_lossy().starts_with('.')
                && let Ok(children) = std::fs::read_dir(path)
            {
                for child in children.flatten() {
                    consider(child.path())
                }
            }
        }
    }
    Ok(matches)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowProblem {
    Terminal,
    Wait,
}

fn window_problem_action(error: &str) -> WindowProblem {
    if error.starts_with("[BLOCKED_APP_NOT_FOUND]")
        || error.starts_with("[BLOCKED_SCREEN_LOCKED]")
        || error.starts_with("[BLOCKED_PERMISSION_AX]")
        || error.starts_with("[BLOCKED_PERMISSION_SCREEN]")
    {
        WindowProblem::Terminal
    } else {
        WindowProblem::Wait
    }
}

mod app_checks;
mod launch;
pub(in crate::native) use app_checks::*;
