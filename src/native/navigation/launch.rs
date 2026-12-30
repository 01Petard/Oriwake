// [INPUT]: Resource和应用候选。
// [OUTPUT]: 切换前台应用，按指定编辑器或系统默认应用打开资源。
// [POS]: 由 native/navigation.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(in crate::native) unsafe fn local_route(&mut self, goal: &str) -> bool {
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
        lease: crate::desktop::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        if screen_locked() {
            return Err(locked_error());
        }
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let page: Obj = match baidu_query {
            Some(query) => {
                let page = crate::desktop::navigation::baidu_url(query);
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
                if !id.is_null() && matches!((*id).to_string().as_str(), "com.google.Chrome" | "com.apple.Safari") {
                    msg_send![app, bundleURL]
                } else {
                    msg_send![ws,URLForApplicationToOpenURL:page]
                }
            } else {
                let id = match name {
                    "Microsoft Edge" => "com.microsoft.edgemac",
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
    pub(in crate::native) unsafe fn open_resource(
        &mut self,
        resource: Resource,
        cancel: crate::task::Cancel,
        lease: crate::desktop::coordinator::ActionLease,
        reply: Reply,
    ) -> Result<(), &'static str> {
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let (path, page): (PathBuf, Obj) = match resource {
            Resource::Running(name) => {
                return self.switch_running(&name, true, cancel, lease, reply);
            }
            Resource::Web(address, browser) => (
                installed(browser)?,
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
            Resource::Editor(file, editor) => (
                editor_path(&editor)?,
                msg_send![class!(NSURL),fileURLWithPath:&*ns(file.to_str().ok_or("无法读取路径")?),isDirectory:Bool::new(file.is_dir())],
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
        lease: crate::desktop::coordinator::ActionLease,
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
    pub(in crate::native) unsafe fn switch(
        &mut self,
        name: &str,
        launch: bool,
        baidu_query: Option<&str>,
        cancel: crate::task::Cancel,
        lease: crate::desktop::coordinator::ActionLease,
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
        lease: crate::desktop::coordinator::ActionLease,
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
        let default_path = (name == DEFAULT_BROWSER).then(|| default_browser()).transpose()?;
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
            let id = if id.is_null() { String::new() } else { (*id).to_string() };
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
                if !file.is_null() && PathBuf::from((*file).to_string()).canonicalize().as_ref().ok() == Some(expected)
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
    pub(in crate::native) unsafe fn check_switch(&mut self, pid: i32) {
        let Some(target) = self.switching.as_mut() else {
            return;
        };
        if screen_locked() {
            let target = self.switching.take().unwrap();
            let _ = target.reply.send(Err(locked_error().into()));
            return;
        }
        if target.cancel.check().is_err() || target.cancel.lease_is_current(target.lease).unwrap_or(false) == false {
            let target = self.switching.take().unwrap();
            let _ = target
                .reply
                .send(Err("应用启动请求可能已提交，旧意图已取消，后续操作未执行".into()));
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
            && target.last_activation.is_none_or(|at| at.elapsed().as_millis() >= 250)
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
            if !window_ready && target.last_restore.is_none_or(|at| at.elapsed().as_millis() >= 400) {
                // 应用带着最小化窗口被拉到前台：核验等不到就绪，等截止报错
                // 只会让后续步骤全部被拒。主动还原一次（无可还原窗口时为空操作）。
                controls::observe::unminimize_windows(target.pid);
                target.last_restore = Some(Instant::now());
            }
        }
        let settled_front =
            !target.running_only || target.front_since.is_some_and(|at| at.elapsed().as_millis() >= 350);
        if front && settled_front && (!target.verify_window || window_ready) {
            let target = self.switching.take().unwrap();
            self.pid = pid;
            self.add(if target.launch { "已打开" } else { "已切换" }, &target.name);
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
            let timing = crate::diagnostics::performance::Span::new("foreground_switch");
            timing.record("blocked", foreground_diagnostics(target.pid));
            let _ = target.reply.send(Err(if front {
                "[BLOCKED_WINDOW_NOT_READY] 前台应用已切换，但目标窗口尚未就绪".into()
            } else {
                "[BLOCKED_WINDOW_NOT_READY] 未核实目标应用窗口，后续步骤未执行".into()
            }));
        }
    }
}
