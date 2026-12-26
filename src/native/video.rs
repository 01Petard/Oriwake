// SCStream owns its output callback. Local OCR never shares frames. Only an approved look-at-screen task can export a frame.
use super::*;
mod feedback;
pub(in crate::native) use feedback::{
    ActionReceipt, ActionVerification, PixelSamples, Reference, WindowPixels, tooltip,
};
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
static NEXT_CAPTURE_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CaptureToken(u64);

impl CaptureToken {
    pub(super) fn next() -> Self {
        let value = NEXT_CAPTURE_TOKEN.fetch_add(1, Ordering::Relaxed);
        Self(if value == 0 || value == u64::MAX {
            1
        } else {
            value
        })
    }

    fn is_valid(self) -> bool {
        self.0 != 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureStamp {
    pub generation: u64,
    pub token: CaptureToken,
}

impl CaptureStamp {
    pub fn is_valid(self) -> bool {
        self.generation != 0 && self.token.is_valid()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMark {
    pub capture: CaptureStamp,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureOwner {
    User,
    Task,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureLease {
    owner: CaptureOwner,
    token: CaptureToken,
}

impl CaptureLease {
    pub fn owner(self) -> CaptureOwner {
        self.owner
    }

    pub fn token(self) -> CaptureToken {
        self.token
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureRequest {
    Start,
    Reuse,
    Wait,
}

// The stream itself lives in App. This state machine records who owns the
// current capture so an agent finish can never stop a user-started stream and
// a late callback can never revive or retire a newer capture.
#[derive(Debug, Default)]
pub struct CaptureOwnership {
    starting: Option<CaptureLease>,
    active: Option<CaptureLease>,
}

impl CaptureOwnership {
    pub fn request(&self, owner: CaptureOwner) -> CaptureRequest {
        if self.starting.is_some() {
            CaptureRequest::Wait
        } else {
            match self.active.map(CaptureLease::owner) {
                None => CaptureRequest::Start,
                Some(CaptureOwner::User) => CaptureRequest::Reuse,
                Some(CaptureOwner::Task) if owner == CaptureOwner::Task => CaptureRequest::Reuse,
                Some(CaptureOwner::Task) => CaptureRequest::Wait,
            }
        }
    }

    pub fn begin(&mut self, owner: CaptureOwner, token: CaptureToken) -> Option<CaptureToken> {
        let starting = self.starting.take().map(CaptureLease::token);
        let active = self.active.take().map(CaptureLease::token);
        let previous = starting.or(active);
        self.starting = Some(CaptureLease { owner, token });
        previous
    }

    pub fn finish(&mut self, token: CaptureToken, success: bool) -> Option<CaptureOwner> {
        if self.starting.is_none_or(|lease| lease.token != token) {
            return None;
        }
        let lease = self.starting.take().expect("checked above");
        if success {
            self.active = Some(lease);
        }
        Some(lease.owner)
    }

    pub fn stop_token(&mut self, token: CaptureToken) -> bool {
        if self.starting.is_some_and(|lease| lease.token == token) {
            self.starting = None;
            return true;
        }
        if self.active.is_some_and(|lease| lease.token == token) {
            self.active = None;
            return true;
        }
        false
    }

    pub fn stop_task(&mut self) -> Option<CaptureToken> {
        if self
            .starting
            .is_some_and(|lease| lease.owner == CaptureOwner::Task)
        {
            return self.starting.take().map(CaptureLease::token);
        }
        if self
            .active
            .is_some_and(|lease| lease.owner == CaptureOwner::Task)
        {
            return self.active.take().map(CaptureLease::token);
        }
        None
    }

    pub fn stop_all(&mut self) -> Option<CaptureToken> {
        let starting = self.starting.take().map(CaptureLease::token);
        let active = self.active.take().map(CaptureLease::token);
        starting.or(active)
    }

    pub fn is_pending(&self) -> bool {
        self.starting.is_some()
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_requested(&self) -> bool {
        self.starting.is_some() || self.active.is_some()
    }

    pub fn owner(&self) -> Option<CaptureOwner> {
        self.active.or(self.starting).map(CaptureLease::owner)
    }

    pub fn token(&self) -> Option<CaptureToken> {
        self.starting.or(self.active).map(CaptureLease::token)
    }
}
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
// Immutable filter/configuration retained for an occasional one-shot capture
// if the continuous stream stops delivering after a verified action.
#[derive(Clone)]
struct SnapshotSource {
    filter: Retained<AnyObject>,
    config: Retained<AnyObject>,
}
// Both ScreenCaptureKit objects are configured once, then used read-only by
// async capture calls for the same generation.
unsafe impl Send for SnapshotSource {}
struct Latest {
    received: Option<Instant>,
    meter: Option<feedback::Meter>,
    pixel: Option<Pixel>,
    snapshot: Option<SnapshotSource>,
    capture: CaptureStamp,
    active: u64,
    frames: u64,
    revision: u64,
    query: Option<String>,
    hit: Option<Option<NSRect>>,
    pending: bool,
}
static STATE: Mutex<Latest> = Mutex::new(Latest {
    received: None,
    meter: None,
    pixel: None,
    snapshot: None,
    capture: CaptureStamp {
        generation: 0,
        token: CaptureToken(0),
    },
    active: 0,
    frames: 0,
    revision: 0,
    query: None,
    hit: None,
    pending: false,
});
static NEW: std::sync::Condvar = std::sync::Condvar::new();
pub fn current_capture() -> CaptureStamp {
    STATE.lock().unwrap().capture
}
pub fn capture_is_current(stamp: CaptureStamp) -> bool {
    let state = STATE.lock().unwrap();
    stamp.is_valid() && state.capture == stamp && state.active != 0
}
pub fn current_frame() -> FrameMark {
    let state = STATE.lock().unwrap();
    FrameMark {
        capture: state.capture,
        sequence: state.frames,
    }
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
        let (pixel, query, revision, capture) = {
            let s = STATE.lock().unwrap();
            let mut s = NEW
                .wait_while(s, |s| !s.pending || s.query.is_none() || s.pixel.is_none())
                .unwrap();
            s.pending = false;
            (
                Pixel(unsafe { CFRetain(s.pixel.as_ref().unwrap().0) }),
                s.query.clone().unwrap(),
                s.revision,
                s.capture,
            )
        };
        let result = unsafe { locate(pixel.0, &query) };
        let mut state = STATE.lock().unwrap();
        if state.revision == revision && state.capture == capture && state.active != 0 {
            state.hit = Some(result);
        }
    }
}
pub struct Stream {
    object: Retained<AnyObject>,
    token: CaptureToken,
}
impl Stream {
    pub fn token(&self) -> CaptureToken {
        self.token
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        stop_token(self.token);
        unsafe {
            let _: () = msg_send![&*self.object,stopCaptureWithCompletionHandler:NIL];
        }
    }
}
// Retain only the latest frame. The producer never waits on OCR.
unsafe extern "C-unwind" fn frame(_: &AnyObject, _: Sel, stream: Obj, sample: Obj, kind: isize) {
    if kind != 0 {
        return;
    }
    let pixel = CMSampleBufferGetImageBuffer(sample);
    if pixel.is_null() {
        return;
    }
    let mut state = STATE.lock().unwrap();
    if state.active == 0 || state.active != stream as usize as u64 {
        return;
    }
    state.frames = state.frames.saturating_add(1);
    state.received = Some(Instant::now());
    state.pixel = Some(Pixel(CFRetain(pixel)));
    if state.query.is_some() {
        state.pending = true;
    }
    NEW.notify_all();
}
#[repr(C)]
struct CVBuffer {
    _private: [u8; 0],
}
unsafe impl objc2::encode::RefEncode for CVBuffer {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__CVBuffer", &[]));
}
pub(super) unsafe fn locate(pixel: Obj, query: &str) -> Option<NSRect> {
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
// Run the local Vision text recognizer over a PNG/JPEG file produced by the
// system screenshot tool. Regions are normalized to the image (origin
// bottom-left); no pixels leave this process.
pub(in crate::native) unsafe fn ocr_image_file(path: &str) -> Result<Vec<crate::scene::Region>, String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let file: Obj = msg_send![class!(NSString), stringWithUTF8String: path.as_ptr() as *const i8];
        if file.is_null() {
            return Err("截图路径无效".into());
        }
        // Build the URL from a Rust string so no interior NUL can leak in.
        let path_str = path.replace('\0', "");
        let cpath = std::ffi::CString::new(path_str).map_err(|_| "截图路径无效")?;
        let file: Obj = msg_send![class!(NSString), stringWithUTF8String: cpath.as_ptr()];
        let url: Obj = msg_send![class!(NSURL), fileURLWithPath: file];
        if url.is_null() {
            return Err("无法生成截图文件地址".into());
        }
        let image: Obj = msg_send![class!(CIImage), imageWithContentsOfURL: url];
        if image.is_null() {
            return Err("无法读取截图图像".into());
        }
        let handler: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
        let options: Obj = msg_send![class!(NSDictionary), dictionary];
        let handler: Retained<AnyObject> = msg_send![handler, initWithCIImage: image, options: options];
        read_text(&handler, "目标").ok_or_else(|| "本地文字识别未返回结果".into())
    })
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
    // Initialize the system OCR pipeline during startup on generated pixels.
    // No capture permission or real image is needed, and UI startup can continue.
    std::thread::spawn(|| {
        let timing = crate::performance::Span::new("ocr_warmup");
        let result = objc2::rc::autoreleasepool(|_| unsafe {
            let color: Obj =
                msg_send![class!(CIColor), colorWithRed:1.0f64, green:1.0f64, blue:1.0f64];
            let image: Obj = msg_send![class!(CIImage), imageWithColor:color];
            if image.is_null() {
                return Err("无法生成预热图像");
            }
            let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(320., 120.));
            let image: Obj = msg_send![image, imageByCroppingToRect:rect];
            encode_observation(image, false)
        });
        timing.record("ready", serde_json::json!({"ok":result.is_ok()}));
    });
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
        return capture_error_reason(Some(code), fallback);
    }
    fallback
}

pub(super) const fn screen_permission_error() -> &'static str {
    "[BLOCKED_PERMISSION_SCREEN] 当前应用未获录屏权限。若设置中已开启，请移除旧条目，重新添加当前 WaLi-Skydive.app 并重启"
}

fn capture_error_reason(code: Option<isize>, fallback: &'static str) -> &'static str {
    if code == Some(-3801) {
        screen_permission_error()
    } else {
        fallback
    }
}
pub unsafe fn start(tx: UiSender, id: u64, token: CaptureToken) {
    if !token.is_valid() {
        return;
    }
    {
        let mut state = STATE.lock().unwrap();
        // Selection is immediate and linearized with the callback identity.
        // Any older completion, frame, snapshot or stop is stale from here on.
        state.capture = CaptureStamp {
            generation: id,
            token,
        };
        state.active = 0;
        state.frames = 0;
        state.pixel = None;
        state.snapshot = None;
        state.received = None;
        state.meter = None;
        state.query = None;
        state.hit = None;
        state.revision = state.revision.saturating_add(1);
        state.pending = false;
        NEW.notify_all();
    }
    if !allowed() {
        let _ = tx.send(Event::Video(id, token, Err(screen_permission_error())));
        return;
    }
    let block = RcBlock::new(move |content: Obj, error: Obj| {
        let current = STATE.lock().unwrap().capture;
        if current
            != (CaptureStamp {
                generation: id,
                token,
            })
        {
            return;
        }
        let fail = |reason| {
            let _ = tx.send(Event::Video(id, token, Err(reason)));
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
            let identifier: *const NSString = msg_send![app, bundleIdentifier];
            if pid == std::process::id() as i32
                || (!identifier.is_null() && (*identifier).to_string() == crate::model::ID)
            {
                let _: () = msg_send![excluded,addObject:app];
            }
        }
        let empty: Obj = msg_send![class!(NSArray), array];
        let filter: Allocated<AnyObject> = msg_send![class!(SCContentFilter), alloc];
        let filter: Retained<AnyObject> = msg_send![filter,initWithDisplay:display,excludingApplications:excluded,exceptingWindows:empty];
        let config: Retained<AnyObject> = msg_send![class!(SCStreamConfiguration), new];
        let area: NSRect = msg_send![&*filter, contentRect];
        let scale: f32 = msg_send![&*filter, pointPixelScale];
        let width = (area.size.width * scale as f64).round() as usize;
        let height = (area.size.height * scale as f64).round() as usize;
        if width == 0 || height == 0 {
            return fail("无法确定屏幕像素尺寸");
        }
        let _: () = msg_send![&*config,setWidth:width];
        let _: () = msg_send![&*config,setHeight:height];
        let _: () = msg_send![&*config,setPixelFormat:u32::from_be_bytes(*b"BGRA")];
        let _: () = msg_send![&*config,setShowsCursor:Bool::NO];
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
        // A static desktop may deliver only the initial frame, before start completion.
        let handle = Retained::as_ptr(&stream) as usize;
        {
            let mut state = STATE.lock().unwrap();
            if state.capture
                != (CaptureStamp {
                    generation: id,
                    token,
                })
            {
                return;
            }
            state.meter = Some(feedback::Meter::new());
            state.received = None;
            state.pixel = None;
            state.frames = 0;
            state.snapshot = Some(SnapshotSource {
                filter: filter.clone(),
                config: config.clone(),
            });
            state.active = handle as u64;
        }
        let handle = Retained::into_raw(stream) as usize;
        let completion_tx = tx.clone();
        let callback = RcBlock::new(move |error: Obj| {
            if !error.is_null() {
                stop_token(token);
                drop(Retained::from_raw(handle as Obj));
                let _ = completion_tx.send(Event::Video(
                    id,
                    token,
                    Err(capture_error(error, "屏幕采集启动失败，请重试")),
                ));
            } else if completion_tx
                .send(Event::Video(id, token, Ok(handle)))
                .is_err()
            {
                stop_token(token);
                drop(Retained::from_raw(handle as Obj));
            }
        });
        let _: () = msg_send![handle as Obj,startCaptureWithCompletionHandler:&*callback];
    });
    let _: () = msg_send![class!(SCShareableContent),getShareableContentExcludingDesktopWindows:Bool::YES,onScreenWindowsOnly:Bool::YES,completionHandler:&*block];
}
pub fn stop_token(token: CaptureToken) {
    if !token.is_valid() {
        return;
    }
    let mut state = STATE.lock().unwrap();
    if state.capture.token != token {
        return;
    }
    state.capture = CaptureStamp::default();
    state.active = 0;
    state.frames = 0;
    state.pixel = None;
    state.snapshot = None;
    state.received = None;
    state.meter = None;
    NEW.notify_all();
    state.query = None;
    state.hit = None;
    state.revision = state.revision.saturating_add(1);
    state.pending = false;
}
pub unsafe fn accept(handle: usize, token: CaptureToken) -> Option<Stream> {
    let capture = STATE.lock().unwrap().capture;
    if !capture.is_valid() || capture.token != token {
        unsafe {
            if let Some(object) = Retained::from_raw(handle as Obj) {
                let _: () = msg_send![&*object,stopCaptureWithCompletionHandler:NIL];
            }
        }
        return None;
    }
    Retained::from_raw(handle as Obj).map(|object| Stream { object, token })
}

// Read one retained stream buffer per new frame. Never hold the producer lock during Vision.
pub(super) fn resolve_latest(query: &str, after: &mut FrameMark) -> Result<Option<NSRect>, String> {
    let (pixel, capture) = {
        let state = STATE.lock().unwrap();
        if state.active == 0 || !state.capture.is_valid() {
            return Err("屏幕感知已关闭".into());
        }
        if after.capture.is_valid() && after.capture != state.capture {
            return Err("屏幕感知已变化".into());
        }
        let frame = state.frames;
        if frame <= after.sequence {
            return Ok(None);
        }
        let Some(p) = state.pixel.as_ref() else {
            return Ok(None);
        };
        *after = FrameMark {
            capture: state.capture,
            sequence: frame,
        };
        (Pixel(unsafe { CFRetain(p.0) }), state.capture)
    };
    let hit = unsafe { locate(pixel.0, query) };
    if !capture_is_current(capture) {
        return Err("屏幕感知已变化".into());
    }
    Ok(hit)
}

pub(super) fn observation(
    image: bool,
    after: Option<FrameMark>,
    cancel: &crate::task::Cancel,
) -> Result<(String, Reference), String> {
    Reference::acquire(after, cancel)?.encode(image)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_permission_failures_keep_the_hard_block_code() {
        let permission = capture_error_reason(Some(-3801), "屏幕采集启动失败，请重试");
        assert_eq!(permission, screen_permission_error());
        assert!(permission.starts_with("[BLOCKED_PERMISSION_SCREEN]"));

        let missing = screen_permission_error();
        assert!(missing.starts_with("[BLOCKED_PERMISSION_SCREEN]"));

        let transient = capture_error_reason(Some(-3802), "屏幕采集启动失败，请重试");
        assert_eq!(transient, "屏幕采集启动失败，请重试");
        assert!(!transient.starts_with("[BLOCKED_"));
    }

    #[test]
    fn capture_tokens_are_unique_and_only_the_selected_capture_is_current() {
        let first = CaptureToken::next();
        let second = CaptureToken::next();
        assert!(first.is_valid() && second.is_valid());
        assert_ne!(first, second);

        let first_stamp = CaptureStamp {
            generation: 1,
            token: first,
        };
        let second_stamp = CaptureStamp {
            generation: 2,
            token: second,
        };
        assert_ne!(first_stamp, second_stamp);
        assert!(first_stamp.is_valid());
        assert!(!CaptureStamp::default().is_valid());
    }

    #[test]
    fn task_capture_never_stops_or_claims_a_user_stream() {
        let mut ownership = CaptureOwnership::default();
        let user = CaptureToken::next();
        assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Start);
        assert_eq!(ownership.request(CaptureOwner::User), CaptureRequest::Start);

        assert_eq!(ownership.begin(CaptureOwner::User, user), None);
        assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Wait);
        assert_eq!(ownership.finish(user, true), Some(CaptureOwner::User));
        assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Reuse);
        assert_eq!(ownership.stop_task(), None);
        assert_eq!(ownership.owner(), Some(CaptureOwner::User));
        assert_eq!(ownership.token(), Some(user));
    }

    #[test]
    fn task_stream_is_reused_only_by_the_task_and_can_be_stopped_by_it() {
        let mut ownership = CaptureOwnership::default();
        let task = CaptureToken::next();
        assert_eq!(ownership.begin(CaptureOwner::Task, task), None);
        assert_eq!(ownership.finish(task, true), Some(CaptureOwner::Task));
        assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Reuse);
        // A user toggle must cancel/replace the task owner explicitly rather
        // than silently reclassifying the existing stream as user-owned.
        assert_eq!(ownership.request(CaptureOwner::User), CaptureRequest::Wait);
        assert_eq!(ownership.stop_task(), Some(task));
        assert!(!ownership.is_requested());
    }

