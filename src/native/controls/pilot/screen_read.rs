// [INPUT]: 窗口像素与网页区域。
// [OUTPUT]: 预取并读取目标窗口正文。
// [POS]: 由 native/controls/pilot.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// Read the latest OCR directly for the outer planner. This avoids creating a
// second remote agent for a read-only page inspection.
pub(in crate::native) struct WindowRead {
    pub(super) pid: i32,
    pub(super) ax_window: Option<Owned>,
    pub(super) cg: CgWindow,
    pub(super) frame: NSRect,
    pub(super) web_area: Option<Owned>,
    pub(super) region: NSRect,
    pub(super) requested_content_only: bool,
    pub(super) actual_content_only: bool,
    pub(super) snapshot: crate::desktop::coordinator::ObservationSnapshot,
    pub(super) capture: video::CaptureStamp,
    pub(super) sequence: u64,
    pub(super) pixels: Option<std::sync::Arc<video::WindowPixels>>,
    pub(in crate::native) text: String,
    pub(in crate::native) ax_text: bool,
}
pub(in crate::native) struct PrefetchedWindow {
    pub(super) snapshot: crate::desktop::coordinator::ObservationSnapshot,
    pub(super) capture: video::CaptureStamp,
    pub(super) pid: i32,
    pub(super) cg: CgWindow,
    pub(super) frame: NSRect,
    pub(super) web_area: Option<Owned>,
    pub(super) region: NSRect,
    pub(super) requested_content_only: bool,
    pub(super) pixels: video::WindowPixels,
    pub(super) text: String,
}

// Pure data owned by the OCR worker. AX/NSWindow handles never cross the
// thread boundary; the main-thread WindowPrefetch keeps the target identity.
#[derive(Debug)]
struct PrefetchedOcr {
    pub(super) capture: video::CaptureStamp,
    pub(super) region: NSRect,
    pub(super) pixels: video::WindowPixels,
    pub(super) text: String,
}

