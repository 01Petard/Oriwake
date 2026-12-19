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
    objc2::rc::autoreleasepool(|_| dispatch(|app| unsafe { app.tick() }));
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
                let _: () = msg_send![a.log,setString:&*ns("")];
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
