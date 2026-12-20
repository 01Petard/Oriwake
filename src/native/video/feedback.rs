use super::*;
use std::time::Duration;

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferGetWidth(buf: Obj) -> usize;
    fn CVPixelBufferGetHeight(buf: Obj) -> usize;
    fn CVPixelBufferGetPixelFormatType(buf: Obj) -> u32;
    fn CVPixelBufferLockBaseAddress(buf: Obj, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buf: Obj, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(buf: Obj) -> *mut c_void;
    fn CVPixelBufferGetBytesPerRow(buf: Obj) -> usize;
}

pub(super) struct Meter {
    start: Instant,
    count: u64,

    detail: String,
}
impl Meter {
    pub(super) fn new() -> Self {
        Self {
            start: Instant::now(),
            count: 0,

            detail: String::new(),
        }
    }
}
pub(in crate::native) fn tooltip() -> Option<String> {
    let mut s = STATE.lock().unwrap();
    let pixel = s.pixel.as_ref()?.0;
    let received = s.received?;
    let m = s.meter.as_mut()?;
    if m.start.elapsed() < Duration::from_secs(1) {
        return None;
    }
    let now = Instant::now();
    let count = FRAMES.load(Ordering::Relaxed);
    let rate = (count - m.count) as f64 / now.duration_since(m.start).as_secs_f64().max(0.001);
    m.start = now;
    m.count = count;

    let (w, h) = dimensions(pixel);
    Some(format!(
        "停止任务并关闭屏幕感知 · {w} × {h}\n采集更新 {rate:.1} 帧/秒 · 距上帧 {} ms（静止时可为零帧）{}",
        received.elapsed().as_millis(),
        m.detail
    ))
}
fn dimensions(pixel: Obj) -> (usize, usize) {
    unsafe { (CVPixelBufferGetWidth(pixel), CVPixelBufferGetHeight(pixel)) }
}

// Wait for a fresh callback and a short quiet period. Animated desktops
// must still make progress. A quiet desktop with no new frame fails closed.
fn wait_for(
    after: Option<u64>,
    count: u64,
    age: Option<Duration>,
    elapsed: Duration,
) -> Result<Option<Duration>, String> {
    let cap = Duration::from_secs(2);
    if let Some(age) = age
        && after.is_none_or(|n| count > n)
    {
        let quiet = Duration::from_millis(80).saturating_sub(age);
        let budget = Duration::from_millis(320).saturating_sub(elapsed);
        if after.is_none() || quiet.is_zero() || budget.is_zero() {
            return Ok(None);
        }
        return Ok(Some(quiet.min(budget)));
    }
    if elapsed >= cap {
        return Err(if after.is_some() {
            "操作后没有收到新画面，无法核实结果，请查看原窗口"
        } else {
            "没有收到屏幕帧，请检查录屏权限"
        }
        .into());
    }
    Ok(Some(cap - elapsed))
}

pub(in crate::native) struct Reference {
    pixel: Pixel,
    generation: u64,
    received: Instant,
    prep: Duration,
}
impl Reference {
    pub(super) fn acquire(
        after: Option<u64>,
        cancel: &crate::task::Cancel,
    ) -> Result<Self, String> {
        let start = Instant::now();
        let mut s = STATE.lock().unwrap();
        let generation = GENERATION.load(Ordering::Acquire);
        loop {
            cancel.check()?;
            if generation == 0 || generation != GENERATION.load(Ordering::Acquire) {
                return Err("屏幕感知已变化".into());
            }
            let Some(delay) = wait_for(
                after,
                FRAMES.load(Ordering::Relaxed),
                s.received.map(|t| t.elapsed()),
                start.elapsed(),
            )?
            else {
                break;
            };
            s = NEW
                .wait_timeout(s, delay.min(Duration::from_millis(40)))
                .unwrap()
                .0;
        }
        let pixel = s.pixel.as_ref().ok_or("没有可用画面")?;
        Ok(Self {
            pixel: Pixel(unsafe { CFRetain(pixel.0) }),
            generation,
            received: s.received.unwrap(),
            prep: Duration::ZERO,
        })
    }
    pub(super) fn encode(mut self, image: bool) -> Result<(String, Self), String> {
        let start = Instant::now();
        let data = objc2::rc::autoreleasepool(|_| unsafe {
            let ci: Obj =
                msg_send![class!(CIImage),imageWithCVPixelBuffer:self.pixel.0.cast::<CVBuffer>()];
            encode_observation(ci, image)
        })?;
        self.prep = start.elapsed();
        self.check()?;
        Ok((data, self))
    }
    pub(in crate::native) fn check(&self) -> Result<(), String> {
        if GENERATION.load(Ordering::Acquire) != self.generation {
            return Err("屏幕感知已变化".into());
        }
        Ok(())
    }
    pub(in crate::native) fn report(&self, model: Duration) {
        let mut s = STATE.lock().unwrap();
        if self.check().is_ok()
            && let Some(m) = &mut s.meter
        {
            m.detail = format!(
                "\n最近一轮 · 预处理 {} ms · 模型往返 {} ms · 返回时帧龄 {} ms",
                self.prep.as_millis(),
                model.as_millis(),
                self.received.elapsed().as_millis()
            );
        }
    }
    pub(in crate::native) fn verify(&self, size: NSSize, at: NSPoint) -> Result<(), String> {
        let current = {
            let s = STATE.lock().unwrap();
            self.check()?;
            let p = s.pixel.as_ref().ok_or("无法复核目标")?;
            Pixel(unsafe { CFRetain(p.0) })
        };
        if dimensions(self.pixel.0) != dimensions(current.0)
            || patch(&self.pixel, size, at)? != patch(&current, size, at)?
        {
            return Err("目标附近画面已变化，已停止，请重新发起任务".into());
        }
        self.check()
    }
}