pub(in crate::native) struct WindowPrefetch {
    pub(super) cancel: Cancel,
    result: mpsc::Receiver<Option<PrefetchedOcr>>,
    worker: std::thread::JoinHandle<()>,
    discarded: bool,
    pub(super) snapshot: crate::desktop::coordinator::ObservationSnapshot,
    pub(super) capture: video::CaptureStamp,
    pub(super) pid: i32,
    pub(super) cg: CgWindow,
    pub(super) frame: NSRect,
    pub(super) web_area: Option<Owned>,
    pub(super) region: NSRect,
    pub(super) requested_content_only: bool,
}
impl WindowPrefetch {
    pub(in crate::native) fn stop(&self) {
        self.cancel.stop();
    }
    pub(in crate::native) fn finished(&self) -> bool {
        self.worker.is_finished()
    }
    pub(in crate::native) fn take_ready(&mut self) -> Option<PrefetchedWindow> {
        if self.discarded {
            return None;
        }
        let ocr = self.result.try_recv().ok().flatten()?;
        if ocr.capture != self.capture || ocr.region != self.region || !video::capture_is_current(self.capture) {
            return None;
        }
        self.discarded = true;
        Some(PrefetchedWindow {
            snapshot: self.snapshot,
            capture: ocr.capture,
            pid: self.pid,
            cg: self.cg,
            frame: self.frame,
            web_area: self.web_area.as_ref().map(|area| Owned(unsafe { CFRetain(area.0) })),
            region: ocr.region,
            requested_content_only: self.requested_content_only,
            pixels: ocr.pixels,
            text: ocr.text,
        })
    }
    pub(in crate::native) fn discard(&mut self) {
        self.stop();
        self.discarded = true;
        let _ = self.result.try_recv();
    }
}
impl Drop for WindowPrefetch {
    fn drop(&mut self) {
        self.stop();
    }
}
impl WindowRead {
    pub(in crate::native) fn start_prefetch(&self, screen: NSSize, scope: &Cancel) -> Option<WindowPrefetch> {
        if !self.requested_content_only || self.actual_content_only || self.ax_text {
            return None;
        }
        if !video::capture_is_current(self.capture)
            || !self.snapshot.is_valid()
            || !scope.snapshot_is_current(self.snapshot).ok()?
        {
            return None;
        }
        let prior = self.pixels.clone()?;
        let snapshot = self.snapshot;
        let capture = self.capture;
        let pid = self.pid;
        let cg = self.cg;
        let frame = self.frame;
        let web_area = self.web_area.as_ref().map(|area| area.clone());
        let requested_content_only = self.requested_content_only;
        let sequence = self.sequence;
        let region = self.region;
        let cancel = scope.worker_scope();
        let token = cancel.clone();
        let (tx, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let timing = crate::diagnostics::performance::Span::new("ocr_prefetch");
            let prefetched = video::Reference::prefetch_window(capture, sequence, region, screen, &prior, &token)
                .ok()
                .flatten()
                .and_then(|(pixels, text)| {
                    format_screen_text(&text).ok().map(|text| PrefetchedOcr {
                        capture,
                        region,
                        pixels,
                        text,
                    })
                });
            let ready = prefetched.is_some() && token.check().is_ok() && video::capture_is_current(capture);
            timing.record("complete", serde_json::json!({"ready":ready}));
            let _ = tx.send(if ready { prefetched } else { None });
        });
        Some(WindowPrefetch {
            cancel,
            result,
            worker,
            discarded: false,
            snapshot,
            capture,
            pid,
            cg,
            frame,
            web_area,
            region,
            requested_content_only,
        })
    }
    pub(super) fn matches_window(&self, ax_window: Option<&Owned>, cg: CgWindow, frame: NSRect) -> bool {
        same_window_geometry(self.cg, self.frame, cg, frame, self.ax_window.is_some())
            && unsafe { same_element(self.ax_window.as_ref(), ax_window) }
    }
    pub(in crate::native) fn same_target(&self, other: &Self) -> bool {
        self.pid == other.pid
            && self.capture == other.capture
            && self.matches_window(other.ax_window.as_ref(), other.cg, other.frame)
            && self.matches_region(other.web_area.as_ref(), other.region)
    }
    fn matches_region(&self, area: Option<&Owned>, region: NSRect) -> bool {
        self.region == region && unsafe { same_element(self.web_area.as_ref(), area) }
    }
    pub(in crate::native) fn requested_content_only(&self) -> bool {
        self.requested_content_only
    }
    pub(in crate::native) fn actual_content_only(&self) -> bool {
        self.actual_content_only
    }
    pub(in crate::native) fn snapshot(&self) -> crate::desktop::coordinator::ObservationSnapshot {
        self.snapshot
    }
    pub(in crate::native) fn still_current(&self, pid: i32, cancel: &Cancel) -> Result<bool, String> {
        cancel.check()?;
        if !cancel.snapshot_is_current(self.snapshot)? {
            return Ok(false);
        }
        if self.pid != pid {
            return Ok(false);
        }
        let resolved = unsafe { resolved_target(pid)? };
        if self.capture != video::current_capture()
            || !video::capture_is_current(self.capture)
            || !self.matches_window(resolved.ax_window.as_ref(), resolved.cg, resolved.frame)
        {
            return Ok(false);
        }
        let (area, region) = match resolved.ax_window.as_ref() {
            Some(window) => read_region(
                &resolved.app,
                window,
                resolved.frame,
                self.requested_content_only,
                cancel,
            )?,
            None => (None, resolved.frame),
        };
        Ok(self.matches_region(area.as_ref(), region))
    }
}
// Only a unique top-level, visible AXWebArea with geometry contained in the
// target window can define a webpage crop. Do not guess browser toolbar sizes.
pub(in crate::native) const WEB_REGION_UNAVAILABLE: &str = "[WEB_REGION_UNAVAILABLE] ";

