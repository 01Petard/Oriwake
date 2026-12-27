use super::*;
use crate::navigation::{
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
    File(PathBuf),
    Folder(PathBuf),
    Web(String),
}
pub(super) struct Switch {
    pub pid: i32,
    cancel: crate::task::Cancel,
    lease: crate::coordinator::ActionLease,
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
    lease: crate::coordinator::ActionLease,
    committed: &mut bool,
) -> Result<(), String> {
    cancel.check()?;
    if *committed {
        return cancel.lease_is_current(lease).and_then(|current| {
            current
                .then_some(())
                .ok_or_else(|| "动作票据已失效".to_owned())
        });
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
    let process: Obj =
        msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:pid];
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

unsafe fn bundle_rank(
    path: &std::path::Path,
    key: &str,
    literal: &str,
    running_name: &str,
) -> Option<AppRank> {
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
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(""),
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
        return Err(
            "[BLOCKED_APP_NOT_FOUND] 未找到浏览器，请在系统设置中选择默认网页浏览器或指定应用名称",
        );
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

pub(super) const MISSING: &str =
    "[BLOCKED_APP_NOT_FOUND] 找不到匹配的已安装应用，请核对名称或安装位置";
pub(super) unsafe fn installed(name: &str) -> Result<PathBuf, &'static str> {
    if name == DEFAULT_BROWSER {
        return default_browser();
    }
    select_app(candidates(name)?)?.ok_or(MISSING)
}
pub(super) fn installed_names(keyword: &str) -> Vec<String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let mut matches = candidates(crate::navigation::app_label(keyword)).unwrap_or_default();
        matches.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        matches
            .into_iter()
            .filter_map(|(_, p)| {
                let stem = p.file_stem()?.to_str()?;
                let is_codex =
                    bundle_rank(&p, "com.openai.codex", "com.openai.codex", "").is_some();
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
    let mut folders = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(PathBuf::from(home).join("Applications"));
    }
    let mut seen = HashSet::new();
    let mut matches = Vec::new();
    let mut consider = |path: PathBuf| {
        if path.extension().is_none_or(|e| e != "app")
            || !path.join("Contents/Info.plist").is_file()
        {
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
impl App {
    pub(super) unsafe fn local_route(&mut self, goal: &str) -> bool {
        match route(goal) {
            Route::Other => return false,
            Route::Find(s) => {
                self.last_label = None;
                if s.is_empty() {
                    set(self.status, "请输入要定位的名称")
                } else {
                    self.literal(crate::task::Op::Find, s.into())
                }
            }
            Route::Mark(query) => {
                self.last_label = None;
                if self.demo.active {
                    set(self.status, "请先退出练习，再标注屏幕文字");
                    return true;
                }
                if self.video.is_none() {
                    self.literal(crate::task::Op::Mark, query.into())
                } else if query.is_empty() || query.chars().count() > 64 {
                    set(self.status, "请输入 1 到 64 个字符的目标文字")
                } else {
                    video::search(query.into());
                    self.query = Some(Instant::now());
                    set(self.status, "正在本机视频流中查找…")
                }
            }
            // Route::Sequence already cleared the local command guards, so a
            // parse failure means colloquial phrasing: fall back to the
            // planner, which still needs UI confirmation. Practice stays local.
            Route::Sequence => self.desktop(goal, !self.demo.active),
        }
        true
    }
    unsafe fn open_app(
        &mut self,
        name: &str,
        baidu_query: Option<&str>,
        cancel: crate::task::Cancel,
        lease: crate::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        if screen_locked() {
            return Err(locked_error());
        }
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let page: Obj = match baidu_query {
            Some(query) => {
                let page = crate::navigation::baidu_url(query);
                let url: Obj = msg_send![class!(NSURL),URLWithString:&*ns(page.as_str())];
                if url.is_null() {
                    return Err("无法构造百度页面地址");
                }
                url
            }
            None => NIL,
        };
        let path = if page.is_null() || name == DEFAULT_BROWSER {
            installed(name)?
        } else {
            let browser: Obj = if name == "浏览器" {
                let app: Obj = msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:self.pid];
                let id: *const NSString = if app.is_null() {
                    std::ptr::null()
                } else {
                    msg_send![app, bundleIdentifier]
                };
                if !id.is_null()
                    && matches!(
                        (*id).to_string().as_str(),
                        "com.google.Chrome" | "com.apple.Safari"
                    )
                {
                    msg_send![app, bundleURL]
                } else {
                    msg_send![ws,URLForApplicationToOpenURL:page]
                }
            } else {
                let id = match name {
                    "Google Chrome" => "com.google.Chrome",
                    "Safari" => "com.apple.Safari",
                    _ => return Err("未识别指定的浏览器"),
                };
                msg_send![ws,URLForApplicationWithBundleIdentifier:&*ns(id)]
            };
            browser_path(browser)?
        };
        self.launch_url(path, page, cancel, lease, reply)
    }
    pub(super) unsafe fn open_resource(
        &mut self,
        resource: Resource,
        cancel: crate::task::Cancel,
        lease: crate::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let (path, page): (PathBuf, Obj) = match resource {
            Resource::Running(name) => {
                return self.switch_running(&name, true, cancel, lease, reply);
            }
            Resource::Web(address) => (
                default_browser()?,
                msg_send![class!(NSURL),URLWithString:&*ns(&address)],
            ),
            Resource::Presentation(file) => (
                installed("Microsoft PowerPoint")?,
                msg_send![class!(NSURL),fileURLWithPath:&*ns(file.to_str().ok_or("无法读取文件名")?),isDirectory:Bool::NO],
            ),
            Resource::Workbook(file) => (
                installed("Microsoft Excel")?,
                msg_send![class!(NSURL),fileURLWithPath:&*ns(file.to_str().ok_or("无法读取文件名")?),isDirectory:Bool::NO],
            ),
            Resource::Document(file) => (
                installed("文本编辑")?,
                msg_send![class!(NSURL),fileURLWithPath:&*ns(file.to_str().ok_or("无法读取文件名")?),isDirectory:Bool::NO],
            ),
            Resource::File(file) => {
                if !file.is_file() {
                    return Err("文件不存在或不是普通文件");
                }
                let url: Obj = msg_send![class!(NSURL),fileURLWithPath:&*ns(file.to_str().ok_or("无法读取文件名")?),isDirectory:Bool::NO];
                let app: Obj = msg_send![ws,URLForApplicationToOpenURL:url];
                (browser_path(app)?, url)
            }
            Resource::Folder(folder) => (
                installed("访达")?,
                msg_send![class!(NSURL),fileURLWithPath:&*ns(folder.to_str().ok_or("无法读取目录名")?),isDirectory:Bool::YES],
            ),
        };
        if page.is_null() {
            return Err("无法创建资源地址");
        }
        self.launch_url(path, page, cancel, lease, reply)
    }
    unsafe fn launch_url(
        &mut self,
        path: PathBuf,
        page: Obj,
        cancel: crate::task::Cancel,
        lease: crate::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        if screen_locked() {
            return Err(locked_error());
        }
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let label = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("无法读取应用名")?
            .to_owned();
        let file = path.to_str().ok_or("无法读取应用路径")?;
        let url: Obj = msg_send![class!(NSURL),fileURLWithPath:&*ns(file),isDirectory:Bool::YES];
        let config: Obj = msg_send![class!(NSWorkspaceOpenConfiguration), configuration];
        let _: () = msg_send![config,setActivates:Bool::YES];
        let (tx, rx) = mpsc::channel();
        let completion = RcBlock::new(move |running: Obj, error: Obj| {
            let mut pid = 0i32;
            if !running.is_null() && error.is_null() {
                let actual: Obj = msg_send![running, bundleURL];
                if !actual.is_null() {
                    let p: *const NSString = msg_send![actual, path];
                    if !p.is_null()
                        && PathBuf::from((*p).to_string())
                            .canonicalize()
                            .is_ok_and(|actual| actual == path)
                    {
                        pid = msg_send![running, processIdentifier];
                    }
                }
            }
            let _ = tx.send(pid);
        });
        self.last_label = None;
        set(self.status, &format!("正在打开 {label}…"));
        let mut committed = false;
        commit_switch(&cancel, lease, &mut committed).map_err(|_| "动作已失效")?;
        self.switching = Some(Switch {
            pid: 0,
            cancel,
            lease,
            committed,
            launch: true,
            pending: Some(rx),
            name: label,
            reply,
            start: Instant::now(),
            last_activation: None,
            front_since: None,
            last_restore: None,
            running_only: false,
            verify_window: true,
        });
        if page.is_null() {
            let _: () = msg_send![ws,openApplicationAtURL:url,configuration:config,completionHandler:&*completion];
        } else {
            let pages: Obj = msg_send![class!(NSArray),arrayWithObject:page];
            let _: () = msg_send![ws,openURLs:pages,withApplicationAtURL:url,configuration:config,completionHandler:&*completion];
        }
        Ok(())
    }
    pub(super) unsafe fn switch(
        &mut self,
        name: &str,
        launch: bool,
        baidu_query: Option<&str>,
        cancel: crate::task::Cancel,
        lease: crate::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        if screen_locked() {
            return Err(locked_error());
        }
        if name.is_empty() || name.len() > 192 {
            return Err("请输入正在运行的应用全名");
        }
        if launch {
            return self.open_app(name, baidu_query, cancel, lease, reply);
        }
        self.switch_running(name, false, cancel, lease, reply)
    }

    unsafe fn switch_running(
        &mut self,
        name: &str,
        running_only: bool,
        cancel: crate::task::Cancel,
        lease: crate::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        if screen_locked() {
            return Err(locked_error());
        }
        if name.is_empty() || name.len() > 192 {
            return Err("请输入正在运行的应用全名");
        }
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let key = app_query(name).ok_or("请输入正在运行的应用名称")?;
        let literal = app_key(name);
        let default_path = (name == DEFAULT_BROWSER)
            .then(|| default_browser())
            .transpose()?;
        let items: Obj = msg_send![ws, runningApplications];
        let count: usize = msg_send![items, count];
        let mut matches = Vec::new();
        for i in 0..count {
            let app: Obj = msg_send![items,objectAtIndex:i];
            let pid: i32 = msg_send![app, processIdentifier];
            let policy: isize = msg_send![app, activationPolicy];
            if pid == std::process::id() as i32 || policy != 0 {
                continue;
            }
            let localized: *const NSString = msg_send![app, localizedName];
            let localized = if localized.is_null() {
                String::new()
            } else {
                (*localized).to_string()
            };
            let id: *const NSString = msg_send![app, bundleIdentifier];
            let id = if id.is_null() {
                String::new()
            } else {
                (*id).to_string()
            };
            // For a known bundle, the running application's identifier is
            // sufficient. Avoid opening every app's Info.plist on the UI
            // thread before switching to an exact target.
            if known_bundle(&key) && !id.is_empty() {
                if let Some(rank) = rank_app(&key, &id, &[]) {
                    matches.push((rank, (pid, app)));
                }
                continue;
            }
            let url: Obj = msg_send![app, bundleURL];
            let file: *const NSString = if url.is_null() {
                std::ptr::null()
            } else {
                msg_send![url, path]
            };
            if let Some(expected) = &default_path {
                if !file.is_null()
                    && PathBuf::from((*file).to_string())
                        .canonicalize()
                        .as_ref()
                        .ok()
                        == Some(expected)
                {
                    matches.push((AppRank::Bundle, (pid, app)));
                }
                continue;
            }
            let rank = rank_app(&key, &id, &[&localized]);
            let rank = if file.is_null() {
                rank
            } else {
                rank.max(bundle_rank(
                    &PathBuf::from((*file).to_string()),
                    &key,
                    &literal,
                    &localized,
                ))
            };
            if let Some(rank) = rank {
                matches.push((rank, (pid, app)));
            }
        }
        if running_only {
            matches.retain(|(rank, _)| *rank >= AppRank::Product);
        }
        let (pid, app) = match select_app(matches)? {
            None if running_only => {
                return Err("[BLOCKED_APP_NOT_FOUND] 未找到匹配的运行中应用，未启动新应用");
            }
            Some(found) => found,
            None => {
                // Not running: a human would just open it —「切换到备忘录」
                // with Notes closed means launch Notes, not an error.
                return self.open_app(name, None, cancel, lease, reply);
            }
        };
        let mut committed = false;
        if active() != pid {
            commit_switch(&cancel, lease, &mut committed).map_err(|_| "动作已失效")?;
            activate(app, running_only);
        }
        self.last_label = None;
        self.switching = Some(Switch {
            launch: false,
            running_only,
            cancel,
            lease,
            committed,
            pending: None,
            pid,
            name: name.into(),
            reply,
            start: Instant::now(),
            last_activation: Some(Instant::now()),
            front_since: None,
            last_restore: None,
            verify_window: true,
        });
        set(self.status, "正在确认前台应用…");
        Ok(())
    }
    pub(super) unsafe fn check_switch(&mut self, pid: i32) {
        let Some(target) = self.switching.as_mut() else {
            return;
        };
        if screen_locked() {
            let target = self.switching.take().unwrap();
            let _ = target.reply.send(Err(locked_error().into()));
            return;
        }
        if target.cancel.check().is_err()
            || target
                .cancel
                .lease_is_current(target.lease)
                .unwrap_or(false)
                == false
        {
            let target = self.switching.take().unwrap();
            let _ = target.reply.send(Err(
                "应用启动请求可能已提交，旧意图已取消，后续操作未执行".into()
            ));
            return;
        }
        if let Some(rx) = &target.pending {
            match rx.try_recv() {
                Ok(id) if id > 0 => {
                    target.pid = id;
                    target.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) if target.start.elapsed().as_secs() < 10 => return,
                _ => {
                    let target = self.switching.take().unwrap();
                    let _ = target.reply.send(Err(format!(
                        "[BLOCKED_WINDOW_NOT_READY] 系统未能打开或核实「{}」的窗口",
                        target.name
                    )));
                    return;
                }
            }
        }
        // openURLs with activates=YES can still leave the resolved app behind
        // another application (observed with Chrome). Once its exact PID is
        // known, request activation again and retry at a bounded rate until
        // the frontmost identity matches or the existing deadline expires.
        if target.pid > 0
            && pid != target.pid
            && target
                .last_activation
                .is_none_or(|at| at.elapsed().as_millis() >= 250)
        {
            let app: Obj = msg_send![
                class!(NSRunningApplication),
                runningApplicationWithProcessIdentifier:target.pid
            ];
            if !app.is_null() {
                let mut committed = target.committed;
                if commit_switch(&target.cancel, target.lease, &mut committed).is_err() {
                    let target = self.switching.take().unwrap();
                    let _ = target.reply.send(Err("动作票据已失效".into()));
                    return;
                }
                target.committed = committed;
                activate(app, target.running_only);
                target.last_activation = Some(Instant::now());
            }
        }
        let front = target.pid == pid;
        // During rapid switches macOS may transiently report the requested
        // PID and then restore the prior app. Wait for a continuous foreground
        // interval before handing a running window back to the executor.
        if !front {
            target.front_since = None;
        } else if target.running_only
            && target
                .front_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                .as_millis()
                < 350
            && target.start.elapsed().as_secs() < 4
        {
            return;
        }
        let mut window_ready = false;
        let mut window_problem = None;
        if front && target.verify_window {
            match controls::observe::window_available(target.pid) {
                Ok(true) => window_ready = true,
                Ok(false) => {}
                Err(e) => window_problem = Some(e),
            }
            if !window_ready
                && target
                    .last_restore
                    .is_none_or(|at| at.elapsed().as_millis() >= 400)
            {
                // 应用带着最小化窗口被拉到前台：核验等不到就绪，等截止报错
                // 只会让后续步骤全部被拒。主动还原一次（无可还原窗口时为空操作）。
                controls::observe::unminimize_windows(target.pid);
                target.last_restore = Some(Instant::now());
            }
        }
        let settled_front = !target.running_only
            || target
                .front_since
                .is_some_and(|at| at.elapsed().as_millis() >= 350);
        if front && settled_front && (!target.verify_window || window_ready) {
            let target = self.switching.take().unwrap();
            self.pid = pid;
            self.add(
                if target.launch {
                    "已打开"
                } else {
                    "已切换"
                },
                &target.name,
            );
            set(self.status, "前台应用和窗口已核实");
            if let Some(job) = self.job.as_mut() {
                job.pid = pid;
                let _ = target.reply.send(Ok(pid));
            }
        } else if let Some(error) = window_problem
            && matches!(window_problem_action(&error), WindowProblem::Terminal)
        {
            let target = self.switching.take().unwrap();
            let _ = target.reply.send(Err(error));
        } else if target.start.elapsed().as_secs() >= if target.launch { 10 } else { 4 } {
            let target = self.switching.take().unwrap();
            let timing = crate::performance::Span::new("foreground_switch");
            timing.record("blocked", foreground_diagnostics(target.pid));
            let _ = target.reply.send(Err(if front {
                "[BLOCKED_WINDOW_NOT_READY] 前台应用已切换，但目标窗口尚未就绪".into()
            } else {
                "[BLOCKED_WINDOW_NOT_READY] 未核实目标应用窗口，后续步骤未执行".into()
            }));
        }
    }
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

pub(super) fn chart_check() -> bool {
    super::cli_args().get(1).map(String::as_str) == Some("--check-excel-chart")
}
pub(super) fn excel_delivery_check() -> bool {
    super::cli_args().get(1).map(String::as_str) == Some("--check-browser-excel")
}

pub(super) fn test_dir() -> PathBuf {
    std::env::temp_dir().join(format!("wali-doc-check-{}", std::process::id()))
}
pub(super) fn test_chart_title() -> String {
    format!("上半年各渠道销量-{}", std::process::id())
}

#[cfg(test)]
mod switch_tests {
    use super::*;

    #[test]
    fn terminal_window_problems_stop_immediately_and_readiness_polls() {
        assert_eq!(
            window_problem_action("[BLOCKED_APP_NOT_FOUND] 目标应用已退出"),
            WindowProblem::Terminal
        );
        assert_eq!(
            window_problem_action("[BLOCKED_PERMISSION_AX] 需要辅助功能权限"),
            WindowProblem::Terminal
        );
        assert_eq!(
            window_problem_action("[BLOCKED_SCREEN_LOCKED] 屏幕已锁定"),
            WindowProblem::Terminal
        );
        assert_eq!(
            window_problem_action("[BLOCKED_WINDOW_NOT_READY] 暂无窗口"),
            WindowProblem::Wait
        );
    }

    #[test]
    fn only_an_explicit_locked_flag_is_locked() {
        assert!(screen_lock_state(Some(true)));
        assert!(!screen_lock_state(Some(false)));
        assert!(!screen_lock_state(None));
    }
}
// Use an isolated temporary Desktop so tests never alter the user's files.
pub(super) unsafe fn check_document(a: &mut App) {
    let dir = test_dir();
    std::fs::create_dir(&dir).unwrap();
    a.headless = true;
    a.demo.active = false;
    a.settings.speak_enabled = false;
    set(
        a.entry,
        if chart_check() {
            "打开 excel 做个漂亮的图表，任意数据"
        } else {
            "在我的电脑桌面打开一个能编辑的文件吧，在里边写一些内容，你随意写就行"
        },
    );
    a.handle(1);
    assert!(a.http.is_none() && a.job.is_some());
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 15 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    if chart_check() {
        let file = dir.join(format!("{}.xlsx", test_chart_title()));
        println!(
            "{} · {:?} · {} ms",
            file.display(),
            a.last_action,
            start.elapsed().as_millis()
        );
        assert!(
            file.is_file()
                && a.job.is_none()
                && a.last_action
                    .as_deref()
                    .is_some_and(|s| s.contains("已在 Microsoft Excel 打开")
                        || (!controls::ax_ready() && s.contains("已提交给 Microsoft Excel")))
        );
        return;
    }
    let file = dir.join("WaLi 随笔.txt");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        crate::document::SAMPLE
    );
    assert!(
        a.job.is_none() && text(a.status).contains("文本编辑已激活") && a.pid == active(),
        "{}",
        text(a.status)
    );
    println!("{} · {}", file.display(), text(a.status));
    if controls::ax_ready() {
        controls::pilot::verify_editor(a.pid, &file);
        let view = controls::observe::read(a.pid, &crate::task::Cancel::default(), true).unwrap();
        assert!(view.matches_text(crate::document::SAMPLE));
        assert!(!view.summary.contains("给未来的自己"));
        println!("TextEdit: focused field verified locally, value absent from model input");
    }
    let material = "## 本地测试资料\n\n- 搜索结果原文。\n";
    a.session.remember(
        "打开电脑浏览器，搜索WaLi测试样本。",
        &format!(
            "{}{}",
            crate::outcome::TaskOutcome::Completed.record_prefix(),
            material
        ),
    );
    a.submit("把资料保存到我的电脑桌面，新的 md".into());
    assert!(a.http.is_none() && a.job.as_ref().is_some_and(|job| !job.agent));
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 12 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    let saved = std::fs::read_to_string(dir.join("WaLi测试样本资料.md")).unwrap();
    assert_eq!(saved, material.trim());
    assert!(a.job.is_none() && text(a.status).contains("文本编辑已激活"));
    println!("previous search answer exported as Markdown without model or browser search");
}

// Explicit integration check. Exercise the same action as Return in the composer.
pub(super) unsafe fn check_open(a: &mut App, kind: &str) {
    let (command, name, expected) = match kind {
        "--check-open-excel" => {
            for (short, full) in [
                ("excel", "Microsoft Excel"),
                ("Word", "Microsoft Word"),
                ("PowerPoint", "Microsoft PowerPoint"),
                ("WebStorm", "WebStorm"),
            ] {
                if PathBuf::from(format!("/Applications/{full}.app")).exists() {
                    assert_eq!(installed(short).unwrap(), installed(full).unwrap());
                    assert_eq!(
                        installed_names(short).first().map(String::as_str),
                        Some(full)
                    );
                }
            }
            ("打开 excel", "Excel", Some("com.microsoft.excel"))
        }
        "--check-open-powerpoint" => (
            "打开 PowerPoint",
            "PowerPoint",
            Some("com.microsoft.powerpoint"),
        ),
        "--check-open-chrome" => (
            "打开 Google 浏览器",
            "Google 浏览器",
            Some("com.google.chrome"),
        ),
        "--check-open-codex" => ("打开 Codex", "Codex", Some("com.openai.codex")),
        "--check-open-browser" => ("打开我的浏览器", DEFAULT_BROWSER, None),
        "--check-doubao-desktop" => ("你好，打开电脑浏览器。", DEFAULT_BROWSER, None),
        "--check-open-waliapi" => ("你好打开瓦砾一片", "瓦砾一片", Some("waliapi")),
        _ => unreachable!(),
    };
    if kind == "--check-doubao-desktop" {
        use crate::realtime::doubao::VoiceEvent;
        a.headless = true;
        a.demo.active = false;
        a.settings.speak_enabled = false;
        a.doubao_event(VoiceEvent::UserStarted);
        a.doubao_event(VoiceEvent::UserDone(command.into()));
        assert!(a.job.is_none(), "最终转写不能绕过语音模型直接启动桌面任务");
        a.doubao_event(VoiceEvent::FunctionCall {
            call_id: "mismatched-check".into(),
            name: crate::realtime::doubao::TOOL_NAME.into(),
            arguments: r#"{"instruction":"打开另一个应用"}"#.into(),
        });
        assert!(a.job.is_none(), "工具参数与最终转写不一致时不能启动桌面任务");
        println!("豆包桌面入口已核验：无自动派发，拒绝不匹配工具调用");
        return;
    }
    assert_eq!(route(command), Route::Sequence);
    let path = installed(name).expect("应用未安装或名称不唯一");
    if let Some(expected) = expected {
        assert!(bundle_rank(&path, expected, expected, "").is_some());
    }
    if kind == "--check-open-waliapi" {
        assert_eq!(path, PathBuf::from("/Applications/WaLiAPI.app"));
    }
    if kind == "--check-open-codex" {
        assert_eq!(installed("ChatGPT").unwrap(), path);
        assert_eq!(installed("com.openai.codex").unwrap(), path);
        println!(
            "codex aliases verified: Codex = ChatGPT = com.openai.codex -> {}",
            path.display()
        );
    }
    a.headless = true;
    a.demo.active = false;
    a.settings.speak_enabled = false;
    if let Some(pcm) = super::cli_args()
        .get(2)
        .filter(|_| kind != "--check-open-chrome")
    {
        voice::check_spoken_open(a, &pcm, expected.unwrap_or(DEFAULT_BROWSER));
    } else {
        set(a.entry, command);
        a.handle(1);
    }
    assert!(a.job.is_some() && !a.session.busy && a.http.is_none());
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 12 {
        if kind == "--check-open-excel" {
            a.moving(10., 0.);
        }
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    println!(
        "local launch: {} ({} ms)",
        text(a.status),
        start.elapsed().as_millis()
    );
    assert!(
        a.job.is_none()
            && text(a.status).contains("已处理 1 步 · 0 步已核实 · 1 步仅确认提交")
            && a.pid == active()
    );
    let app: Obj =
        msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:a.pid];
    let url: Obj = msg_send![app, bundleURL];
    let file: *const NSString = msg_send![url, path];
    assert_eq!(
        PathBuf::from((*file).to_string()).canonicalize().unwrap(),
        path
    );
    println!("verified {} -> {}", command, path.display());
    if kind == "--check-open-browser" {
        a.submit("打开了吗？".into());
        a.submit("你是哪个，你个人".into());
        assert!(!a.session.busy && a.http.is_none() && a.job.is_none());
        let log: *const NSString = msg_send![a.log, string];
        let log = (*log).to_string();
        assert!(
            log.contains("上次已核实") && log.contains("Mac 桌面助手"),
            "{log}"
        );
        println!("verified local result and identity replies");
        a.check_proposal();
    }
}
