use super::*;
use crate::coordinator::ObservationChanges;
use std::sync::Arc;

unsafe extern "C" {
    fn AXObserverCreate(
        pid: i32,
        callback: extern "C" fn(Obj, Obj, Obj, *mut c_void),
        observer: *mut Obj,
    ) -> i32;
    fn AXObserverAddNotification(
        observer: Obj,
        element: Obj,
        name: Obj,
        context: *mut c_void,
    ) -> i32;
    fn AXObserverGetRunLoopSource(observer: Obj) -> Obj;
    fn CFRunLoopGetCurrent() -> Obj;
    fn CFRunLoopAddSource(run_loop: Obj, source: Obj, mode: Obj);
    fn CFRunLoopRemoveSource(run_loop: Obj, source: Obj, mode: Obj);
    fn CFRunLoopRunInMode(mode: Obj, seconds: f64, return_after: bool) -> i32;
    static kCFRunLoopDefaultMode: Obj;
}

pub(in crate::native) fn is_chrome(pid: i32) -> bool {
    objc2::rc::autoreleasepool(|_| unsafe {
        let app: Obj =
            msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:pid];
        if app.is_null() {
            return false;
        }
        let identifier: *const NSString = msg_send![app, bundleIdentifier];
        !identifier.is_null() && (*identifier).to_string() == "com.google.Chrome"
    })
}

pub(in crate::native) struct Watch {
    pub pid: i32,
    pub changes: Arc<ObservationChanges>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    pub fn start(pid: i32) -> Option<Self> {
        let watch = Self {
            pid,
            changes: Arc::default(),
            stop: Arc::default(),
        };
        let changes = watch.changes.clone();
        let stop = watch.stop.clone();
        let (ready, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("wali-focus".into())
            .spawn(move || watch_focus(pid, changes, stop, ready))
            .ok()?;
        result.recv_timeout(Duration::from_millis(650)).ok()?;
        Some(watch)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.changes.invalidate("observer_stopped");
    }
}

extern "C" fn changed(_: Obj, _: Obj, name: Obj, context: *mut c_void) {
    objc2::rc::autoreleasepool(|_| unsafe {
        // This reference is alive until the run-loop source is removed on
        // the same thread that invokes this callback.
        let changes = &*context.cast::<ObservationChanges>();
        let reason = if CFEqual(name, Retained::as_ptr(&ns("AXFocusedWindowChanged")) as Obj) {
            "window_changed"
        } else {
            "focus_changed"
        };
        changes.invalidate(reason);
    });
}

fn watch_focus(
    pid: i32,
    changes: Arc<ObservationChanges>,
    stop: Arc<AtomicBool>,
    ready: mpsc::SyncSender<()>,
) {
    objc2::rc::autoreleasepool(|_| unsafe {
        let app = AXUIElementCreateApplication(pid);
        if app.is_null() {
            return;
        }
        let app = Owned(app);
        AXUIElementSetMessagingTimeout(app.0, 0.2);
        let mut observer = NIL;
        if AXObserverCreate(pid, changed, &mut observer) != 0 || observer.is_null() {
            return;
        }
        let observer = Owned(observer);
        let context = Arc::as_ptr(&changes).cast_mut().cast();
        for name in ["AXFocusedWindowChanged", "AXFocusedUIElementChanged"] {
            if AXObserverAddNotification(
                observer.0,
                app.0,
                Retained::as_ptr(&ns(name)) as Obj,
                context,
            ) != 0
            {
                return;
            }
        }
        let source = AXObserverGetRunLoopSource(observer.0);
        if source.is_null() {
            return;
        }
        let workspace: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
        let center: Obj = msg_send![workspace, notificationCenter];
        let name = ns("NSWorkspaceDidActivateApplicationNotification");
        let activation_changes = changes.clone();
        let block =
            RcBlock::new(move |_: Obj| activation_changes.invalidate("application_changed"));
        let subscription: Obj = msg_send![
            center,
            addObserverForName: &*name,
            object: NIL,
            queue: NIL,
            usingBlock: &*block
        ];
        if subscription.is_null() {
            return;
        }
        let run_loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);
        if ready.send(()).is_ok() {
            while !stop.load(Ordering::Acquire) {
                objc2::rc::autoreleasepool(|_| {
                    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, true);
                });
            }
        }
        CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
        let _: () = msg_send![center, removeObserver: subscription];
    });
}