    #[test]
    fn late_callbacks_cannot_retire_or_replace_a_new_capture_generation() {
        let mut ownership = CaptureOwnership::default();
        let old = CaptureToken::next();
        let new = CaptureToken::next();
        assert_eq!(ownership.begin(CaptureOwner::Task, old), None);
        assert_eq!(ownership.begin(CaptureOwner::Task, new), Some(old));
        assert_eq!(ownership.finish(old, true), None);
        assert_eq!(ownership.finish(old, false), None);
        assert!(!ownership.stop_token(old));
        assert_eq!(ownership.token(), Some(new));
        assert_eq!(ownership.finish(new, true), Some(CaptureOwner::Task));
    }

    #[test]
    fn capture_ownership_accepts_one_current_receipt_and_cleans_up_failures() {
        let mut ownership = CaptureOwnership::default();
        let current = CaptureToken::next();
        assert_eq!(ownership.begin(CaptureOwner::User, current), None);
        assert_eq!(ownership.finish(current, true), Some(CaptureOwner::User));
        assert_eq!(ownership.finish(current, true), None);
        assert_eq!(ownership.finish(current, false), None);
        assert_eq!(ownership.owner(), Some(CaptureOwner::User));
        assert_eq!(ownership.token(), Some(current));
        assert_eq!(ownership.stop_task(), None);

        let failed = CaptureToken::next();
        assert_eq!(ownership.begin(CaptureOwner::Task, failed), Some(current));
        assert_eq!(ownership.finish(failed, false), Some(CaptureOwner::Task));
        assert!(!ownership.is_requested());
        assert_eq!(ownership.owner(), None);
        assert_eq!(ownership.token(), None);
        assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Start);
    }

    #[test]
    fn expired_capture_callbacks_cannot_clear_or_replace_the_new_stream() {
        let mut ownership = CaptureOwnership::default();
        let old = CaptureToken::next();
        let new = CaptureToken::next();
        assert_eq!(ownership.begin(CaptureOwner::Task, old), None);
        assert_eq!(ownership.finish(old, true), Some(CaptureOwner::Task));
        assert_eq!(ownership.begin(CaptureOwner::Task, new), Some(old));
        assert_eq!(ownership.finish(old, true), None);
        assert_eq!(ownership.finish(old, false), None);
        assert_eq!(ownership.finish(new, true), Some(CaptureOwner::Task));
        assert_eq!(ownership.finish(old, true), None);
        assert_eq!(ownership.finish(old, false), None);
        assert!(!ownership.stop_token(old));
        assert_eq!(ownership.owner(), Some(CaptureOwner::Task));
        assert_eq!(ownership.token(), Some(new));
        assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Reuse);
        assert_eq!(ownership.stop_task(), Some(new));
    }
}
