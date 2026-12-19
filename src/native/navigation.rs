use super::*;
use crate::navigation::{Route, app_key, app_query, route};
use std::path::PathBuf;
pub(super) type Reply = Sender<Result<i32, String>>;
pub(super) struct Switch {
    pub pid: i32,
    pending: Option<Receiver<i32>>,
    launch: bool,
    name: String,
    reply: Reply,
    start: Instant,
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

fn installed(name: &str) -> Result<PathBuf, &'static str> {
    let key = app_query(name).ok_or("请输入应用名称，不支持路径或网址")?;
    let mut folders = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(PathBuf::from(home).join("Applications"))
    }
    let mut found = None;
    for root in folders {
        for dir in [root.join("Utilities"), root] {
            let Ok(items) = std::fs::read_dir(dir) else {
                continue;
            };
            for item in items.flatten() {
                let path = item.path();
                if path.extension().is_some_and(|e| e == "app")
                    && path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| app_key(s) == key)
                    && !path.is_symlink()
                    && path.join("Contents/Info.plist").is_file()
                {
                    if found.is_some() {
                        return Err("存在同名应用，请手动打开");
                    }
                    found = Some(path);
                }
            }
        }
    }
    found.ok_or("未在应用程序目录找到匹配项，请核对应用全名")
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
                    set(self.status, "请先开启屏幕感知，再说「圈出」和文字")
                } else if query.is_empty() || query.chars().count() > 64 {
                    set(self.status, "请输入 1 到 64 个字符的目标文字")
                } else {
                    video::search(query.into());
                    self.query = Some(Instant::now());
                    set(self.status, "正在本机视频流中查找…")
                }
            }
            Route::Sequence => self.desktop(goal, false),
        }
        true
    }
    unsafe fn open_app(&mut self, name: &str, reply: Reply) -> Result<(), &'static str> {
        let path = installed(name)?;
        let label = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("无法读取应用名")?
            .to_owned();
        let file = path.to_str().ok_or("无法读取应用路径")?;
        let url: Obj = msg_send![class!(NSURL),fileURLWithPath:&*ns(file),isDirectory:Bool::YES];
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let config: Obj = msg_send![class!(NSWorkspaceOpenConfiguration), configuration];
        let _: () = msg_send![config,setActivates:Bool::YES];
        let (tx, rx) = mpsc::channel();
        let completion = RcBlock::new(move |running: Obj, error: Obj| {
            let mut pid = 0i32;
            if !running.is_null() && error.is_null() {
                let actual: Obj = msg_send![running, bundleURL];
                if !actual.is_null() {
                    let p: *const NSString = msg_send![actual, path];
                    if !p.is_null() && std::path::Path::new(&(*p).to_string()) == path {
                        pid = msg_send![running, processIdentifier];
                    }
                }
            }
            let _ = tx.send(pid);
        });
        self.last_label = None;
        set(self.status, &format!("正在打开 {label}…"));
        self.switching = Some(Switch {
            pid: 0,
            launch: true,
            pending: Some(rx),
            name: label,
            reply,
            start: Instant::now(),
        });
        let _: () = msg_send![ws,openApplicationAtURL:url,configuration:config,completionHandler:&*completion];
        Ok(())
    }
    pub(super) unsafe fn switch(
        &mut self,
        name: &str,
        launch: bool,
        reply: Reply,
    ) -> Result<(), &'static str> {
        if name.is_empty() || name.len() > 192 {
            return Err("请输入正在运行的应用全名");
        }
        if launch {
            return self.open_app(name, reply);
        }
        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let items: Obj = msg_send![ws, runningApplications];
        let count: usize = msg_send![items, count];
        let mut found = None;
        for i in 0..count {
            let app: Obj = msg_send![items,objectAtIndex:i];
            let pid: i32 = msg_send![app, processIdentifier];
            let policy: isize = msg_send![app, activationPolicy];
            if pid == std::process::id() as i32 || policy != 0 {
                continue;
            }
            let value: *const NSString = msg_send![app, localizedName];
            if !value.is_null() && (*value).to_string().eq_ignore_ascii_case(name) {
                if found.is_some() {
                    return Err("有多个同名应用，请手动切换");
                }
                found = Some((pid, app));
            }
        }
        let (pid, app) = found.ok_or("找不到已打开的应用，请核对名称")?;
        if active() != pid {
            let own: Obj = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![own,yieldActivationToApplication:app];
            let ok: Bool = msg_send![app,activateWithOptions:0usize];
            if !ok.as_bool() {
                return Err("系统未接受切换请求");
            }
        }
        self.last_label = None;
        self.switching = Some(Switch {
            launch: false,
            pending: None,
            pid,
            name: name.into(),
            reply,
            start: Instant::now(),
        });
        set(self.status, "正在确认前台应用…");
        Ok(())
    }
    pub(super) unsafe fn check_switch(&mut self, pid: i32) {
        let Some(target) = self.switching.as_mut() else {
            return;
        };
        if let Some(rx) = &target.pending {
            match rx.try_recv() {
                Ok(id) if id > 0 => {
                    target.pid = id;
                    target.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) if target.start.elapsed().as_secs() < 10 => return,
                _ => {
                    let target = self.switching.take().unwrap();
                    let _ = target
                        .reply
                        .send(Err(format!("系统未能打开或核实「{}」", target.name)));
                    return;
                }
            }
        }
        if target.pid == pid {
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
            set(self.status, "前台应用已核实");
            if let Some(job) = self.job.as_mut() {
                job.pid = pid;
                let _ = target.reply.send(Ok(pid));
            }
        } else if target.start.elapsed().as_secs() >= if target.launch { 10 } else { 2 }
            || (pid > 0 && pid != self.pid && pid != std::process::id() as i32)
        {
            let target = self.switching.take().unwrap();
            let _ = target
                .reply
                .send(Err("未核实目标应用，后续步骤未执行".into()));
        }
    }
}

// Explicit integration check. Exercise the same action as Return in the composer.
pub(super) unsafe fn check_open(a: &mut App) {
    let command = "打开 waliapi";
    assert_eq!(route(command), Route::Sequence);
    assert_eq!(
        installed("waliapi").unwrap(),
        PathBuf::from("/Applications/WaLiAPI.app")
    );
    a.headless = true;
    a.demo.active = false;
    if let Some(path) = std::env::args().nth(2) {
        voice::check_spoken_open(a, &path);
    } else {
        set(a.entry, command);
        a.handle(1);
    }
    assert!(a.job.is_some() && !a.session.busy && a.http.is_none());
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 12 {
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
    assert!(a.job.is_none() && text(a.status).contains("已核实 1 步") && a.pid == active());
}
