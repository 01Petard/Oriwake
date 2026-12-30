// [INPUT]: NSPanel、配色和窗口尺寸。
// [OUTPUT]: 构造悬浮岛及共用原生控件。
// [POS]: 为 ui 和 settings 提供面板与共用控件。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// All primary surfaces share one key panel and one draft text field.
use super::*;
pub const WIDTH: f64 = 536.;
pub const CHAT: f64 = 462.;
pub const CONFIG: f64 = 556.;
// Settings adds a 140pt sidebar on the left of the original form column.
pub const CONFIG_W: f64 = 676.;
pub const MINI: f64 = 40.;
pub const MW: f64 = 300.;
// Distance between the top of the visible screen and the docked island.
pub const DOCK_GAP: f64 = 6.;
// Compact bar geometry shared by the builder (ui.rs) and the meter tick.
pub const BAR_X: f64 = 14.;
pub const BAR_W: f64 = 2.4;
pub const BAR_GAP: f64 = 3.4;
pub const BAR_HEIGHTS: [f64; 5] = [5., 10., 16., 9., 6.];
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Surface {
    Chat,
    Config,
    Mini,
}
impl Surface {
    pub fn size(self) -> (f64, f64) {
        match self {
            Self::Chat => (WIDTH, CHAT),
            Self::Config => (CONFIG_W, CONFIG),
            Self::Mini => (MW, MINI),
        }
    }
}
unsafe extern "C-unwind" fn hover(_: &AnyObject, _: Sel, event: Obj) {
    let tracking: Obj = msg_send![event, trackingArea];
    if tracking.is_null() {
        return;
    }
    let data: Obj = msg_send![tracking, userInfo];
    let ty: usize = msg_send![event, type];
    if copy_hover(data, ty == 8) {
        return;
    }
    let reference: Obj = msg_send![data,objectForKey:&*ns("button")];
    if reference.is_null() {
        return;
    }
    let v: Obj = msg_send![reference, nonretainedObjectValue];
    let enabled: Bool = msg_send![v, isEnabled];
    let layer: Obj = msg_send![v, layer];
    let col: Obj = msg_send![class!(NSColor),colorWithSRGBRed:0.5f64,green:0.51f64,blue:0.56f64,alpha:if ty==8 && enabled.as_bool(){0.14f64}else{0.0f64}];
    let cg: *mut CGColor = msg_send![col, CGColor];
    let _: () = msg_send![layer,setBackgroundColor:cg];
}
pub(super) unsafe fn copy_hover(data: Obj, entered: bool) -> bool {
    let button: Obj = msg_send![data,objectForKey:&*ns("messageCopy")];
    if button.is_null() {
        return false;
    }
    hide(button, !entered);
    true
}
pub unsafe fn register_hover(b: &mut ClassBuilder) {
    b.add_method(sel!(mouseEntered:), hover as unsafe extern "C-unwind" fn(_, _, _));
    b.add_method(sel!(mouseExited:), hover as unsafe extern "C-unwind" fn(_, _, _));
}
unsafe fn track(v: Obj, d: Obj, f: NSRect) {
    let _: () = msg_send![v,setWantsLayer:Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let _: () = msg_send![layer,setCornerRadius:if f.size.width>150.{9f64}else{f.size.height/2.}];
    let reference: Obj = msg_send![class!(NSValue),valueWithNonretainedObject:v];
    let info: Obj = msg_send![class!(NSDictionary),dictionaryWithObject:reference,forKey:&*ns("button")];
    let a: Allocated<AnyObject> = msg_send![class!(NSTrackingArea), alloc];
    // EnteredAndExited | ActiveAlways | InVisibleRect.
    let a: Retained<AnyObject> = msg_send![a,initWithRect:NSRect::default(),options:0x281usize,owner:d,userInfo:info];
    let _: () = msg_send![v,addTrackingArea:&*a];
}
unsafe extern "C-unwind" fn can_key(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}
pub unsafe fn window() -> Obj {
    let mut cls = ClassBuilder::new(c"WaliIslandPanel", class!(NSPanel)).unwrap();
    cls.add_method(
        sel!(canBecomeKeyWindow),
        can_key as unsafe extern "C-unwind" fn(_, _) -> _,
    );
    let cls = cls.register();
    let a: Allocated<AnyObject> = msg_send![cls, alloc];
    let s = visible();
    let (w, h) = Surface::Mini.size();
    let origin = saved_origin()
        .map(|p| clamp_origin(p, (w, h), s, 0.))
        .unwrap_or_else(|| dock_point(s, (w, h)));
    let frame = rect(origin.x, origin.y, w, h);
    let w: Retained<AnyObject> = msg_send![a,initWithContentRect:frame,styleMask:0usize,backing:2usize,defer:Bool::NO];
    let w = Retained::into_raw(w);
    let _: () = msg_send![w,setTitle:&*ns("WaLi-Skydive")];
    let _: () = msg_send![w,setHidesOnDeactivate:Bool::NO];
    let _: () = msg_send![w,setFloatingPanel:Bool::YES];
    let _: () = msg_send![w,setHasShadow:Bool::YES];
    let _: () = msg_send![w,setMovableByWindowBackground:Bool::YES];
    let _: () = msg_send![w,setLevel:4isize];
    let _: () = msg_send![w,setCollectionBehavior:257usize];
    let _: () = msg_send![w,setOpaque:Bool::NO];
    let clear: Obj = msg_send![class!(NSColor), clearColor];
    let _: () = msg_send![w,setBackgroundColor:clear];
    w
}
unsafe fn visible() -> NSRect {
    let s: Obj = msg_send![class!(NSScreen), mainScreen];
    msg_send![s, visibleFrame]
}
unsafe fn screen_rect(win: Obj) -> NSRect {
    let s: Obj = msg_send![win, screen];
    if s.is_null() {
        visible()
    } else {
        msg_send![s, visibleFrame]
    }
}
// First-launch home: top centre of the visible screen, just below the menu bar.
pub fn dock_point(available: NSRect, size: (f64, f64)) -> NSPoint {
    let (w, h) = size;
    NSPoint::new(
        available.origin.x + (available.size.width - w) * 0.5,
        available.origin.y + (available.size.height - h).max(0.) - DOCK_GAP,
    )
}
// Keep the whole panel inside the visible screen area with an optional margin.
pub fn clamp_origin(p: NSPoint, size: (f64, f64), available: NSRect, margin: f64) -> NSPoint {
    let (w, h) = size;
    let min_x = available.origin.x + margin;
    let max_x = (available.origin.x + available.size.width - w - margin).max(min_x);
    let min_y = available.origin.y + margin;
    let max_y = (available.origin.y + available.size.height - h - margin).max(min_y);
    NSPoint::new(p.x.clamp(min_x, max_x), p.y.clamp(min_y, max_y))
}
unsafe fn saved_origin() -> Option<NSPoint> {
    let d = defaults();
    let stored: Obj = msg_send![d, objectForKey: &*ns("islandX")];
    if stored.is_null() {
        return None;
    }
    let x: f64 = msg_send![d, doubleForKey: &*ns("islandX")];
    let y: f64 = msg_send![d, doubleForKey: &*ns("islandY")];
    Some(NSPoint::new(x, y))
}
unsafe fn remember_origin(p: NSPoint) {
    let d = defaults();
    let _: () = msg_send![d, setDouble: p.x, forKey: &*ns("islandX")];
    let _: () = msg_send![d, setDouble: p.y, forKey: &*ns("islandY")];
}
pub fn target(from: NSRect, available: NSRect, state: Surface) -> NSRect {
    let (w, h) = state.size();
    let center = from.origin.x + from.size.width * 0.5;
    let x = (center - w * 0.5).clamp(
        available.origin.x,
        (available.origin.x + available.size.width - w).max(available.origin.x),
    );
    // A bar sitting on the top dock line opens downward and closes back onto
    // the same line; anywhere else the bottom edge stays put instead.
    let top = from.origin.y + from.size.height;
    let edge = available.origin.y + available.size.height - DOCK_GAP;
    let y = if (top - edge).abs() <= 2. {
        edge - h
    } else {
        from.origin.y.clamp(
            available.origin.y,
            (available.origin.y + available.size.height - h).max(available.origin.y),
        )
    };
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
// Dragging the compact bar anywhere that is not a control moves the panel.
thread_local! {
    static DRAG: std::cell::Cell<Option<(NSPoint, NSPoint)>> = const { std::cell::Cell::new(None) };
}
fn grip_class() -> &'static objc2::runtime::AnyClass {
    static CLS: std::sync::OnceLock<&'static objc2::runtime::AnyClass> = std::sync::OnceLock::new();
    let cls: &'static objc2::runtime::AnyClass = CLS.get_or_init(|| {
        let mut b = ClassBuilder::new(c"WaliGripView", class!(NSView)).unwrap();
        unsafe {
            b.add_method(sel!(mouseDown:), grip_down as unsafe extern "C-unwind" fn(_, _, _));
            b.add_method(sel!(mouseDragged:), grip_drag as unsafe extern "C-unwind" fn(_, _, _));
            b.add_method(sel!(mouseUp:), grip_up as unsafe extern "C-unwind" fn(_, _, _));
            b.add_method(
                sel!(acceptsFirstMouse:),
                grip_first as unsafe extern "C-unwind" fn(_, _, _) -> _,
            );
            b.register()
        }
    });
    cls
}
unsafe extern "C-unwind" fn grip_first(_: &AnyObject, _: Sel, _: Obj) -> Bool {
    Bool::YES
}
fn pointer() -> NSPoint {
    unsafe { msg_send![class!(NSEvent), mouseLocation] }
}
unsafe extern "C-unwind" fn grip_down(view: &AnyObject, _: Sel, event: Obj) {
    let win: Obj = msg_send![view, window];
    if win.is_null() {
        return;
    }
    let clicks: isize = msg_send![event, clickCount];
    if clicks >= 2 {
        DRAG.set(None);
        dispatch(|a| a.dock_island());
        return;
    }
    let frame: NSRect = msg_send![win, frame];
    DRAG.set(Some((pointer(), frame.origin)));
}
unsafe extern "C-unwind" fn grip_drag(view: &AnyObject, _: Sel, _: Obj) {
    let Some((start, origin)) = DRAG.get() else {
        return;
    };
    let win: Obj = msg_send![view, window];
    if win.is_null() {
        return;
    }
    let now = pointer();
    let p = NSPoint::new(origin.x + now.x - start.x, origin.y + now.y - start.y);
    let p = clamp_origin(p, Surface::Mini.size(), screen_rect(win), 0.);
    let _: () = msg_send![win, setFrameOrigin: p];
}
unsafe extern "C-unwind" fn grip_up(_: &AnyObject, _: Sel, _: Obj) {
    if DRAG.take().is_some() {
        dispatch(|a| a.remember_position());
    }
}
pub unsafe fn hide(v: Obj, hidden: bool) {
    let _: () = msg_send![v,setHidden:Bool::new(hidden)];
}
pub unsafe fn group(parent: Obj, f: NSRect) -> Obj {
    let v: Retained<AnyObject> = msg_send![class!(NSView), new];
    add(parent, Retained::as_ptr(&v) as Obj, f)
}
pub unsafe fn rgb(r: u8, g: u8, b: u8) -> Obj {
    msg_send![class!(NSColor),colorWithSRGBRed:r as f64/255.,green:g as f64/255.,blue:b as f64/255.,alpha:1f64]
}
pub unsafe fn alpha(r: u8, g: u8, b: u8, a: f64) -> Obj {
    msg_send![class!(NSColor),colorWithSRGBRed:r as f64/255.,green:g as f64/255.,blue:b as f64/255.,alpha:a]
}
// Stratos navy used by the compact bar (same family as the app icon).
pub unsafe fn mini_fill() -> Obj {
    rgb(12, 17, 34)
}
pub unsafe fn accent() -> Obj {
    rgb(47, 99, 231)
}
pub unsafe fn ink() -> Obj {
    msg_send![class!(NSColor), labelColor]
}
pub unsafe fn muted() -> Obj {
    msg_send![class!(NSColor), secondaryLabelColor]
}
pub unsafe fn paper() -> Obj {
    msg_send![class!(NSColor), textBackgroundColor]
}
pub unsafe fn wash() -> Obj {
    msg_send![class!(NSColor), windowBackgroundColor]
}
pub unsafe fn line() -> Obj {
    msg_send![class!(NSColor), separatorColor]
}
pub unsafe fn card(w: Obj, f: NSRect, color: Obj, r: f64, border: bool) -> Obj {
    let b: Retained<AnyObject> = msg_send![class!(NSBox), new];
    let b = add(w, Retained::as_ptr(&b) as Obj, f);
    let _: () = msg_send![b,setBoxType:4usize];
    let _: () = msg_send![b,setTitlePosition:0usize];
    let _: () = msg_send![b,setCornerRadius:r];
    let _: () = msg_send![b,setFillColor:color];
    let _: () = msg_send![b,setBorderColor:line()];
    let _: () = msg_send![b,setBorderWidth:if border{0.65f64}else{0f64}];
    b
}
unsafe fn add_gradient(layer: Obj, f: NSRect, stops: &[(Obj, f64)], start: NSPoint, end: NSPoint) {
    let g: Retained<AnyObject> = msg_send![class!(CAGradientLayer), new];
    let _: () = msg_send![&*g, setFrame: f];
    let cs: Vec<*mut CGColor> = stops
        .iter()
        .map(|(c, _)| {
            let col: &AnyObject = &**c;
            msg_send![col, CGColor]
        })
        .collect();
    let arr: Obj = msg_send![
        class!(NSArray),
        arrayWithObjects: cs.as_ptr() as *const Obj,
        count: cs.len()
    ];
    let _: () = msg_send![&*g, setColors: arr];
    let ls: Vec<Retained<AnyObject>> = stops
        .iter()
        .map(|(_, l)| msg_send![class!(NSNumber), numberWithDouble: *l])
        .collect();
    let larr: Obj = msg_send![
        class!(NSArray),
        arrayWithObjects: ls.as_ptr() as *const Obj,
        count: ls.len()
    ];
    let _: () = msg_send![&*g, setLocations: larr];
    let _: () = msg_send![&*g, setStartPoint: start];
    let _: () = msg_send![&*g, setEndPoint: end];
    let _: () = msg_send![&*g, setCornerRadius: f.size.height / 2.];
    let _: () = msg_send![&*g, setMasksToBounds: Bool::YES];
    let _: () = msg_send![layer, addSublayer: &*g];
}
// The compact bar: one capsule that is also the drag handle. Deep navy glass
// with a cyan rim light, a hairline border and a soft drop shadow.
unsafe fn mini_plate(parent: Obj, f: NSRect) {
    let g: Retained<AnyObject> = msg_send![grip_class(), new];
    let g = add(parent, Retained::as_ptr(&g) as Obj, f);
    let _: () = msg_send![g, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![g, layer];
    let _: () = msg_send![layer, setCornerRadius: f.size.height / 2.];
    let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
    let _: () = msg_send![layer, setBorderWidth: 0.6f64];
    let border: *mut CGColor = msg_send![alpha(150, 190, 255, 0.15), CGColor];
    let _: () = msg_send![layer, setBorderColor: border];
    let fill: *mut CGColor = msg_send![mini_fill(), CGColor];
    let _: () = msg_send![layer, setBackgroundColor: fill];
    add_gradient(
        layer,
        f,
        &[(rgb(30, 42, 75), 0.), (rgb(15, 22, 44), 0.55), (rgb(13, 17, 35), 1.)],
        NSPoint::new(0.5, 1.),
        NSPoint::new(0.5, 0.),
    );
    add_gradient(
        layer,
        f,
        &[
            (alpha(64, 214, 246, 0.24), 0.),
            (alpha(86, 140, 255, 0.07), 0.5),
            (alpha(86, 140, 255, 0.), 1.),
        ],
        NSPoint::new(0., 0.55),
        NSPoint::new(0.52, 0.45),
    );
}
pub unsafe fn base(w: Obj, state: Surface) -> Obj {
    let (wid, h) = state.size();
    let v = group(w, rect(0., 0., wid, h));
    if state == Surface::Mini {
        mini_plate(v, rect(0., 0., wid, h));
    } else {
        card(v, rect(0., 0., wid, h), paper(), 25., true);
    }
    v
}
pub unsafe fn typeface(v: Obj, pt: f64, weight: f64) {
    let font: Obj = msg_send![class!(NSFont),systemFontOfSize:pt,weight:weight];
    let _: () = msg_send![v,setFont:font];
}
pub unsafe fn center(v: Obj) {
    let _: () = msg_send![v,setAlignment:1isize];
}
pub unsafe fn tint(v: Obj, color: Obj) {
    let _: () = msg_send![v,setTextColor:color];
}
pub unsafe fn flat(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect) -> Obj {
    let v = button(w, d, title, tag, f);
    let _: () = msg_send![v,setBordered:Bool::NO];
    let _: () = msg_send![v,setFocusRingType:1usize];
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
    let _: () = msg_send![v,setToolTip:&*ns(title)];
    typeface(v, 13., 0.23);
    let _: () = msg_send![v,setContentTintColor:ink()];
    track(v, d, f);
    v
}
pub unsafe fn pill(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect, primary: bool) -> Obj {
    pill_tone(
        w,
        d,
        title,
        tag,
        f,
        if primary { accent() } else { paper() },
        if primary { rgb(255, 255, 255) } else { ink() },
    )
    .1
}
// Pill with an explicit fill / label colour. Returns (group, button) so the
// whole control (rounded card included) can be hidden or moved as one unit.
pub unsafe fn pill_tone(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect, bg: Obj, fg: Obj) -> (Obj, Obj) {
    let g = group(w, f);
    let f = rect(0., 0., f.size.width, f.size.height);
    let primary: Bool = msg_send![bg, isEqual: accent()];
    card(g, f, bg, f.size.height / 2., !primary.as_bool());
    let v = flat(g, d, title, tag, f);
    let _: () = msg_send![v,setContentTintColor:fg];
    (g, v)
}
pub unsafe fn glyph(v: Obj, name: &str, title: &str, pt: f64, color: Obj) {
    let image: Obj =
        msg_send![class!(NSImage),imageWithSystemSymbolName:&*ns(name),accessibilityDescription:&*ns(title)];
    if !image.is_null() {
        let cfg: Obj = msg_send![class!(NSImageSymbolConfiguration),configurationWithPointSize:pt,weight:0.20f64];
        let img: Obj = msg_send![image,imageWithSymbolConfiguration:cfg];
        let _: () = msg_send![v,setImage:img];
        let _: () = msg_send![v,setImagePosition:1usize];
    }
    let _: () = msg_send![v,setContentTintColor:color];
    let _: () = msg_send![v,setToolTip:&*ns(title)];
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
}
pub unsafe fn icon(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect, name: &str) -> Obj {
    let v = flat(w, d, title, tag, f);
    glyph(v, name, title, 16., ink());
    v
}
pub unsafe fn plain(w: Obj, title: &str, hint: &str, f: NSRect, secure: bool) -> Obj {
    let v = field(w, secure, hint, f);
    let _: () = msg_send![v,setBezeled:Bool::NO];
    let _: () = msg_send![v,setBordered:Bool::NO];
    let _: () = msg_send![v,setDrawsBackground:Bool::NO];
    let _: () = msg_send![v,setFocusRingType:1usize];
    let _: () = msg_send![v,setUsesSingleLineMode:Bool::YES];
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
    typeface(v, 14., 0.);
    v
}
pub unsafe fn wave(w: Obj, x: f64, y: f64, scale: f64) -> Vec<Obj> {
    [7., 14., 24., 15., 31., 40., 25., 17., 28., 18., 9.]
        .into_iter()
        .enumerate()
        .map(|(i, h)| {
            let t = i as f64 / 10.;
            let col = rgb((60. + 142. * t) as u8, (159. - 73. * t) as u8, 249);
            card(
                w,
                rect(x + i as f64 * 6.2 * scale, y - h * scale / 2., 4. * scale, h * scale),
                col,
                2. * scale,
                false,
            )
        })
        .collect()
}
// Cyan → sky → violet, the icon's glow; brighter while the microphone is live.
pub unsafe fn wave_rgb(t: f64, active: bool) -> Obj {
    let (a, b, c) = if active {
        ((128, 231, 255), (120, 178, 255), (178, 150, 255))
    } else {
        ((52, 198, 242), (88, 152, 255), (146, 108, 250))
    };
    let (from, to, k) = if t < 0.5 {
        (a, b, t / 0.5)
    } else {
        (b, c, (t - 0.5) / 0.5)
    };
    let mix = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * k).round() as u8;
    rgb(mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}
pub unsafe fn wave_mini(w: Obj, x: f64, cy: f64) -> Vec<Obj> {
    let n = BAR_HEIGHTS.len();
    BAR_HEIGHTS
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let t = i as f64 / (n - 1) as f64;
            card(
                w,
                rect(x + i as f64 * (BAR_W + BAR_GAP), cy - h / 2., BAR_W, *h),
                wave_rgb(t, false),
                BAR_W / 2.,
                false,
            )
        })
        .collect()
}
pub unsafe fn paint_wave(bars: &[Obj], active: bool) {
    let n = bars.len().max(2) - 1;
    for (i, &bar) in bars.iter().enumerate() {
        let t = i as f64 / n as f64;
        let _: () = msg_send![bar, setFillColor: wave_rgb(t, active)];
    }
}
#[derive(Clone, Copy)]
pub struct Transition {
    start: Instant,
    from: NSRect,
    to: NSRect,
    old: Surface,
    new: Surface,
}
fn ease(t: f64) -> f64 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
impl Transition {
    fn frame(&self, t: f64) -> NSRect {
        let p = ease(t / 0.86);
        let lerp = |a: f64, b: f64| (a + (b - a) * p).round();
        NSRect::new(
            NSPoint::new(
                lerp(self.from.origin.x, self.to.origin.x),
                lerp(self.from.origin.y, self.to.origin.y),
            ),
            NSSize::new(
                lerp(self.from.size.width, self.to.size.width),
                lerp(self.from.size.height, self.to.size.height),
            ),
        )
    }
}
pub struct Island {
    pub shell: Obj,
    pub transition: Option<Transition>,
    pub chat: Obj,
    pub mini: Obj,
    pub state: Surface,
    pub back: Surface,
    pub welcome: Obj,
    pub scroll: Obj,
    pub model: Obj,
    pub last_stopping: Option<bool>,
    pub effort: Obj,
    pub mini_mic: Obj,
    pub mini_mic_bg: Obj,
    pub mini_status: Obj,
    pub mini_stop: Obj,
    pub bars: Vec<Obj>,
    pub send_bg: Obj,
    pub send: Obj,
    pub mini_hint: Obj,
    pub meter: f64,
    pub activity: Instant,
    pub rest: (f64, f64),
    pub moved_at: Option<Instant>,
    pub last_icons: Option<(bool, bool, bool)>,
    pub last_title: String,
}

mod surface;
pub(in crate::native) use surface::*;
