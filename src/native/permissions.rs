// This view lives in the transcript area. Authorization never submits an action.
// Keep a pending plan outside Job while System Settings has focus.
use super::*;
use crate::task::Plan;
use island::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

pub(super) enum Pending {
    Plan(Plan, i32),
    Agent {
        goal: String,
        need_ax: bool,
        need_video: bool,
    },
    Video,
    Mic,
}

// Decide the minimum desktop capability needed before an agent request is
// allowed to create a job or spend a model turn. Pure reasoning and background
// research need no local permission.
pub(super) fn agent_permissions(goal: &str) -> (bool, bool) {
    // A model-first question can contain desktop verbs. Wait for an actual
    // desktop tool call before requiring access; tools recheck permissions.
    if goal.trim().ends_with(['?', '？'])
        && matches!(crate::intent::classify(goal), crate::intent::Act::Chat(_))
    {
        return (false, false);
    }
    let lower = goal.to_ascii_lowercase();
    if crate::calculator::requested(goal).is_some()
        || lower.contains("继续算")
        || lower.contains("刚才的结果")
        || lower.contains("上一轮的结果")
    {
        return (true, false);
    }
    let output = [
        "桌面", "保存", "写入", "写到", "存到", "文档", "文件", "markdown", ".md",
    ]
    .iter()
    .any(|word| lower.contains(word));
    let explicit_browser = lower.contains("http://")
        || lower.contains("https://")
        || ["浏览器", "网页", "百度", "打开链接", "site:"]
            .iter()
            .any(|word| lower.contains(word));
    if output
        && !explicit_browser
        && !["点击", "输入", "填写", "窗口", "输入框", "切换到"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return (false, false);
    }
    let refusal = [
        "不要打开浏览器",
        "不要操作电脑",
        "只回答",
        "直接回答",
        "后台查",
        "后台搜索",
    ]
    .iter()
    .any(|word| lower.contains(word));
    if refusal {
        return (false, false);
    }
    let interaction = explicit_browser
        || [
            "打开",
            "搜索",
            "查一下",
            "点击",
            "输入",
            "填写",
            "勾选",
            "滚动",
            "窗口",
            "输入框",
            "放到",
            "放在",
            "切换",
            "应用",
            "微信",
            "消息",
            "表格",
            "算一下",
        ]
        .iter()
        .any(|word| lower.contains(word));
    if interaction {
        // AX is needed to verify the target window and controls; screen frames
        // are needed for visual observation and the screen_task fallback.
        (true, true)
    } else {
        (false, false)
    }
}
pub(super) struct Access {
    panel: Obj,
    buttons: [Obj; 3],
    done: Obj,
    hint: Obj,
    restart: Obj,
    files: Obj,
    checked: Option<Instant>,
    video_asked: bool,
    ax_asked: bool,
    files_asked: bool,
    desktop: Arc<AtomicU8>,
    pub visible: bool,
    pub pending: Option<Pending>,
    pub waiting_video: bool,
}
pub(super) unsafe fn mic_denied() -> bool {
    matches!(mic_status(), 1 | 2)
}
pub(super) unsafe fn microphone_allowed() -> bool {
    mic_status() == 3
}
unsafe fn mic_status() -> isize {
    msg_send![class!(AVCaptureDevice),authorizationStatusForMediaType:&*ns("soun")]
}
unsafe fn settings_page(key: &str) {
    let url: Obj = msg_send![class!(NSURL),URLWithString:&*ns(&format!("x-apple.systempreferences:com.apple.preference.security?Privacy_{key}"))];
    let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
    let _: Bool = msg_send![ws,openURL:url];
}
impl Access {
    pub unsafe fn build(chat: Obj, d: Obj) -> Self {
        let panel = group(chat, rect(18., 150., 500., 253.));
        label(panel, "电脑权限", rect(7., 223., 100., 27.), 18., true);
        let hint = label(panel, "", rect(106., 224., 262., 22.), 12., false);
        pill(panel, d, "一键授权", 37, rect(376., 220., 118., 30.), true);
        let rows = [
            (
                "辅助功能",
                "定位控件、点击、输入和滚动",
                "cursorarrow.click.2",
            ),
            (
                "录屏与系统录音",
                "在本机识别屏幕文字，不采集系统音频",
                "rectangle.dashed.badge.record",
            ),
            ("麦克风", "使用语音输入时开启", "mic.fill"),
        ];
        let buttons = std::array::from_fn(|i| {
            let (title, detail, symbol) = rows[i];
            let y = 164. - 58. * i as f64;
            card(panel, rect(2., y, 496., 53.), wash(), 13., false);
            let icon = icon(
                panel,
                d,
                title,
                31 + i as isize,
                rect(10., y + 8., 37., 37.),
                symbol,
            );
            let _: () = msg_send![icon,setContentTintColor:rgb(46,119,222)];
            label(panel, title, rect(53., y + 26., 300., 20.), 14., true);
            label(panel, detail, rect(53., y + 6., 319., 18.), 12., false);
            pill(
                panel,
                d,
                "去开启",
                31 + i as isize,
                rect(398., y + 12., 88., 30.),
                false,
            )
        });
        let files = flat(panel, d, "文件与文件夹 ↗", 34, rect(4., 4., 140., 34.));
        // A coloured pill in the footer: hiding the group hides the rounded
        // background too, so no empty capsule is left behind.
        let (restart, _) = pill_tone(
            panel,
            d,
            "重启应用",
            38,
            rect(148., 2., 128., 36.),
            rgb(214, 124, 16),
            rgb(255, 255, 255),
        );
        let _: () = msg_send![restart, setHidden: Bool::YES];
        flat(panel, d, "取消", 36, rect(284., 4., 58., 34.));
        let done = pill(panel, d, "完成", 35, rect(382., 4., 112., 34.), true);
        hide(panel, true);
        Self {
            panel,
            buttons,
            done,
            hint,
            restart,
            files,
            visible: false,
            checked: None,
            video_asked: false,
            ax_asked: false,
            files_asked: false,
            desktop: Arc::new(AtomicU8::new(0)),
            pending: None,
            waiting_video: false,
        }
    }
    pub unsafe fn close(&mut self) {
        self.pending = None;
        self.waiting_video = false;
        self.visible = false;
        hide(self.panel, true);
    }
    // Shared by the chat overlay and the authorization page in Settings, so
    // both show exactly the same titles, hints and restart prompt.
    pub(super) fn recheck(&mut self) {
        self.checked = None;
    }
    pub(super) unsafe fn probe(&mut self) -> Option<Snapshot> {
        if self.checked.is_some_and(|t| t.elapsed().as_millis() < 800) {
            return None;
        }
        self.checked = Some(Instant::now());
        Some(self.snapshot())
    }
    pub(super) unsafe fn snapshot(&self) -> Snapshot {
        let flags = [controls::ax_ready(), video::allowed(), mic_status() == 3];
        let asked = [self.ax_asked, self.video_asked, false];
        // Asking for access alone does not confirm that macOS registered the app.
        let pending_restart = [
            !flags[0] && asked[0],
            !flags[1] && asked[1],
            !flags[2] && asked[2] && self.files_asked,
        ];
        let mut titles = [String::new(), String::new(), String::new()];
        let mut tones = [TONE_INK, TONE_INK, TONE_INK];
        for i in 0..3 {
            let pending = pending_restart[i];
            let (title, tone) = if flags[i] {
                ("已授权 ✓", TONE_GREEN)
            } else if pending && i == 1 {
                ("去设置", TONE_AMBER)
            } else if pending {
                ("重启生效", TONE_AMBER)
            } else {
                ("去开启", TONE_INK)
            };
            titles[i] = title.into();
            tones[i] = tone;
        }
        let needed = match &self.pending {
            Some(Pending::Plan(p, _)) if p.requires_ax() && !flags[0] => {
                Some("请开启辅助功能，任务已保留")
            }
            Some(Pending::Plan(p, _)) if p.needs_video() && !flags[1] => {
                Some("请开启录屏权限，任务已保留")
            }
            Some(Pending::Agent { need_ax: true, .. }) if !flags[0] => {
                Some("请开启辅助功能权限，任务已保留")
            }
            Some(Pending::Agent {
                need_video: true, ..
            }) if !flags[1] => Some("请开启录屏权限，任务已保留"),
            Some(Pending::Video) if !flags[1] => Some("请允许录屏，再开启屏幕感知"),
            Some(Pending::Mic) if !flags[2] => Some("请允许麦克风访问，再开始听写"),
            _ => None,
        };
        let done_title = match (&self.pending, needed) {
            (None, _) => "完成",
            (_, Some(_)) => "重新检查",
            (Some(Pending::Video), _) => "开启感知",
            (Some(Pending::Mic), _) => "开始听写",
            (Some(Pending::Plan(plan, _)), _) if plan.needs_video() => "感知并继续",
            (
                Some(Pending::Agent {
                    need_video: true, ..
                }),
                _,
            ) => "授权并继续",
            _ => "继续任务",
        };
        let mut hint: String = needed
            .unwrap_or(if self.pending.is_some() {
                "所需权限已就绪"
            } else {
                "按需开启，授权后自动检查"
            })
            .into();
        if self.pending.is_none() && flags.iter().all(|ok| *ok) {
            hint = "所需权限已就绪".into();
        }
        let desktop = self.desktop.load(Ordering::Relaxed);
        let video_pending = pending_restart[1];
        let ax_pending = pending_restart[0];
        let restart = video_pending || ax_pending;
        if restart && self.pending.is_none() {
            hint = if video_pending {
                "录屏列表缺项？点「去设置」定位应用，添加后重启".into()
            } else {
                "若已开启辅助功能，请重启应用".into()
            };
        }
        Snapshot {
            titles,
            tones,
            pending_restart,
            hint,
            done_title: done_title.into(),
            desktop,
            restart,
        }
    }
    pub unsafe fn refresh(&mut self) {
        if !self.visible {
            return;
        }
        let Some(s) = self.probe() else {
            return;
        };
        for ((button, title), tone) in self.buttons.iter().zip(&s.titles).zip(s.tones) {
            let _: () = msg_send![*button,setTitle:&*ns(title)];
            let _: () = msg_send![*button,setContentTintColor:tone_color(tone)];
        }
        set(self.hint, &s.hint);
        let _: () = msg_send![self.done,setTitle:&*ns(&s.done_title)];
        let desktop = match s.desktop {
            1 => "桌面访问 ✓",
            2 => "桌面访问受限 ↗",
            _ => "文件与文件夹 ↗",
        };
        let _: () = msg_send![self.files,setTitle:&*ns(desktop)];
        let _: () = msg_send![self.files,setContentTintColor:tone_color(if s.desktop == 1 { TONE_GREEN } else { TONE_INK })];
        let _: () = msg_send![self.restart, setHidden: Bool::new(!s.restart)];
    }
}
pub(super) const TONE_INK: u8 = 0;
pub(super) const TONE_GREEN: u8 = 1;
pub(super) const TONE_AMBER: u8 = 2;
pub(super) struct Snapshot {
    pub titles: [String; 3],
    pub tones: [u8; 3],
    pub pending_restart: [bool; 3],
    pub hint: String,
    pub done_title: String,
    pub desktop: u8,
    pub restart: bool,
}
pub(super) unsafe fn tone_color(tone: u8) -> Obj {
    match tone {
        TONE_GREEN => rgb(29, 151, 100),
        TONE_AMBER => rgb(196, 122, 18),
        _ => ink(),
    }
}
// Touch Desktop once so macOS registers the app under Files & Folders and
// shows its access prompt. Runs off the main thread so the UI stays responsive.
pub(super) fn desktop_prompt(state: Arc<AtomicU8>) {
    std::thread::spawn(move || {
        let ok = std::env::var_os("HOME")
            .map(|home| std::fs::read_dir(std::path::Path::new(&home).join("Desktop")).is_ok())
            .unwrap_or(false);
        state.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
    });
}

