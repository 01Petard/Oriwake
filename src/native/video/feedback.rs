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
    let count = s.frames;
    let m = s.meter.as_mut()?;
    if m.start.elapsed() < Duration::from_secs(1) {
        return None;
    }
    let now = Instant::now();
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
    after: Option<FrameMark>,
    count: u64,
    age: Option<Duration>,
    elapsed: Duration,
) -> Result<Option<Duration>, String> {
    let cap = Duration::from_secs(2);
    if let Some(age) = age
        && after.is_none_or(|mark| count > mark.sequence)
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
            "[BLOCKED_WINDOW_NOT_READY] 操作后没有收到新画面，无法核实结果，请查看原窗口"
        } else {
            "[BLOCKED_PERMISSION_SCREEN] 没有收到屏幕帧，请检查录屏权限"
        }
        .into());
    }
    Ok(Some(cap - elapsed))
}

pub(in crate::native) struct Reference {
    pixel: Pixel,
    capture: CaptureStamp,
    sequence: u64,
    received: Instant,
    prep: Duration,
}

pub(in crate::native) struct PixelSamples {
    pub width: usize,
    pub height: usize,
    pub mask: Vec<bool>,
    pub origin: NSPoint,
    pub step: NSSize,
}

impl Reference {
    pub(in crate::native) fn acquire(
        after: Option<FrameMark>,
        cancel: &crate::task::Cancel,
    ) -> Result<Self, String> {
        let start = Instant::now();
        let mut s = STATE.lock().unwrap();
        let capture = s.capture;
        loop {
            cancel.check()?;
            if !capture.is_valid() || s.capture != capture || s.active == 0 {
                return Err("屏幕感知已变化".into());
            }
            if after.is_some_and(|mark| mark.capture != capture) {
                return Err("屏幕感知已变化".into());
            }
            let count = s.frames;
            if start.elapsed() >= Duration::from_millis(320)
                && (s.received.is_none() || after.is_some_and(|mark| count <= mark.sequence))
            {
                drop(s);
                return Self::snapshot(capture, cancel);
            }
            let Some(delay) = wait_for(
                after,
                count,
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
        let pixel = s
            .pixel
            .as_ref()
            .ok_or("[BLOCKED_PERMISSION_SCREEN] 没有可用的屏幕画面")?;
        Ok(Self {
            pixel: Pixel(unsafe { CFRetain(pixel.0) }),
            capture,
            sequence: s.frames,
            received: s.received.unwrap(),
            prep: Duration::ZERO,
        })
    }
    pub(in crate::native) fn capture(&self) -> CaptureStamp {
        self.capture
    }
    pub(in crate::native) fn frame(&self) -> FrameMark {
        FrameMark {
            capture: self.capture,
            sequence: self.sequence,
        }
    }
    pub(in crate::native) fn sequence(&self) -> u64 {
        self.sequence
    }
    // Local-only speculative OCR: while the model is deciding, inspect at
    // most one changed region. A caller must compare the returned pixels
    // against its current frame before it can use the text.
    pub(in crate::native) fn prefetch_window(
        capture: CaptureStamp,
        mut after: u64,
        region: NSRect,
        screen: NSSize,
        prior: &WindowPixels,
        cancel: &crate::task::Cancel,
    ) -> Result<Option<(WindowPixels, String)>, String> {
        let deadline = Instant::now() + Duration::from_millis(1600);
        while Instant::now() < deadline {
            let Some(mut reference) = Self::next_window_frame(capture, after, deadline, cancel)?
            else {
                break;
            };
            after = reference.sequence;
            if prior.matches(&reference, region, screen)? {
                continue;
            }
            // Allow a brief app-render interval while the independent model
            // request proceeds. Only the latest snapshot can be cached.
            let settle = deadline.min(Instant::now() + Duration::from_millis(180));
            while Instant::now() < settle {
                let Some(next) =
                    Self::next_window_frame(capture, reference.sequence, settle, cancel)?
                else {
                    break;
                };
                reference = next;
            }
            if prior.matches(&reference, region, screen)? {
                after = reference.sequence;
                continue;
            }
            cancel.check()?;
            let pixels = reference.copy_window(region, screen)?;
            let (text, reference) = reference.window_text(region, screen)?;
            reference.check()?;
            cancel.check()?;
            return Ok(Some((pixels, text)));
        }
        Ok(None)
    }
    // Wait for the newest eligible frame. The capture callback only retains
    // one frame; neither waiting nor inspecting pixels holds the producer lock.
    pub(in crate::native) fn next_window_frame(
        capture: CaptureStamp,
        after: u64,
        deadline: Instant,
        cancel: &crate::task::Cancel,
    ) -> Result<Option<Self>, String> {
        let mut s = STATE.lock().unwrap();
        loop {
            cancel.check()?;
            if !capture.is_valid() || s.capture != capture || s.active == 0 {
                return Err("屏幕感知已变化".into());
            }
            let sequence = s.frames;
            if sequence > after
                && let (Some(pixel), Some(received)) = (&s.pixel, s.received)
            {
                return Ok(Some(Self {
                    pixel: Pixel(unsafe { CFRetain(pixel.0) }),
                    capture,
                    sequence,
                    received,
                    prep: Duration::ZERO,
                }));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            s = NEW
                .wait_timeout(s, remaining.min(Duration::from_millis(20)))
                .unwrap()
                .0;
        }
    }
    pub(in crate::native) fn snapshot(
        capture: CaptureStamp,
        cancel: &crate::task::Cancel,
    ) -> Result<Self, String> {
        cancel.check()?;
        let timing = crate::performance::Span::new("screen_snapshot");
        let (source, before) = {
            let state = STATE.lock().unwrap();
            if !capture.is_valid() || capture != state.capture || state.active == 0 {
                return Err("屏幕感知已变化".into());
            }
            let source = state
                .snapshot
                .as_ref()
                .ok_or("[BLOCKED_PERMISSION_SCREEN] 没有可用的屏幕采集配置")?;
            (source.clone(), state.frames)
        };
        let (tx, rx) = std::sync::mpsc::channel();
        objc2::rc::autoreleasepool(|_| unsafe {
            let callback = RcBlock::new(move |sample: Obj, error: Obj| {
                let pixel = if sample.is_null() || !error.is_null() {
                    NIL
                } else {
                    CMSampleBufferGetImageBuffer(sample)
                };
                let result = if pixel.is_null() {
                    Err("[BLOCKED_PERMISSION_SCREEN] 无法取得新的屏幕画面")
                } else {
                    Ok(Pixel(CFRetain(pixel)))
                };
                let _ = tx.send(result);
            });
            let _: () = msg_send![class!(SCScreenshotManager), captureSampleBufferWithFilter:&*source.filter, configuration:&*source.config, completionHandler:&*callback];
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let pixel = loop {
            cancel.check()?;
            if !capture_is_current(capture) {
                return Err("屏幕感知已变化".into());
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(result) => break result?,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                _ => {
                    return Err(
                        "[BLOCKED_WINDOW_NOT_READY] 操作后未能取得新画面，请检查原窗口".into(),
                    );
                }
            }
        };
        cancel.check()?;
        let mut state = STATE.lock().unwrap();
        if state.capture != capture || state.active == 0 {
            return Err("屏幕感知已变化".into());
        }
        // A resumed stream can supply a newer observation while the snapshot
        // is in flight. Do not overwrite its frame with a delayed callback.
        if state.frames == before {
            state.pixel = Some(pixel);
            state.received = Some(Instant::now());
            state.frames = state.frames.saturating_add(1);
            if state.query.is_some() {
                state.pending = true;
            }
            NEW.notify_all();
        }
        let pixel = state
            .pixel
            .as_ref()
            .ok_or("[BLOCKED_PERMISSION_SCREEN] 没有可用的屏幕画面")?;
        let result = Self {
            pixel: Pixel(unsafe { CFRetain(pixel.0) }),
            capture,
            sequence: state.frames,
            received: state
                .received
                .ok_or("[BLOCKED_PERMISSION_SCREEN] 没有可用的屏幕画面")?,
            prep: Duration::ZERO,
        };
        timing.record("ready", serde_json::json!({}));
        Ok(result)
    }
    pub(in crate::native) fn acquire_window(
        after: Option<FrameMark>,
        frame: NSRect,
        screen: NSSize,
        prior: Option<&WindowPixels>,
        cancel: &crate::task::Cancel,
    ) -> Result<(Self, Option<WindowPixels>), String> {
        let Some(after_mark) = after else {
            let reference = Self::acquire(None, cancel)?;
            let pixels = reference.copy_window(frame, screen).ok();
            return Ok((reference, pixels));
        };
        let start = Instant::now();
        let capture = STATE.lock().unwrap().capture;
        if after_mark.capture.is_valid() && after_mark.capture != capture {
            return Err("屏幕感知已变化".into());
        }
        let mut reference = match Self::next_window_frame(
            capture,
            after_mark.sequence,
            start + Duration::from_millis(320),
            cancel,
        )? {
            Some(frame) => frame,
            None => Self::snapshot(capture, cancel)?,
        };
        let Ok(mut pixels) = reference.copy_window(frame, screen) else {
            let reference = Self::acquire(Some(after_mark), cancel)?;
            return Ok((reference, None));
        };
        // An unchanged target receives the full settle budget to allow delayed
        // app updates. Unrelated animation outside it does not reset the timer.
        let cap = (start + Duration::from_millis(320))
            .max(reference.received + Duration::from_millis(80));
        // A quick toolbar or scrollbar redraw can arrive before the actual
        // page scroll. Keep a minimum observation interval after dispatch.
        let earliest = start + Duration::from_millis(240);
        let mut changed_at = reference.received;
        loop {
            let deadline =
                window_settle_deadline(cap, earliest, changed_at, prior == Some(&pixels));
            if Instant::now() >= deadline {
                break;
            }
            let Some(next) =
                Self::next_window_frame(capture, reference.sequence, deadline, cancel)?
            else {
                break;
            };
            if !pixels.matches(&next, frame, screen)? {
                pixels = next.copy_window(frame, screen)?;
                changed_at = next.received;
            }
            reference = next;
        }
        reference.check()?;
        cancel.check()?;
        Ok((reference, Some(pixels)))
    }
    pub(in crate::native) fn copy_window(
        &self,
        frame: NSRect,
        screen: NSSize,
    ) -> Result<WindowPixels, String> {
        let region = PixelRegion::window(&self.pixel, frame, screen)?;
        let mut bytes = Vec::with_capacity(region.byte_len()?);
        region.with_rows(&self.pixel, |row| {
            bytes.extend_from_slice(row);
            true
        })?;
        Ok(WindowPixels {
            capture: self.capture,
            sequence: self.sequence,
            region,
            bytes,
        })
    }
    pub(in crate::native) fn age(&self) -> Duration {
        self.received.elapsed()
    }
    pub(in crate::native) fn sample_window(
        &self,
        frame: NSRect,
        screen: NSSize,
        matches: impl Fn(&[u8]) -> bool,
    ) -> Result<PixelSamples, String> {
        let region = PixelRegion::window(&self.pixel, frame, screen)?;
        let sx = region.display_width as f64 / screen.width;
        let sy = region.display_height as f64 / screen.height;
        let dx = (3. * sx).round().max(1.) as usize;
        let dy = (3. * sy).round().max(1.) as usize;
        let width = region.width.div_ceil(dx);
        let height = region.height.div_ceil(dy);
        let mut mask = Vec::with_capacity(width * height);
        let mut y = 0usize;
        region.with_rows(&self.pixel, |row| {
            if y.is_multiple_of(dy) {
                mask.extend(row.chunks_exact(4).step_by(dx).map(&matches));
            }
            y += 1;
            true
        })?;
        Ok(PixelSamples {
            width,
            height,
            mask,
            origin: NSPoint::new(region.left as f64 / sx, region.top as f64 / sy),
            step: NSSize::new(dx as f64 / sx, dy as f64 / sy),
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
    pub(in crate::native) fn window_text(
        mut self,
        frame: NSRect,
        screen: NSSize,
    ) -> Result<(String, Self), String> {
        let start = Instant::now();
        let (width, height) = dimensions(self.pixel.0);
        let crop = window_crop(frame, screen, width, height)?;
        let data = objc2::rc::autoreleasepool(|_| unsafe {
            let ci: Obj =
                msg_send![class!(CIImage),imageWithCVPixelBuffer:self.pixel.0.cast::<CVBuffer>()];
            if ci.is_null() {
                return Err("无法读取画面");
            }
            let cropped: Obj = msg_send![ci,imageByCroppingToRect:crop];
            encode_observation(cropped, false)
        })?;
        self.prep = start.elapsed();
        self.check()?;
        Ok((data, self))
    }
    pub(in crate::native) fn check(&self) -> Result<(), String> {
        if !capture_is_current(self.capture) {
            return Err("屏幕感知已变化".into());
        }
        Ok(())
    }
    pub(in crate::native) fn report(&self, model: Duration) {
        let mut s = STATE.lock().unwrap();
        if s.capture == self.capture
            && s.active != 0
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
            if s.capture != self.capture || s.active == 0 {
                return Err("屏幕感知已变化".into());
            }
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
    pub(in crate::native) fn same_patch(
        &self,
        later: &Self,
        screen: NSSize,
        at: NSPoint,
    ) -> Result<bool, String> {
        if self.capture != later.capture || dimensions(self.pixel.0) != dimensions(later.pixel.0) {
            return Err("目标画面已变化，无法核对原目标".into());
        }
        Ok(patch(&self.pixel, screen, at)? == patch(&later.pixel, screen, at)?)
    }
}

fn window_settle_deadline(
    cap: Instant,
    earliest: Instant,
    changed_at: Instant,
    unchanged: bool,
) -> Instant {
    if unchanged {
        cap
    } else {
        cap.min(earliest.max(changed_at + Duration::from_millis(80)))
    }
}

// AX uses top-left points; CI uses bottom-left pixels. Only expose fully
// visible pixels on the captured main display, rounded inward at the edges.
fn window_crop(
    frame: NSRect,
    screen: NSSize,
    width: usize,
    height: usize,
) -> Result<NSRect, String> {
    if screen.width <= 0. || screen.height <= 0. || width == 0 || height == 0 {
        return Err("无法确定屏幕范围".into());
    }
    let sx = width as f64 / screen.width;
    let sy = height as f64 / screen.height;
    let left = (frame.origin.x.max(0.) * sx).ceil();
    let right = ((frame.origin.x + frame.size.width).min(screen.width) * sx).floor();
    let top = (frame.origin.y.max(0.) * sy).ceil();
    let bottom = ((frame.origin.y + frame.size.height).min(screen.height) * sy).floor();
    if ![left, right, top, bottom].iter().all(|n| n.is_finite()) || right <= left || bottom <= top {
        return Err("目标窗口不在主显示器可读取范围内".into());
    }
    Ok(NSRect::new(
        NSPoint::new(left, height as f64 - bottom),
        NSSize::new(right - left, bottom - top),
    ))
}

// Copy at most one target window into task-local memory. Keeping an old
// SCStream pixel buffer across remote requests can starve the capture pool.
#[derive(Debug, PartialEq, Eq)]
struct PixelRegion {
    display_width: usize,
    display_height: usize,
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}
impl PixelRegion {
    fn window(pixel: &Pixel, frame: NSRect, screen: NSSize) -> Result<Self, String> {
        let (width, height) = dimensions(pixel.0);
        let crop = window_crop(frame, screen, width, height)?;
        Ok(Self {
            display_width: width,
            display_height: height,
            left: crop.origin.x as usize,
            top: height - (crop.origin.y + crop.size.height) as usize,
            width: crop.size.width as usize,
            height: crop.size.height as usize,
        })
    }
    fn byte_len(&self) -> Result<usize, String> {
        self.width
            .checked_mul(self.height)
            .and_then(|n| n.checked_mul(4))
            .filter(|n| *n <= 32 * 1024 * 1024)
            .ok_or("目标区域过大，无法缓存像素".into())
    }
    fn with_rows(
        &self,
        pixel: &Pixel,
        mut inspect: impl FnMut(&[u8]) -> bool,
    ) -> Result<bool, String> {
        let (width, height) = dimensions(pixel.0);
        if (width, height) != (self.display_width, self.display_height)
            || self.left + self.width > width
            || self.top + self.height > height
        {
            return Err("目标区域已变化".into());
        }
        self.byte_len()?;
        struct ReadLock(Obj);
        impl Drop for ReadLock {
            fn drop(&mut self) {
                unsafe {
                    CVPixelBufferUnlockBaseAddress(self.0, 1);
                }
            }
        }
        unsafe {
            if CVPixelBufferGetPixelFormatType(pixel.0) != u32::from_be_bytes(*b"BGRA")
                || CVPixelBufferLockBaseAddress(pixel.0, 1) != 0
            {
                return Err("无法读取目标区域".into());
            }
            let _lock = ReadLock(pixel.0);
            let base = CVPixelBufferGetBaseAddress(pixel.0).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRow(pixel.0);
            if base.is_null() || stride < width * 4 {
                return Err("无效的画面布局".into());
            }
            for row in self.top..self.top + self.height {
                let bytes = std::slice::from_raw_parts(
                    base.add(row * stride + self.left * 4),
                    self.width * 4,
                );
                if !inspect(bytes) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(in crate::native) struct WindowPixels {
    capture: CaptureStamp,
    sequence: u64,
    region: PixelRegion,
    bytes: Vec<u8>,
}
impl WindowPixels {
    pub(in crate::native) fn sequence(&self) -> u64 {
        self.sequence
    }

    pub(in crate::native) fn matches(
        &self,
        reference: &Reference,
        frame: NSRect,
        screen: NSSize,
    ) -> Result<bool, String> {
        if reference.capture != self.capture
            || PixelRegion::window(&reference.pixel, frame, screen)? != self.region
        {
            return Ok(false);
        }
        let mut offset = 0;
        self.region.with_rows(&reference.pixel, |row| {
            let end = offset + row.len();
            let identical = self.bytes[offset..end] == *row;
            offset = end;
            identical
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::native) enum ActionVerification {
    #[default]
    SubmittedUnverified,
    Changed,
    Verified,
}

impl ActionVerification {
    pub(in crate::native) fn label(self) -> &'static str {
        match self {
            Self::SubmittedUnverified => "submitted_unverified",
            Self::Changed => "changed",
            Self::Verified => "verified",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::native) struct ActionReceipt {
    pub window_changed: bool,
    pub pixels_changed: bool,
    pub frame_changed: bool,
    pub focus_changed: bool,
    pub verification: ActionVerification,
}

impl ActionReceipt {
    pub(in crate::native) fn transition_verified(&self) -> bool {
        matches!(
            self.verification,
            ActionVerification::Changed | ActionVerification::Verified
        ) || self.window_changed
            || self.pixels_changed
            || self.frame_changed
            || self.focus_changed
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
    fn unchanged_target_waits_for_update_but_unrelated_animation_does_not_delay_a_changed_region() {
        let now = Instant::now();
        let cap = now + Duration::from_millis(320);
        let earliest = now + Duration::from_millis(240);
        assert_eq!(window_settle_deadline(cap, earliest, now, true), cap);
        assert_eq!(window_settle_deadline(cap, earliest, now, false), earliest);
        assert_eq!(
            window_settle_deadline(cap, earliest, now + Duration::from_millis(300), false),
            cap
        );
    }
    #[test]
    fn cache_compares_exact_target_pixels_and_capture_generation() {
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
            let reference = Reference {
                pixel: Pixel(buf),
                capture: CaptureStamp {
                    generation: 1,
                    token: CaptureToken(1),
                },
                sequence: 1,
                received: Instant::now(),
                prep: Duration::ZERO,
            };
            let screen = NSSize::new(50., 40.);
            let frame = NSRect::new(NSPoint::new(10., 10.), NSSize::new(20., 20.));
            assert_eq!(CVPixelBufferLockBaseAddress(buf, 0), 0);
            let stride = CVPixelBufferGetBytesPerRow(buf);
            CVPixelBufferGetBaseAddress(buf)
                .cast::<u8>()
                .write_bytes(0, stride * 80);
            assert_eq!(CVPixelBufferUnlockBaseAddress(buf, 0), 0);
            let cached = reference.copy_window(frame, screen).unwrap();
            assert!(cached.matches(&reference, frame, screen).unwrap());
            assert_eq!(CVPixelBufferLockBaseAddress(buf, 0), 0);
            *CVPixelBufferGetBaseAddress(buf).cast::<u8>() = 1;
            assert_eq!(CVPixelBufferUnlockBaseAddress(buf, 0), 0);
            assert!(cached.matches(&reference, frame, screen).unwrap());
            assert_eq!(CVPixelBufferLockBaseAddress(buf, 0), 0);
            *CVPixelBufferGetBaseAddress(buf)
                .cast::<u8>()
                .add(40 * stride + 40 * 4) = 1;
            assert_eq!(CVPixelBufferUnlockBaseAddress(buf, 0), 0);
            assert!(!cached.matches(&reference, frame, screen).unwrap());
            assert_ne!(cached, reference.copy_window(frame, screen).unwrap());
            let mut current = reference.copy_window(frame, screen).unwrap();
            current.capture.token = CaptureToken(2);
            assert!(!current.matches(&reference, frame, screen).unwrap());
        }
    }
    #[test]
    fn window_crop_maps_ax_points_to_retina_ci_pixels() {
        let screen = NSSize::new(1000., 800.);
        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        assert_eq!(
            window_crop(rect(100., 200., 400., 300.), screen, 2000, 1600).unwrap(),
            rect(200., 600., 800., 600.)
        );
        assert_eq!(
            window_crop(rect(-10., 750., 70., 90.), screen, 2000, 1600).unwrap(),
            rect(0., 0., 120., 100.)
        );
        assert!(window_crop(rect(1001., 0., 200., 200.), screen, 2000, 1600).is_err());
        assert_eq!(
            window_crop(rect(10.1, 20.1, 5.8, 6.8), screen, 2000, 1600).unwrap(),
            rect(21., 1547., 10., 12.)
        );
    }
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
        let mark = |sequence| FrameMark {
            sequence,
            ..FrameMark::default()
        };
        assert_eq!(
            wait_for(None, 1, Some(Duration::ZERO), Duration::ZERO),
            Ok(None)
        );
        assert_eq!(
            wait_for(
                Some(mark(1)),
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
                Some(FrameMark {
                    sequence: 4,
                    ..FrameMark::default()
                }),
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
