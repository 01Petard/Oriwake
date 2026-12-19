// SCStream owns its output callback. Never send an image over the model transport.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetImageBuffer(sample: Obj) -> Obj;
    fn dispatch_queue_create(name: *const i8, attr: Obj) -> Obj;
    fn dispatch_release(queue: Obj);
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGMainDisplayID() -> u32;
}
pub static FRAMES: AtomicU64 = AtomicU64::new(0);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static ACTIVE: AtomicU64 = AtomicU64::new(0);
// One retained CVPixelBuffer shared read-only with Vision. Never queue a backlog.
unsafe extern "C" {
    fn CFRetain(o: Obj) -> Obj;
    fn CFRelease(o: Obj);
}
struct Pixel(Obj);
// CVPixelBuffer is refcounted. No writer accesses a buffer after SCStream delivers it.
unsafe impl Send for Pixel {}
impl Drop for Pixel {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
struct Latest {
    pixel: Option<Pixel>,
    revision: u64,
    query: Option<String>,
    hit: Option<Option<NSRect>>,
    pending: bool,
}
static STATE: Mutex<Latest> = Mutex::new(Latest {
    pixel: None,
    revision: 0,
    query: None,
    hit: None,
    pending: false,
});
static NEW: std::sync::Condvar = std::sync::Condvar::new();
pub fn stop() {
    GENERATION.store(0, Ordering::Release);
    let mut state = STATE.lock().unwrap();
    ACTIVE.store(0, Ordering::Release);
    state.pixel = None;
    state.query = None;
    state.hit = None;
    state.revision += 1;
    state.pending = false;
}
pub fn clear_search() {
    let mut s = STATE.lock().unwrap();
    s.revision += 1;
    s.query = None;
    s.hit = None;
    s.pending = false;
}
pub fn search(query: String) {
    let mut s = STATE.lock().unwrap();
    s.revision += 1;
    s.query = Some(query);
    s.hit = None;
    s.pending = true;
    NEW.notify_one();
}
pub fn take_hit() -> Option<Option<NSRect>> {
    STATE.lock().unwrap().hit.take()
}
fn recognize() {
    loop {
        let (pixel, query, id) = {
            let s = STATE.lock().unwrap();
            let mut s = NEW
                .wait_while(s, |s| !s.pending || s.query.is_none() || s.pixel.is_none())
                .unwrap();
            s.pending = false;
            (
                Pixel(unsafe { CFRetain(s.pixel.as_ref().unwrap().0) }),
                s.query.clone().unwrap(),
                s.revision,
            )
        };
        let result = unsafe { locate(pixel.0, &query) };
        let mut state = STATE.lock().unwrap();
        if state.revision == id {
            state.hit = Some(result);
        }
    }
}
pub struct Stream(pub Retained<AnyObject>);
impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.0,stopCaptureWithCompletionHandler:NIL];
        }
    }
}
// Retain only the latest frame. The producer never waits on OCR.
unsafe extern "C-unwind" fn frame(_: &AnyObject, _: Sel, stream: Obj, sample: Obj, kind: isize) {
    if kind != 0 || ACTIVE.load(Ordering::Acquire) != stream as u64 {
        return;
    }
    let pixel = CMSampleBufferGetImageBuffer(sample);
    if pixel.is_null() {
        return;
    }
    let mut state = STATE.lock().unwrap();
    if ACTIVE.load(Ordering::Acquire) != stream as u64 {
        return;
    }
    FRAMES.fetch_add(1, Ordering::Relaxed);
    state.pixel = Some(Pixel(CFRetain(pixel)));
    if state.query.is_some() {
        state.pending = true;
        NEW.notify_one();
    }
}
pub(super) unsafe fn locate(pixel: Obj, query: &str) -> Option<NSRect> {
    objc2::rc::autoreleasepool(|_| {
        let handler: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        let options: Obj = msg_send![class!(NSDictionary), dictionary];
        let handler: Retained<AnyObject> =
            msg_send![handler,initWithCVPixelBuffer:pixel,options:options];
        let zones = read_text(&handler, query)?;
        if let Some(hit) = crate::scene::resolve(&zones, query) {
            return Some(hit);
        }
        let b = crate::scene::retry_region(&zones, query)?;
        let image: Obj = msg_send![class!(CIImage),imageWithCVPixelBuffer:pixel];
        let extent: NSRect = msg_send![image, extent];
        let w = extent.size.width;
        let h = extent.size.height;
        let x = (b.origin.x * w - 12.).max(0.).floor();
        let y = (b.origin.y * h - 12.).max(0.).floor();
        let right = ((b.origin.x + b.size.width) * w + 12.).min(w).ceil();
        let top = ((b.origin.y + b.size.height) * h + 12.).min(h).ceil();
        let crop: Obj = msg_send![image,imageByCroppingToRect:rect(x,y,right-x,top-y)];
        let scale: Obj = msg_send![class!(NSNumber),numberWithDouble:2.0f64];
        let params: Obj =
            msg_send![class!(NSDictionary),dictionaryWithObject:scale,forKey:&*ns("inputScale")];
        let zoom: Obj = msg_send![crop,imageByApplyingFilter:&*ns("CILanczosScaleTransform"),withInputParameters:params];
        if zoom.is_null() {
            return None;
        }
        let retry: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        let retry: Retained<AnyObject> = msg_send![retry,initWithCIImage:zoom,options:options];
        let refined = read_text(&retry, query)?;
        let [line] = refined.as_slice() else {
            return None;
        };
        (crate::scene::norm(&line.text) == crate::scene::norm(query)).then_some(b)
    })
}
#[link(name = "CoreImage", kind = "framework")]
unsafe extern "C" {}
unsafe fn read_text(handler: &AnyObject, query: &str) -> Option<Vec<crate::scene::Region>> {
    let req: Retained<AnyObject> = msg_send![class!(VNRecognizeTextRequest), new];
    let langs: Obj = msg_send![class!(NSMutableArray), array];
    for lang in if crate::scene::target(query).is_ascii() {
        ["en-US", "zh-Hans"]
    } else {
        ["zh-Hans", "en-US"]
    } {
        let _: () = msg_send![langs,addObject:&*ns(lang)];
    }
    let _: () = msg_send![&*req,setRecognitionLanguages:langs];
    let requests: Obj = msg_send![class!(NSArray),arrayWithObject:&*req];
    let ok: Bool = msg_send![handler,performRequests:requests,error:std::ptr::null_mut::<Obj>()];
    if !ok.as_bool() {
        return None;
    }
    let results: Obj = msg_send![&*req, results];
    if results.is_null() {
        return None;
    }
    let count: usize = msg_send![results, count];
    let mut zones = Vec::with_capacity(count);
    for i in 0..count {
        let obs: Obj = msg_send![results,objectAtIndex:i];
        let candidates: Obj = msg_send![obs,topCandidates:1usize];
        let first: Obj = msg_send![candidates, firstObject];
        if first.is_null() {
            continue;
        }
        let value: *const NSString = msg_send![first, string];
        let rect: NSRect = msg_send![obs, boundingBox];
        zones.push(crate::scene::Region {
            text: (*value).to_string(),
            rect,
        });
    }
    Some(zones)
}
pub unsafe fn register() {
    let mut b = ClassBuilder::new(c"WaliOutput", class!(NSObject)).unwrap();
    if let Some(proto) = AnyProtocol::get(c"SCStreamOutput") {
        b.add_protocol(proto);
    }
    b.add_method(
        sel!(stream:didOutputSampleBuffer:ofType:),
        frame as unsafe extern "C-unwind" fn(_, _, _, _, _),
    );
    b.register();
    std::thread::spawn(recognize);
}
pub unsafe fn start(tx: UiSender, id: u64) {
    if !CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess() {
        let _ = tx.send(Event::Video(id, Err("请在系统设置授权屏幕录制后重启")));
        return;
    }
    GENERATION.store(id, Ordering::Release);
    let block = RcBlock::new(move |content: Obj, _: Obj| {
        if GENERATION.load(Ordering::Acquire) != id {
            return;
        }
        let fail = || {
            let _ = tx.send(Event::Video(id, Err("采集未启动，请检查屏幕录制权限")));
        };
        if content.is_null() {
            return fail();
        }
        let ds: Obj = msg_send![content, displays];
        let mut display = NIL;
        let len: usize = msg_send![ds, count];
        for i in 0..len {
            let d: Obj = msg_send![ds,objectAtIndex:i];
            let num: u32 = msg_send![d, displayID];
            if num == CGMainDisplayID() {
                display = d;
            }
        }
        if display.is_null() {
            return fail();
        }
        let excluded: Obj = msg_send![class!(NSMutableArray), array];
        let apps: Obj = msg_send![content, applications];
        let count: usize = msg_send![apps, count];
        for i in 0..count {
            let app: Obj = msg_send![apps,objectAtIndex:i];
            let pid: i32 = msg_send![app, processID];
            if pid == std::process::id() as i32 {
                let _: () = msg_send![excluded,addObject:app];
            }
        }
        let empty: Obj = msg_send![class!(NSArray), array];
        let filter: Allocated<AnyObject> = msg_send![class!(SCContentFilter), alloc];
        let filter: Retained<AnyObject> = msg_send![filter,initWithDisplay:display,excludingApplications:excluded,exceptingWindows:empty];
        let config: Retained<AnyObject> = msg_send![class!(SCStreamConfiguration), new];
        let width: isize = msg_send![display, width];
        let height: isize = msg_send![display, height];
        let _: () = msg_send![&*config,setWidth:width as usize];
        let _: () = msg_send![&*config,setHeight:height as usize];
        let stream: Allocated<AnyObject> = msg_send![class!(SCStream), alloc];
        let stream: Retained<AnyObject> =
            msg_send![stream,initWithFilter:&*filter,configuration:&*config,delegate:NIL];
        let out: Retained<AnyObject> = msg_send![class!(WaliOutput), new];
        unsafe extern "C" {
            fn objc_setAssociatedObject(o: Obj, k: *const u8, v: Obj, policy: usize);
        }
        static KEY: u8 = 0;
        objc_setAssociatedObject(
            Retained::as_ptr(&stream) as Obj,
            &KEY,
            Retained::as_ptr(&out) as Obj,
            1,
        );
        let queue = dispatch_queue_create(c"cn.xiaofuge.ai.video".as_ptr(), NIL);
        let ok: Bool = msg_send![&*stream,addStreamOutput:&*out,type:0isize,sampleHandlerQueue:queue,error:std::ptr::null_mut::<Obj>()];
        dispatch_release(queue);
        if !ok.as_bool() {
            return fail();
        }
        let tx = tx.clone();
        // A static desktop may deliver only the initial frame, before start completion.
        let handle = Retained::as_ptr(&stream) as usize;
        {
            let _guard = STATE.lock().unwrap();
            if GENERATION.load(Ordering::Acquire) != id {
                return;
            }
            FRAMES.store(0, Ordering::Relaxed);
            ACTIVE.store(handle as u64, Ordering::Release);
        }
        let handle = Retained::into_raw(stream) as usize;
        let callback = RcBlock::new(move |error: Obj| {
            if !error.is_null() {
                let _ =
                    ACTIVE.compare_exchange(handle as u64, 0, Ordering::AcqRel, Ordering::Acquire);
                drop(Retained::from_raw(handle as Obj));
                let _ = tx.send(Event::Video(id, Err("视频启动失败")));
            } else if tx.send(Event::Video(id, Ok(handle))).is_err() {
                drop(Retained::from_raw(handle as Obj));
            }
        });
        let _: () = msg_send![handle as Obj,startCaptureWithCompletionHandler:&*callback];
    });
    let _: () = msg_send![class!(SCShareableContent),getShareableContentExcludingDesktopWindows:Bool::YES,onScreenWindowsOnly:Bool::YES,completionHandler:&*block];
}
pub unsafe fn accept(handle: usize) -> Stream {
    Stream(Retained::from_raw(handle as Obj).unwrap())
}

// Read one retained stream buffer per new frame. Never hold the producer lock during Vision.
pub(super) fn resolve_latest(query: &str, after: &mut u64) -> Result<Option<NSRect>, String> {
    let (pixel, generation) = {
        let state = STATE.lock().unwrap();
        if ACTIVE.load(Ordering::Acquire) == 0 {
            return Err("屏幕感知已关闭".into());
        }
        let frame = FRAMES.load(Ordering::Relaxed);
        if frame <= *after {
            return Ok(None);
        }
        let Some(p) = state.pixel.as_ref() else {
            return Ok(None);
        };
        *after = frame;
        (
            Pixel(unsafe { CFRetain(p.0) }),
            GENERATION.load(Ordering::Acquire),
        )
    };
    let hit = unsafe { locate(pixel.0, query) };
    if generation == 0 || GENERATION.load(Ordering::Acquire) != generation {
        return Err("屏幕感知已变化".into());
    }
    Ok(hit)
}