// Open a fresh instance of this bundle and quit the current one so newly
// granted screen-recording permission takes effect.
unsafe fn relaunch_app() {
    if let Ok(exe) = std::env::current_exe()
        && let Some(app) = exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
    {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("-n")
            .arg(app)
            .spawn();
    }
    let app: Obj = msg_send![class!(NSApplication), sharedApplication];
    let _: () = msg_send![app, terminate:NIL];
}

impl App {
    // One click asks for everything still missing. macOS shows its own
    // permission dialogs; for already-denied items the matching pane opens.
    unsafe fn request_all(&mut self) {
        if !controls::ax_ready() {
            self.access.ax_asked = true;
            controls::accessibility_ready();
        }
        if mic_status() == 0 {
            let block = RcBlock::new(|_: Bool| {});
            let _: () = msg_send![class!(AVCaptureDevice),requestAccessForMediaType:&*ns("soun"),completionHandler:&*block];
        }
        if !video::allowed() {
            self.access.video_asked = true;
            video::request();
        }
        if !self.access.files_asked {
            self.access.files_asked = true;
            desktop_prompt(self.access.desktop.clone());
        }
        set(
            self.status,
            "正在请求系统授权 · 请在系统弹窗中点「允许」，未弹窗的项可点「去开启」",
        );
    }
    pub(super) unsafe fn show_access(&mut self, pending: Option<Pending>) {
        if self.demo.active || self.job.is_some() {
            return set(self.status, "请先退出练习或结束当前任务");
        }
        if self.compact {
            self.switch_surface(Surface::Chat)
        }
        self.access.visible = true;
        self.access.pending = pending;
        self.access.checked = None;
        self.access.refresh();
        hide(self.access.panel, false);
        set(
            self.status,
            "点「一键授权」依次完成，或逐项点「去开启」；已授权项会自动更新",
        );
        self.refresh_surface();
    }
    pub(super) unsafe fn access_action(&mut self, tag: isize) {
        match tag {
            30 if !self.access.visible => return self.show_access(None),
            30 | 36 => {
                if self.access.waiting_video {
                    self.stop_task_capture();
                }
                self.close_access();
                set(self.status, "已返回对话");
            }
            31 => {
                // Already sent the user to the pane once and the permission is
                // still not live: the row now reads "重启生效", so restart.
                if self.access.ax_asked && !controls::ax_ready() {
                    self.cancel_request();
                    relaunch_app();
                    return;
                }
                self.access.ax_asked = true;
                if !controls::ax_ready() {
                    controls::accessibility_ready();
                }
                settings_page("Accessibility");
            }
            32 if !video::allowed() => {
                // The entry may have been removed since the last explicit click.
                self.access.video_asked = true;
                video::request();
                if !video::allowed() {
                    let bundle: Obj = msg_send![class!(NSBundle), mainBundle];
                    let url: Obj = msg_send![bundle, bundleURL];
                    if !url.is_null() {
                        let urls: Obj = msg_send![class!(NSArray), arrayWithObject:url];
                        let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
                        let _: () = msg_send![ws, activateFileViewerSelectingURLs:urls];
                    }
                    settings_page("ScreenCapture");
                    set(
                        self.status,
                        "将访达中选中的应用拖入上方「录屏与系统录音」列表，开启后重启应用",
                    );
                }
            }
            32 => settings_page("ScreenCapture"),
            33 if mic_status() == 0 => {
                let block = RcBlock::new(|_: Bool| {});
                let _: () = msg_send![class!(AVCaptureDevice),requestAccessForMediaType:&*ns("soun"),completionHandler:&*block];
            }
            33 => settings_page("Microphone"),
            34 => {
                self.access.files_asked = true;
                desktop_prompt(self.access.desktop.clone());
                settings_page("FilesAndFolders")
            }
            35 => return self.continue_access(),
            37 => self.request_all(),
            38 => {
                self.cancel_request();
                relaunch_app()
            }
            _ => {}
        }
        self.access.checked = None;
        self.access.refresh();
        self.refresh_surface();
    }
    pub(super) unsafe fn close_access(&mut self) {
        self.access.close();
    }
    pub(super) unsafe fn continue_access(&mut self) {
        self.access.checked = None;
        self.access.refresh();
        let Some(action) = self.access.pending.take() else {
            self.close_access();
            self.resume_carry = None;
            set(self.status, "已返回对话");
            return;
        };
        let ready = match &action {
            Pending::Plan(p, _) => {
                (!p.requires_ax() || controls::ax_ready()) && (!p.needs_video() || video::allowed())
            }
            Pending::Mic => mic_status() == 3,
            Pending::Video => video::allowed(),
            Pending::Agent {
                need_ax,
                need_video,
                ..
            } => (!need_ax || controls::ax_ready()) && (!need_video || video::allowed()),
        };
        if !ready {
            self.access.pending = Some(action);
            return set(
                self.status,
                "尚未检测到所需权限，若系统提示重启请重新打开应用",
            );
        }
        match action {
            Pending::Plan(p, pid) => {
                if !p.starts_with_switch() && self.pid != pid {
                    self.access.pending = Some(Pending::Plan(p, pid));
                    return set(self.status, "请先切回原来的目标应用，再点继续任务");
                }
                if p.needs_video() {
                    match self.video_request(video::CaptureOwner::Task) {
                        video::CaptureRequest::Reuse => {}
                        request => {
                            self.access.pending = Some(Pending::Plan(p, pid));
                            self.access.waiting_video = true;
                            if request == video::CaptureRequest::Start {
                                set(self.status, "正在启动主屏感知…");
                                self.begin_capture(video::CaptureOwner::Task);
                            }
                            return;
                        }
                    }
                }
                self.close_access();
                self.begin_job();
                self.start_plan(p);
            }
            Pending::Video => {
                self.close_access();
                self.handle(5)
            }
            Pending::Mic => {
                self.close_access();
                self.handle(4)
            }
            Pending::Agent {
                goal,
                need_ax: _,
                need_video: _,
            } => {
                self.close_access();
                match self.resume_carry.take() {
                    // Authorization was requested by a paused task resuming:
                    // continue from the saved snapshot instead of restarting.
                    Some((pid, state)) => self.launch_agent(&goal, Some(state), Some(pid)),
                    None => self.start_agent_authorized(&goal),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::agent_permissions;

    #[test]
    fn agent_preflight_uses_the_minimum_capability_set() {
        assert_eq!(agent_permissions("计算 888*199+4"), (true, false));
        assert_eq!(agent_permissions("把刚才的结果再加 1"), (true, false));
        assert_eq!(
            agent_permissions("打开浏览器，搜索小傅哥编程资料，放到 Codex 输入框"),
            (true, true)
        );
        assert_eq!(agent_permissions("点击搜索框并输入 小白"), (true, true));
        assert_eq!(agent_permissions("怎么打开浏览器？"), (false, false));
        assert_eq!(
            agent_permissions("后台搜索小傅哥编程资料并整理保存到桌面 md"),
            (false, false)
        );
        assert_eq!(
            agent_permissions("只回答 1+1 等于几，不要操作电脑"),
            (false, false)
        );
    }
}