fn read_region(
    app: &Owned,
    window: &Owned,
    frame: NSRect,
    content_only: bool,
    cancel: &Cancel,
) -> Result<(Option<Owned>, NSRect), String> {
    if !content_only {
        return Ok((None, frame));
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        // The focused web area's outermost ancestor identifies the active pane
        // directly, even when the browser has many tabs or toolbar controls.
        if let Some(mut node) = attr(app.0, "AXFocusedUIElement") {
            let mut focused = None;
            for _ in 0..12 {
                cancel.check()?;
                if CFEqual(node.0, window.0) {
                    if let Some(area) = focused {
                        return Ok(area);
                    }
                    break;
                }
                if string(node.0, "AXRole") == "AXWebArea"
                    && let Some(region) = frame_of(node.0).and_then(|region| visible_web_region(frame, region))
                {
                    focused = Some((Some(Owned(CFRetain(node.0))), region));
                }
                let Some(parent) = attr(node.0, "AXParent") else {
                    break;
                };
                if CFEqual(node.0, parent.0) {
                    break;
                }
                node = parent;
            }
        }
        let mut queue = std::collections::VecDeque::from([Owned(CFRetain(window.0))]);
        let start = Instant::now();
        let mut visited = 0;
        let mut found = None;
        while let Some(node) = queue.pop_front() {
            cancel.check()?;
            if visited >= 100 || start.elapsed() >= Duration::from_millis(250) {
                return Err("无法完整核实网页区域，请改为读取整个窗口".into());
            }
            visited += 1;
            if boolean(node.0, "AXHidden") == Some(true) || boolean(node.0, "AXVisible") == Some(false) {
                continue;
            }
            let role = string(node.0, "AXRole");
            if role == "AXWebArea" {
                if let Some(region) = frame_of(node.0).and_then(|region| visible_web_region(frame, region)) {
                    if found.is_some() {
                        return Err(format!(
                            "{WEB_REGION_UNAVAILABLE}当前窗口有多个可见网页区域，请改为读取整个窗口"
                        ));
                    }
                    found = Some((Some(node), region));
                }
                // Nested frames are part of this webpage, not competing roots.
                continue;
            }
            if matches!(
                role.as_str(),
                "AXToolbar"
                    | "AXButton"
                    | "AXStaticText"
                    | "AXTextField"
                    | "AXMenu"
                    | "AXMenuBar"
                    | "AXCheckBox"
                    | "AXImage"
                    | "AXRadioButton"
                    | "AXPopUpButton"
            ) {
                continue;
            }
            if let Some(children) = attr(node.0, "AXChildren")
                && CFGetTypeID(children.0) == CFArrayGetTypeID()
            {
                let count: usize = msg_send![children.0, count];
                if count > 100usize.saturating_sub(visited + queue.len()) {
                    return Err("无法完整核实网页区域，请改为读取整个窗口".into());
                }
                for i in 0..count {
                    let child: Obj = msg_send![children.0,objectAtIndex:i];
                    if !child.is_null() {
                        queue.push_back(Owned(CFRetain(child)));
                    }
                }
            }
        }
        found.ok_or_else(|| format!("{WEB_REGION_UNAVAILABLE}当前窗口没有唯一可核实的网页正文区域，请改为读取整个窗口"))
    })
}

// Prefer read-only webpage text exposed by the browser. It is scoped to the
// verified AXWebArea and avoids interpreting pixels from an overlapping window
// as webpage content. Some browsers expose text beyond the current viewport;
// scroll readback therefore uses OCR to prove that the viewport changed.
fn web_text(area: &Owned, region: NSRect, cancel: &Cancel) -> Result<Option<String>, String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let mut queue = std::collections::VecDeque::from([Owned(CFRetain(area.0))]);
        let mut output = String::new();
        let started = Instant::now();
        let mut visited = 0;
        let mut partial = false;
        while let Some(node) = queue.pop_front() {
            cancel.check()?;
            if visited >= 280 || started.elapsed() >= Duration::from_millis(250) {
                partial = true;
                break;
            }
            visited += 1;
            if boolean(node.0, "AXHidden") == Some(true)
                || boolean(node.0, "AXVisible") == Some(false)
                || boolean(node.0, "AXProtectedContent") == Some(true)
                || boolean(node.0, "AXEditable") == Some(true)
                || string(node.0, "AXSubrole") == "AXSecureTextField"
            {
                continue;
            }
            if string(node.0, "AXRole") == "AXStaticText" {
                if let Some(bounds) = frame_of(node.0)
                    && bounds.origin.x >= region.origin.x
                    && bounds.origin.y >= region.origin.y
                    && bounds.origin.x + bounds.size.width <= region.origin.x + region.size.width
                    && bounds.origin.y + bounds.size.height <= region.origin.y + region.size.height
                    && let Some(text) = string_value(node.0, "AXValue").or_else(|| string_value(node.0, "AXTitle"))
                {
                    let text = text.trim();
                    if !text.is_empty() {
                        let remaining = 4600usize.saturating_sub(output.chars().count());
                        if text.chars().count() >= remaining {
                            output.extend(text.chars().take(remaining));
                            partial = true;
                            break;
                        }
                        output.push_str(text);
                        output.push('\n');
                    }
                }
                continue;
            }
            if let Some(children) = attr(node.0, "AXChildren")
                && CFGetTypeID(children.0) == CFArrayGetTypeID()
            {
                let count: usize = msg_send![children.0, count];
                let take = count.min(280usize.saturating_sub(visited + queue.len()));
                partial |= take < count;
                for index in 0..take {
                    let child: Obj = msg_send![children.0,objectAtIndex:index];
                    if !child.is_null() {
                        queue.push_back(Owned(CFRetain(child)));
                    }
                }
            }
        }
        cancel.check()?;
        if output.is_empty() {
            return Ok(None);
        }
        if partial {
            output.push_str("[网页可访问性文字未读完，可继续滚动或使用看屏]\n");
        }
        Ok(Some(output))
    })
}

