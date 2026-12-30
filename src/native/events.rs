// [INPUT]: AppKit事件循环和通道。
// [OUTPUT]: 唤醒主线程并投递界面事件。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// The dispatch callback holds no UI pointers. AppKit state lives on the main thread.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
static SCHEDULED: AtomicBool = AtomicBool::new(false);
static POLL_ONLY: AtomicBool = AtomicBool::new(false);
unsafe extern "C" {
    static _dispatch_main_q: u8;
    fn dispatch_async_f(queue: *const u8, context: *mut c_void, work: extern "C" fn(*mut c_void));
}
#[derive(Clone)]
pub(super) struct UiSender(Sender<Event>);
impl UiSender {
    pub fn channel() -> (Self, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        (Self(tx), rx)
    }
    pub fn send(&self, ev: Event) -> Result<(), mpsc::SendError<Event>> {
        self.0.send(ev)?;
        if !POLL_ONLY.load(Ordering::Relaxed) && !SCHEDULED.swap(true, Ordering::AcqRel) {
            unsafe {
                dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), wake);
            }
        }
        Ok(())
    }
}
extern "C" fn wake(_: *mut c_void) {
    SCHEDULED.store(false, Ordering::Release);
    objc2::rc::autoreleasepool(|_| dispatch(|app| guarded_tick(app)));
}

// 主线程事件处理在 extern "C" 回调里运行：Rust panic 无法跨 FFI unwind，
// Objective-C NSException 更是 Rust 无法接住的外来异常（__rust_foreign_exception
// 直接 abort 整个应用，对话当场消失）。这里外层用 objc2 的 @try/@catch 接住
// NSException，内层 catch_unwind 接住 Rust panic，都只记录并继续；异常详情
// （含 NSException name/reason/调用栈）由全局 hook 或本处落系统日志。
fn guarded_tick(app: &mut App) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        objc2::exception::catch(std::panic::AssertUnwindSafe(|| app.tick()))
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(exception)) => {
            super::nslog_line(&format!("[wali-panic] tick objc exception: {exception:?}"));
        }
        Err(panic) => {
            let message = if let Some(s) = panic.downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = panic.downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic payload".to_owned()
            };
            super::nslog_line(&format!("[wali-panic] tick survived: {message}"));
        }
    }
}
// An idle cadence for work that must progress without UI events: the file
// triggered test channel, transcript timers and status refreshes. Prewarmed
// launches drop `open --args` argv, so automated tests drive the trusted GUI
// instance through a watched file instead of CLI flags.
pub(super) unsafe fn idle_pump() {
    unsafe extern "C" {
        static _dispatch_source_type_timer: u8;
        fn dispatch_source_create(type_: *const u8, handle: u64, mask: u64, queue: *const u8) -> Obj;
        fn dispatch_source_set_timer(source: Obj, start: u64, interval: u64, leeway: u64);
        fn dispatch_source_set_event_handler_f(source: Obj, work: extern "C" fn(*mut c_void));
        fn dispatch_resume(source: Obj);
    }
    let src = dispatch_source_create(
        &raw const _dispatch_source_type_timer,
        0,
        0,
        &raw const _dispatch_main_q,
    );
    if src.is_null() {
        return;
    }
    dispatch_source_set_timer(src, 0, 500_000_000, 100_000_000);
    dispatch_source_set_event_handler_f(src, idle_wake);
    dispatch_resume(src);
}
extern "C" fn idle_wake(_: *mut c_void) {
    objc2::rc::autoreleasepool(|_| dispatch(|app| guarded_tick(app)));
}
unsafe extern "C" {
    static kCFRunLoopDefaultMode: Obj;
    fn CFRunLoopRunInMode(mode: Obj, seconds: f64, return_after: bool) -> i32;
}
// A/B test inside the same release executable. No model, microphone, captures or external AX.
pub(super) unsafe fn bench(mut a: App) {
    a.demo.active = true;
    APP.with(|s| *s.borrow_mut() = Some(a));
    for poll in [true, false] {
        POLL_ONLY.store(poll, Ordering::Release);
        let mut samples = Vec::new();
        let mut next = Instant::now();
        for i in 0..205 {
            let begin = Instant::now();
            dispatch(|a| a.submit("定位 预览".into()));
            loop {
                if poll {
                    next += std::time::Duration::from_millis(25);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                    dispatch(|a| a.tick());
                } else {
                    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, true);
                }
                let done = APP.with(|s| s.borrow().as_ref().unwrap().job.is_none());
                if done {
                    break;
                }
                assert!(begin.elapsed().as_secs() < 3, "UI dispatch timeout");
            }
            let micros = begin.elapsed().as_micros();
            dispatch(|a| {
                assert!(text(a.status).contains("已核实 1 步"));
                a.clear_log();
            });
            if i >= 5 {
                samples.push(micros)
            }
        }
        samples.sort_unstable();
        println!(
            "{} n={} p50_us={} p95_us={} p99_us={} max_us={}",
            if poll { "poll25" } else { "dispatch" },
            samples.len(),
            samples[99],
            samples[189],
            samples[197],
            samples[199]
        );
    }
}