// Compare the original BGRA pixels, never JPEG or OCR output. The pointer
// is excluded at capture time so moving it to confirm doesn't change a patch.
fn patch(p: &Pixel, size: NSSize, at: NSPoint) -> Result<Vec<u8>, String> {
    let (w, h) = dimensions(p.0);
    let x = (at.x * w as f64 / size.width) as usize;
    let y = (at.y * h as f64 / size.height) as usize;
    if x >= w || y >= h {
        return Err("目标超出画面".into());
    }
    struct ReadLock(Obj);
    impl Drop for ReadLock {
        fn drop(&mut self) {
            unsafe {
                CVPixelBufferUnlockBaseAddress(self.0, 1);
            }
        }
    }
    unsafe {
        if CVPixelBufferGetPixelFormatType(p.0) != u32::from_be_bytes(*b"BGRA")
            || CVPixelBufferLockBaseAddress(p.0, 1) != 0
        {
            return Err("无法读取目标区域".into());
        }
        let _lock = ReadLock(p.0);
        let base = CVPixelBufferGetBaseAddress(p.0).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRow(p.0);
        if base.is_null() || stride < w * 4 {
            return Err("无效的画面布局".into());
        }
        let left = x.saturating_sub(16);
        let len = ((x + 17).min(w) - left) * 4;
        let mut out = Vec::with_capacity(len * 33);
        for row in y.saturating_sub(16)..(y + 17).min(h) {
            out.extend_from_slice(std::slice::from_raw_parts(
                base.add(row * stride + left * 4),
                len,
            ));
        }
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retina_patch_is_local_and_clips_at_edges() {
        unsafe extern "C" {
            fn CVPixelBufferCreate(
                a: Obj,
                w: usize,
                h: usize,
                fmt: u32,
                attrs: Obj,
                out: *mut Obj,
            ) -> i32;
        }
        unsafe {
            let mut buf = NIL;
            assert_eq!(
                CVPixelBufferCreate(NIL, 100, 80, u32::from_be_bytes(*b"BGRA"), NIL, &mut buf),
                0
            );
            let pixel = Pixel(buf);
            let size = NSSize::new(50., 40.);
            let middle = NSPoint::new(25., 20.);
            let corner = NSPoint::new(0., 0.);
            assert_eq!(CVPixelBufferLockBaseAddress(buf, 0), 0);
            let stride = CVPixelBufferGetBytesPerRow(buf);
            CVPixelBufferGetBaseAddress(buf)
                .cast::<u8>()
                .write_bytes(0, stride * 80);
            assert_eq!(CVPixelBufferUnlockBaseAddress(buf, 0), 0);
            let original = patch(&pixel, size, middle).unwrap();
            let edge = patch(&pixel, size, corner).unwrap();
            assert_eq!(edge.len(), 17 * 17 * 4);
            assert_eq!(CVPixelBufferLockBaseAddress(buf, 0), 0);
            CVPixelBufferGetBaseAddress(buf)
                .cast::<u8>()
                .add(40 * stride + 50 * 4)
                .write(255);
            assert_eq!(CVPixelBufferUnlockBaseAddress(buf, 0), 0);
            assert_ne!(patch(&pixel, size, middle).unwrap(), original);
            assert_eq!(patch(&pixel, size, corner).unwrap(), edge);
            assert!(patch(&pixel, size, NSPoint::new(50., 40.)).is_err());
        }
    }
    #[test]
    fn first_frame_and_quiet_frame_are_ready() {
        assert_eq!(
            wait_for(None, 1, Some(Duration::ZERO), Duration::ZERO),
            Ok(None)
        );
        assert_eq!(
            wait_for(
                Some(1),
                2,
                Some(Duration::from_millis(80)),
                Duration::from_millis(90)
            ),
            Ok(None)
        );
    }
    #[test]
    fn animation_is_bounded_but_stale_frames_never_pass() {
        let check = |count, ms| {
            wait_for(
                Some(4),
                count,
                Some(Duration::ZERO),
                Duration::from_millis(ms),
            )
        };
        assert_eq!(check(5, 300), Ok(Some(Duration::from_millis(20))));
        assert_eq!(check(6, 320), Ok(None));
        assert!(check(4, 2000).is_err());
        assert!(wait_for(None, 0, None, Duration::from_secs(2)).is_err());
    }
}