const SHORT_AX_CHARS: usize = 80;
const AX_SETTLE_WINDOW: Duration = Duration::from_millis(750);
const AX_SETTLE_STEP: Duration = Duration::from_millis(180);

pub(super) fn short_ax_text(text: &str) -> bool {
    text.chars().count() <= SHORT_AX_CHARS
}

// Browsers can expose their page shell briefly before the renderer publishes
// the result tree. Keep a more complete read, but prefer the latest read when
// it is at least as complete so a rerender or navigation is never hidden.
pub(super) fn pick_ax_text(best: Option<String>, candidate: Option<String>) -> Option<String> {
    match (best, candidate) {
        (None, candidate) => candidate,
        (best, None) => best,
        (Some(old), Some(new)) if new.chars().count() >= old.chars().count() => Some(new),
        (best, Some(_)) => best,
    }
}
fn visible_web_region(window: NSRect, area: NSRect) -> Option<NSRect> {
    let left = area.origin.x.max(window.origin.x);
    let top = area.origin.y.max(window.origin.y);
    let right = (area.origin.x + area.size.width).min(window.origin.x + window.size.width);
    let bottom = (area.origin.y + area.size.height).min(window.origin.y + window.size.height);
    let width = right - left;
    let height = bottom - top;
    (width >= 80. && height >= 80. && width * height >= window.size.width * window.size.height * 0.1)
        .then_some(NSRect::new(NSPoint::new(left, top), NSSize::new(width, height)))
}
pub(in crate::native) fn read_screen(
    pid: i32,
    size: NSSize,
    after: Option<video::FrameMark>,
    prior: Option<&WindowRead>,
    content_only: bool,
    prefetched: Option<&PrefetchedWindow>,
    cancel: &Cancel,
) -> Result<WindowRead, String> {
    let timing = crate::diagnostics::performance::Span::new("window_ocr");
    let resolved = unsafe { resolved_target(pid)? };
    let frame = resolved.frame;
    let (web_area, region) = match resolved.ax_window.as_ref() {
        Some(window) => read_region(&resolved.app, window, frame, content_only, cancel)?,
        None => (None, frame),
    };
    let target_matches = |old: &WindowRead| {
        old.matches_window(resolved.ax_window.as_ref(), resolved.cg, frame)
            && old.matches_region(web_area.as_ref(), region)
            && old.requested_content_only == content_only
            && old.capture == video::current_capture()
            && video::capture_is_current(old.capture)
    };
    // A write deliberately retires the snapshot it was based on. Physical
    // readback after that write is still allowed, but it cannot reuse the
    // old cache or speculative prefetch result.
    let prior_is_current =
        |old: &WindowRead| target_matches(old) && cancel.snapshot_is_current(old.snapshot).unwrap_or(false);
    let prior = prior.filter(|old| {
        if after.is_some() {
            target_matches(old)
        } else {
            prior_is_current(old)
        }
    });
    if after.is_some() && prior.is_none() {
        return Err("滚动后目标窗口或屏幕感知已变化，无法核实原窗口结果".into());
    }
    let (reference, pixels) =
        video::Reference::acquire_window(after, region, size, prior.and_then(|old| old.pixels.as_deref()), cancel)?;
    if after.is_some() && prior.is_some_and(|old| old.capture != reference.capture()) {
        return Err("滚动后屏幕感知已变化，无法核实原窗口结果".into());
    }
    timing.record("frame", serde_json::json!({"after_action":after.is_some()}));
    let cached = prior.filter(|old| {
        after.is_none()
            && prior_is_current(old)
            && old.capture == reference.capture()
            && pixels.is_some()
            && old.pixels.as_deref() == pixels.as_ref()
    });
    let prefetch = prefetched.filter(|candidate| {
        after.is_none()
            && prior.is_some()
            && candidate.snapshot.is_valid()
            && cancel.snapshot_is_current(candidate.snapshot).unwrap_or(false)
            && candidate.capture == video::current_capture()
            && video::capture_is_current(candidate.capture)
            && candidate.pid == pid
            && candidate.capture == reference.capture()
            && candidate.cg == resolved.cg
            && candidate.frame == frame
            && candidate.region == region
            && candidate.requested_content_only == content_only
            && unsafe { same_element(candidate.web_area.as_ref(), web_area.as_ref()) }
            && pixels.as_ref() == Some(&candidate.pixels)
    });
    let mut accessible = web_area
        .as_ref()
        .filter(|_| after.is_none())
        .and_then(|area| web_text(area, region, cancel).ok().flatten());
    let initial_chars = accessible.as_ref().map_or(0, |text| text.chars().count());
    let mut settle_attempts = 0u32;
    let settle_started = Instant::now();
    if after.is_none() && accessible.as_ref().is_some_and(|text| short_ax_text(text)) {
        while settle_started.elapsed() < AX_SETTLE_WINDOW {
            cancel.check()?;
            if let Some(area) = web_area.as_ref() {
                accessible = pick_ax_text(accessible, web_text(area, region, cancel).ok().flatten());
            }
            settle_attempts += 1;
            if accessible.as_ref().is_some_and(|text| !short_ax_text(text))
                || settle_started.elapsed() >= AX_SETTLE_WINDOW
            {
                break;
            }
            std::thread::sleep(AX_SETTLE_STEP.min(AX_SETTLE_WINDOW.saturating_sub(settle_started.elapsed())));
        }
        timing.record(
            "ax_settle",
            serde_json::json!({
                "initial_chars":initial_chars,
                "final_chars":accessible.as_ref().map_or(0, |text| text.chars().count()),
                "attempts":settle_attempts,
                "waited_ms":settle_started.elapsed().as_millis()
            }),
        );
    }
    cancel.check()?;
    let (output, reference, ax_text) = if let Some(text) = accessible {
        timing.record("ax_content", serde_json::json!({"chars":text.chars().count()}));
        (text, reference, true)
    } else if let Some(old) = cached.filter(|old| !old.ax_text) {
        timing.record("cache_hit", serde_json::json!({"chars":old.text.chars().count()}));
        (old.text.clone(), reference, false)
    } else if let Some(candidate) = prefetch {
        timing.record(
            "prefetch_hit",
            serde_json::json!({"chars":candidate.text.chars().count()}),
        );
        (candidate.text.clone(), reference, false)
    } else {
        let (data, reference) = reference.window_text(region, size)?;
        timing.record("recognized", serde_json::json!({"bytes":data.len()}));
        (format_screen_text(&data)?, reference, false)
    };
    let now = unsafe { resolved_target(pid)? };
    let ax_changed = !unsafe { same_element(resolved.ax_window.as_ref(), now.ax_window.as_ref()) };
    if ax_changed || !same_window_geometry(resolved.cg, frame, now.cg, now.frame, resolved.ax_window.is_some()) {
        timing.record(
            "target_changed",
            serde_json::json!({
                "ax_window_changed":ax_changed,
                "cg_id_changed":resolved.cg.id != now.cg.id,
                "cg_frame_changed":resolved.cg.frame != now.cg.frame,
                "frame_changed":now.frame != frame,
            }),
        );
        return Err("读取时目标窗口变化，请重新观察".into());
    }
    if content_only && let Some(now_window) = now.ax_window.as_ref() {
        let (current_area, current_region) = read_region(&now.app, now_window, frame, true, cancel)?;
        if current_region != region || !unsafe { same_element(web_area.as_ref(), current_area.as_ref()) } {
            return Err("读取时网页正文区域变化，请重新观察".into());
        }
    }
    reference.check()?;
    cancel.check()?;
    let actual_content_only = web_area.is_some();
    let snapshot = crate::desktop::coordinator::ObservationSnapshot::new(
        cancel.session_id(),
        cancel.task_id(),
        cancel.intent_id(),
        cancel.revision(),
    );
    cancel.record_snapshot(snapshot)?;
    Ok(WindowRead {
        pid,
        ax_window: resolved.ax_window,
        cg: resolved.cg,
        frame,
        web_area,
        region,
        requested_content_only: content_only,
        actual_content_only,
        snapshot,
        capture: reference.capture(),
        sequence: reference.sequence(),
        pixels: pixels.map(std::sync::Arc::new),
        text: output,
        ax_text,
    })
}

fn format_screen_text(data: &str) -> Result<String, String> {
    let mut items: Vec<(i32, i32, String)> = serde_json::from_str(data).map_err(|_| "屏幕文字格式无效")?;
    items.sort_by_key(|(x, y, _)| (*y / 8, *x));
    if items.is_empty() {
        return Err("当前窗口没有识别到文字，请等待页面加载或改用视觉操作".into());
    }
    let mut output = String::new();
    let mut remaining: usize = 4600;
    for (_, _, text) in items {
        let line: String = text.chars().take(remaining).collect();
        let count = line.chars().count();
        output.push_str(&line);
        output.push('\n');
        remaining = remaining.saturating_sub(count + 1);
        if remaining == 0 {
            break;
        }
    }
    Ok(output)
}
