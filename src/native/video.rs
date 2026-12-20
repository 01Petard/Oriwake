// SCStream owns its output callback. Local OCR never shares frames. Only an approved look-at-screen task can export a frame.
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
    }
    NEW.notify_all();
}
pub(super) unsafe fn locate(pixel: Obj, query: &str) -> Option<NSRect> {
    #[repr(C)]
    struct CVBuffer {
        _private: [u8; 0],
    }
    unsafe impl objc2::encode::RefEncode for CVBuffer {
        const ENCODING_REF: objc2::encode::Encoding =
            objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__CVBuffer", &[]));
    }
    let pixel = pixel.cast::<CVBuffer>();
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
// Window titles can be readable even when TCC rejects the current signature.
pub(super) unsafe fn allowed() -> bool {
    CGPreflightScreenCaptureAccess()
}
pub(super) unsafe fn request() {
    CGRequestScreenCaptureAccess();
}
unsafe fn capture_error(error: Obj, fallback: &'static str) -> &'static str {
    if !error.is_null() {
        let code: isize = msg_send![error, code];
        if code == -3801 {
            return "系统拒绝录屏，若已开启请移除旧授权并重新添加当前应用后重启";
        }
    }
    fallback
}
pub unsafe fn start(tx: UiSender, id: u64) {
    if !allowed() {
        let _ = tx.send(Event::Video(id, Err("请在系统设置授权屏幕录制后重启")));
        return;
    }
    GENERATION.store(id, Ordering::Release);
    let block = RcBlock::new(move |content: Obj, error: Obj| {
        if GENERATION.load(Ordering::Acquire) != id {
            return;
        }
        let fail = |reason| {
            let _ = tx.send(Event::Video(id, Err(reason)));
        };
        if content.is_null() {
            return fail(capture_error(error, "无法获取屏幕列表，请重试"));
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
            return fail("未找到主显示器，请检查显示器连接");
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
            return fail("无法添加屏幕采集输出，请重启应用");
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
                let _ = tx.send(Event::Video(
                    id,
                    Err(capture_error(error, "屏幕采集启动失败，请重试")),
                ));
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

// Work on a retained frame, never on the capture queue. Sharing requires an
// explicit per-task approval in the chat panel.
pub(super) fn observation(image: bool, after: Option<u64>) -> Result<String, String> {
    let (pixel, generation) = {
        let state = STATE.lock().unwrap();
        let (state, timeout) = NEW
            .wait_timeout_while(state, std::time::Duration::from_secs(2), |s| {
                s.pixel.is_none() || after.is_some_and(|n| FRAMES.load(Ordering::Relaxed) <= n)
            })
            .unwrap();
        if timeout.timed_out() && after.is_some() {
            return Err("操作后没有收到新画面，无法核实结果，请查看原窗口".into());
        }
        let p = state
            .pixel
            .as_ref()
            .ok_or("没有收到屏幕帧，请检查录屏权限")?;
        (
            Pixel(unsafe { CFRetain(p.0) }),
            GENERATION.load(Ordering::Acquire),
        )
    };
    let result = objc2::rc::autoreleasepool(|_| unsafe {
        let ci: Obj = msg_send![class!(CIImage),imageWithCVPixelBuffer:pixel.0];
        encode_observation(ci, image)
    })?;
    if generation == 0 || GENERATION.load(Ordering::Acquire) != generation {
        return Err("屏幕感知已变化".into());
    }
    Ok(result)
}
unsafe fn encode_observation(ci: Obj, image: bool) -> Result<String, &'static str> {
    if ci.is_null() {
        return Err("无法读取画面");
    }
    if image {
        let rep: Allocated<AnyObject> = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: Option<Retained<AnyObject>> = msg_send![rep,initWithCIImage:ci];
        let rep = rep.ok_or("无法转换当前画面")?;
        let options: Obj = msg_send![class!(NSDictionary), dictionary];
        let data: Obj = msg_send![&*rep,representationUsingType:3usize,properties:options];
        if data.is_null() {
            return Err("画面编码失败");
        }
        let size: usize = msg_send![data, length];
        if size > 6_000_000 {
            return Err("画面过大，请改用看屏文字模式");
        }
        let encoded: *const NSString = msg_send![data,base64EncodedStringWithOptions:0usize];
        return Ok(format!("data:image/jpeg;base64,{}", (*encoded)));
    }
    let handler: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
    let opts: Obj = msg_send![class!(NSDictionary), dictionary];
    let handler: Retained<AnyObject> = msg_send![handler,initWithCIImage:ci,options:opts];
    let zones = read_text(&handler, "中文").ok_or("无法识别屏幕文字")?;
    let items: Vec<_> = zones
        .into_iter()
        .take(160)
        .map(|z| {
            let r = z.rect;
            let x = ((r.origin.x + r.size.width / 2.) * 1000.).round() as i32;
            let y = ((1. - r.origin.y - r.size.height / 2.) * 1000.).round() as i32;
            (x, y, z.text.chars().take(100).collect::<String>())
        })
        .collect();
    Ok(serde_json::to_string(&items).unwrap())
}
pub(super) unsafe fn check_encoding(file: &str) {
    let data: Obj = msg_send![class!(NSData),dataWithContentsOfFile:&*ns(file)];
    let ci: Obj = msg_send![class!(CIImage),imageWithData:data];
    let img = encode_observation(ci, true).unwrap();
    assert!(img.starts_with("data:image/jpeg;base64,/9j/"));
    let words = encode_observation(ci, false).unwrap();
    assert!(
        words.contains("电脑权限") || words.contains("麦克风"),
        "OCR fixture not recognized"
    );
    println!("Synthetic permission panel: JPEG and OCR validated locally");
}
