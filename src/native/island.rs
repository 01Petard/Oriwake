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
    b.add_method(
        sel!(mouseEntered:),
        hover as unsafe extern "C-unwind" fn(_, _, _),
    );
    b.add_method(
        sel!(mouseExited:),
        hover as unsafe extern "C-unwind" fn(_, _, _),
    );
}
unsafe fn track(v: Obj, d: Obj, f: NSRect) {
    let _: () = msg_send![v,setWantsLayer:Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let _: () = msg_send![layer,setCornerRadius:if f.size.width>150.{9f64}else{f.size.height/2.}];
    let reference: Obj = msg_send![class!(NSValue),valueWithNonretainedObject:v];
    let info: Obj =
        msg_send![class!(NSDictionary),dictionaryWithObject:reference,forKey:&*ns("button")];
    let a: Allocated<AnyObject> = msg_send![class!(NSTrackingArea), alloc];
    // EnteredAndExited | ActiveAlways | InVisibleRect.
    let a: Retained<AnyObject> =
        msg_send![a,initWithRect:NSRect::default(),options:0x281usize,owner:d,userInfo:info];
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
    let w: Retained<AnyObject> =
        msg_send![a,initWithContentRect:frame,styleMask:0usize,backing:2usize,defer:Bool::NO];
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
            b.add_method(
                sel!(mouseDown:),
                grip_down as unsafe extern "C-unwind" fn(_, _, _),
            );
            b.add_method(
                sel!(mouseDragged:),
                grip_drag as unsafe extern "C-unwind" fn(_, _, _),
            );
            b.add_method(
                sel!(mouseUp:),
                grip_up as unsafe extern "C-unwind" fn(_, _, _),
            );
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
unsafe fn mini_plate(parent: Obj, f: NSRect) -> Obj {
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
        &[
            (rgb(25, 35, 66), 0.),
            (rgb(15, 22, 44), 0.55),
            (rgb(9, 13, 27), 1.),
        ],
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
    g
}
// The drawn blade: an accent-lit extension capsule sitting behind the content
// controls, revealed to the right of the sheath when the sword icon is
// toggled. Also a drag handle so the extended bar stays movable.
pub unsafe fn blade_plate(parent: Obj, f: NSRect) -> Obj {
    let g: Retained<AnyObject> = msg_send![grip_class(), new];
    let g = add(parent, Retained::as_ptr(&g) as Obj, f);
    let _: () = msg_send![g, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![g, layer];
    let _: () = msg_send![layer, setCornerRadius: f.size.height / 2.];
    let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
    let _: () = msg_send![layer, setBorderWidth: 0.6f64];
    let border: *mut CGColor = msg_send![alpha(150, 190, 255, 0.22), CGColor];
    let _: () = msg_send![layer, setBorderColor: border];
    let fill: *mut CGColor = msg_send![mini_fill(), CGColor];
    let _: () = msg_send![layer, setBackgroundColor: fill];
    add_gradient(
        layer,
        f,
        &[
            (alpha(64, 214, 246, 0.55), 0.),
            (alpha(58, 132, 255, 0.45), 0.55),
            (alpha(139, 99, 255, 0.42), 1.),
        ],
        NSPoint::new(0., 0.5),
        NSPoint::new(1., 0.5),
    );
    g
}
// SF Symbols ships no sword, so the hilt icon is drawn once as a template
// image (black strokes) and tinted like any system symbol.
pub unsafe fn sword_glyph(v: Obj, out: bool) {
    let img: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
    let img: Retained<AnyObject> = msg_send![img, initWithSize: NSSize::new(17., 16.)];
    let _: () = msg_send![&*img, setTemplate: Bool::YES];
    let _: () = msg_send![&*img, lockFocus];
    let p: Retained<AnyObject> = msg_send![class!(NSBezierPath), bezierPath];
    // Blade: a tapered quad pointing right, the direction the sword extends.
    let _: () = msg_send![&*p, moveToPoint: NSPoint::new(3., 9.)];
    let _: () = msg_send![&*p, lineToPoint: NSPoint::new(12., 9.)];
    let _: () = msg_send![&*p, lineToPoint: NSPoint::new(16.5, 8.)];
    let _: () = msg_send![&*p, lineToPoint: NSPoint::new(12., 7.)];
    let _: () = msg_send![&*p, lineToPoint: NSPoint::new(3., 7.)];
    let _: () = msg_send![&*p, closePath];
    // Crossguard and grip on the left, where the sheath keeps holding it.
    let _: () = msg_send![&*p,
        appendBezierPathWithRect: NSRect::new(NSPoint::new(3.4, 5.4), NSSize::new(1.5, 5.2))];
    let _: () = msg_send![&*p,
        appendBezierPathWithRect: NSRect::new(NSPoint::new(0.8, 7.15), NSSize::new(2.6, 1.7))];
    let _: () = msg_send![&*p, fill];
    let _: () = msg_send![&*img, unlockFocus];
    let _: () = msg_send![v, setImage: Retained::as_ptr(&img)];
    let _: () = msg_send![v, setImagePosition: 1usize];
    let _: () = msg_send![v, setContentTintColor: if out {
        rgb(96, 200, 255)
    } else {
        rgb(198, 210, 236)
    }];
    let tip = if out { "收剑 · 收回剑鞘" } else { "出剑 · 展开剑身" };
    let _: () = msg_send![v, setToolTip: &*ns(tip)];
    let _: () = msg_send![v, setAccessibilityLabel: &*ns(tip)];
}
pub unsafe fn base(w: Obj, state: Surface) -> (Obj, Obj) {
    let (wid, h) = state.size();
    let v = group(w, rect(0., 0., wid, h));
    let plate = if state == Surface::Mini {
        mini_plate(v, rect(0., 0., wid, h))
    } else {
        card(v, rect(0., 0., wid, h), paper(), 25., true);
        NIL
    };
    (v, plate)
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
        if primary { ink() } else { paper() },
        if primary { paper() } else { ink() },
    )
    .1
}
// Pill with an explicit fill / label colour. Returns (group, button) so the
// whole control (rounded card included) can be hidden or moved as one unit.
pub unsafe fn pill_tone(
    w: Obj,
    d: Obj,
    title: &str,
    tag: isize,
    f: NSRect,
    bg: Obj,
    fg: Obj,
) -> (Obj, Obj) {
    let g = group(w, f);
    let f = rect(0., 0., f.size.width, f.size.height);
    let primary: Bool = msg_send![bg, isEqual: ink()];
    card(g, f, bg, f.size.height / 2., !primary.as_bool());
    let v = flat(g, d, title, tag, f);
    let _: () = msg_send![v,setContentTintColor:fg];
    (g, v)
}
pub unsafe fn glyph(v: Obj, name: &str, title: &str, pt: f64, color: Obj) {
    let image: Obj = msg_send![class!(NSImage),imageWithSystemSymbolName:&*ns(name),accessibilityDescription:&*ns(title)];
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
                rect(
                    x + i as f64 * 6.2 * scale,
                    y - h * scale / 2.,
                    4. * scale,
                    h * scale,
                ),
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
    pub send: Obj,
    pub mini_hint: Obj,
    pub plate: Obj,
    pub blade_plate: Obj,
    pub sword: Obj,
    pub expand: Obj,
    pub blade_out: bool,
    pub meter: f64,
    pub activity: Instant,
    pub rest: (f64, f64),
    pub moved_at: Option<Instant>,
    pub last_icons: Option<(bool, bool, bool)>,
    pub last_title: String,
}
impl App {
    fn surface_view(&self, mode: Surface) -> Obj {
        match mode {
            Surface::Config => self.settings.view,
            Surface::Chat => self.island.chat,
            Surface::Mini => self.island.mini,
        }
    }
    unsafe fn draw_transition(&mut self, t: f64) {
        let Some(m) = self.island.transition else {
            return;
        };
        let frame = m.frame(t);
        let incoming = self.surface_view(m.new);
        let outgoing = self.surface_view(m.old);
        let shell = self.island.shell;
        if t >= 1. {
            hide(outgoing, true);
            hide(shell, true);
            for view in [incoming, outgoing] {
                let _: () = msg_send![view,setFrameOrigin:NSPoint::new(0.,0.)];
                let _: () = msg_send![view,setAlphaValue:1f64];
            }
            self.island.transition = None;
        } else {
            let blend = ease((t - 0.16) / 0.62);
            let color = |s| {
                if s == Surface::Mini {
                    mini_fill()
                } else {
                    paper()
                }
            };
            let fill: Obj =
                msg_send![color(m.old),blendedColorWithFraction:blend,ofColor:color(m.new)];
            if !fill.is_null() {
                let _: () = msg_send![shell,setFillColor:fill];
            }
            let _: () = msg_send![shell,setFrame:rect(0.,0.,frame.size.width,frame.size.height)];
            let k = ((frame.size.height - MINI) / (CHAT - MINI)).clamp(0., 1.);
            let radius = MINI / 2. + (25. - MINI / 2.) * k;
            let _: () = msg_send![shell,setCornerRadius:radius];
            hide(shell, false);
            for (view, alpha, width) in [
                (outgoing, 1. - ease(t / 0.24), m.from.size.width),
                (incoming, ease((t - 0.53) / 0.47), m.to.size.width),
            ] {
                let _: () =
                    msg_send![view,setFrameOrigin:NSPoint::new((frame.size.width-width)/2.,0.)];
                let _: () = msg_send![view,setAlphaValue:alpha];
            }
        }
        let _: () = msg_send![self.w,setFrame:frame,display:Bool::YES];
        let _: () = msg_send![self.w, invalidateShadow];
    }
    pub(super) unsafe fn finish_transition(&mut self) {
        self.draw_transition(1.)
    }
    pub(super) unsafe fn switch_surface(&mut self, to: Surface) {
        self.archive.close();
        self.finish_transition();
        let from = self.island.state;
        if from == to {
            return;
        }
        // Drawing the sword only makes sense on the compact bar; retract it
        // before any surface change so the sheath geometry is restored.
        self.set_blade(false, false);
        let _: Bool = msg_send![self.w,makeFirstResponder:NIL];
        self.island.state = to;
        self.compact = to == Surface::Mini;
        let old: NSRect = msg_send![self.w, frame];
        let screen: Obj = msg_send![self.w, screen];
        let available = if screen.is_null() {
            visible()
        } else {
            msg_send![screen, visibleFrame]
        };
        let frame = target(old, available, to);
        let reduced: Bool = msg_send![msg_send_workspace(), accessibilityDisplayShouldReduceMotion];
        let shown: Bool = msg_send![self.w, isVisible];
        let animate = shown.as_bool() && !self.headless && !reduced.as_bool();
        if to != Surface::Config {
            let root = if self.compact {
                self.island.mini
            } else {
                self.island.chat
            };
            let _: () = msg_send![root,addSubview:self.entry];
            let f = if self.compact {
                rect(
                    66.,
                    17.,
                    if self.island.blade_out { 474. } else { 134. },
                    16.,
                )
            } else {
                rect(36., 74., 462., 25.)
            };
            let _: () = msg_send![self.entry,setFrame:f];
            typeface(self.entry, if self.compact { 11.5 } else { 15. }, 0.);
            let appearance: Obj =
                msg_send![class!(NSAppearance),appearanceNamed:&*ns("NSAppearanceNameDarkAqua")];
            let _: () = msg_send![self.entry,setAppearance:if self.compact{appearance}else{NIL}];
            tint(
                self.entry,
                if self.compact {
                    rgb(244, 248, 255)
                } else {
                    ink()
                },
            );
            let attrs: Obj = msg_send![class!(NSMutableDictionary), dictionary];
            let _: () = msg_send![attrs,setObject:if self.compact{rgb(156,170,202)}else{muted()},forKey:&*ns("NSColor")];
            let font: Obj = msg_send![self.entry, font];
            let _: () = msg_send![attrs,setObject:font,forKey:&*ns("NSFont")];
            let a: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
            let a: Retained<AnyObject> = msg_send![a,initWithString:&*ns(if self.compact{"输入消息，或点击麦克风"}else{"输入消息或桌面指令…"}),attributes:attrs];
            let _: () = msg_send![self.entry,setPlaceholderAttributedString:&*a];
        }
        hide(self.surface_view(to), false);
        self.island.transition = Some(Transition {
            start: Instant::now(),
            from: old,
            to: frame,
            old: from,
            new: to,
        });
        if animate {
            self.draw_transition(0.);
            let start = self.island.transition.unwrap().start;
            let block = RcBlock::new(move |timer: Obj| {
                dispatch(|a| {
                    if a.island.transition.is_some_and(|m| m.start == start) {
                        a.draw_transition(start.elapsed().as_secs_f64() / 0.225);
                    }
                    if a.island.transition.is_none_or(|m| m.start != start) {
                        let _: () = msg_send![timer, invalidate];
                    }
                })
            });
            let _: Obj = msg_send![class!(NSTimer),scheduledTimerWithTimeInterval:1.0f64/60.,repeats:Bool::YES,block:&*block];
        } else {
            self.finish_transition()
        }
        if to != Surface::Config {
            let _: Bool = msg_send![self.w,makeFirstResponder:self.entry];
            let editor: Obj = msg_send![self.entry, currentEditor];
            if !editor.is_null() {
                let _: () = msg_send![editor,moveToEndOfDocument:NIL];
            }
        }
        self.refresh_surface();
    }
    pub(super) unsafe fn toggle_compact(&mut self) {
        if self.island.state == Surface::Config {
            return;
        }
        if !self.compact && self.demo.active {
            return set(self.status, "请先退出练习");
        }
        self.switch_surface(if self.compact {
            Surface::Chat
        } else {
            Surface::Mini
        });
    }
    // Sheath ↔ blade. The compact capsule stays put as the sheath; the window
    // grows to the right, progressively revealing the accent-lit blade plate —
    // the drawn-sword moment. The sheath rim lights up while the sword is out.
    pub(super) unsafe fn set_blade(&mut self, out: bool, animate: bool) {
        if self.island.blade_out == out {
            return;
        }
        self.island.blade_out = out;
        let ui = &mut self.island;
        hide(ui.blade_plate, !out);
        sword_glyph(ui.sword, out);
        let layer: Obj = msg_send![ui.plate, layer];
        let border: *mut CGColor = msg_send![if out {
            alpha(96, 200, 255, 0.5)
        } else {
            alpha(150, 190, 255, 0.15)
        }, CGColor];
        let _: () = msg_send![layer, setBorderColor: border];
        let dx = if out { 340. } else { 0. };
        let wide = if out { 474. } else { 134. };
        let _: () = msg_send![self.entry, setFrame: rect(66., 17., wide, 16.)];
        let _: () = msg_send![ui.mini_status, setFrame: rect(66., 4., wide, 12.)];
        for v in [ui.mini_hint, ui.mini_stop] {
            let _: () = msg_send![v, setFrame: rect(206. + dx, 7., 24., 26.)];
        }
        let _: () = msg_send![ui.expand, setFrame: rect(232. + dx, 7., 24., 26.)];
        let _: () = msg_send![ui.mini, setFrame: rect(0., 0., MW + dx, MINI)];
        for v in [ui.mini_mic_bg, ui.mini_mic] {
            let _: () = msg_send![v, setFrame: rect(260. + dx, 5., 30., 30.)];
        }
        let screen = screen_rect(self.w);
        let mut f: NSRect = msg_send![self.w, frame];
        f.size.width = MW + dx;
        let right = screen.origin.x + screen.size.width;
        if f.origin.x + f.size.width > right {
            f.origin.x = (right - f.size.width).max(screen.origin.x);
        }
        if animate && !self.headless {
            let a: Obj = msg_send![self.w, animator];
            let _: () = msg_send![a, setFrame: f, display: Bool::YES];
        } else {
            let _: () = msg_send![self.w, setFrame: f];
        }
        let _: () = msg_send![self.w, invalidateShadow];
    }
    pub(super) unsafe fn toggle_blade(&mut self) {
        if self.island.state != Surface::Mini || self.island.transition.is_some() {
            return;
        }
        self.set_blade(!self.island.blade_out, true);
    }
    pub(super) unsafe fn refresh_surface(&mut self) {
        if self.island.state == Surface::Config {
            return;
        }
        let idle = self.job.is_none() && self.suspended.is_none();
        let busy = !idle
            || self.session.busy
            || self.conversation.session.busy
            || self.resume_voice.is_some()
            || self.mic_on
            || self.video.is_some()
            || self.query.is_some();
        let empty: usize = msg_send![msg_send_string(self.log), length];
        let landing = empty == 0 && !self.demo.active && idle;
        let stopping = !idle
            || self.session.busy
            || self.conversation.session.busy
            || self.resume_voice.is_some()
            || self.query.is_some()
            || self.video.is_some()
            || self.video_pending;
        self.refresh_options(stopping);
        // A drafted follow-up needs a visible send action even during work.
        // The compact bar retains its dedicated stop control.
        let stop_button = stopping && text(self.entry).trim().is_empty();
        let ui = &mut self.island;
        hide(ui.welcome, !landing || self.access.visible);
        hide(ui.scroll, landing || self.access.visible);
        if ui.last_stopping != Some(stop_button) {
            ui.last_stopping = Some(stop_button);
            let (symbol, title, tag, pt) = if stop_button {
                ("stop.fill", "停止", 2isize, 14.)
            } else {
                ("arrow.up", "发送", 1isize, 17.)
            };
            let _: () = msg_send![ui.send,setTag:tag];
            glyph(ui.send, symbol, title, pt, paper());
        }
        let enabled: Bool = msg_send![self.confirm, isEnabled];
        let holder: Obj = msg_send![self.confirm, superview];
        hide(holder, !enabled.as_bool());

        hide(self.status, false);
        let _: () = msg_send![self.status,setFrame:if enabled.as_bool(){rect(24.,120.,360.,20.)}else{rect(24.,120.,487.,20.)}];
        let icons = (
            self.mic_on,
            self.resume_voice.is_some(),
            self.video.is_some(),
        );
        if ui.last_icons != Some(icons) {
            ui.last_icons = Some(icons);
            let mic = if self.resume_voice.is_some() {
                ("stop.fill", "打断")
            } else if self.mic_on {
                ("waveform", "正在听写，点击关闭麦克风")
            } else {
                ("mic.fill", "语音")
            };
            hide(self.listen_button, false);
            glyph(
                self.listen_button,
                mic.0,
                mic.1,
                16.,
                if self.mic_on {
                    rgb(73, 118, 232)
                } else {
                    ink()
                },
            );
            let live = self.mic_on || self.resume_voice.is_some();
            glyph(
                ui.mini_mic,
                mic.0,
                mic.1,
                11.5,
                if live {
                    rgb(255, 255, 255)
                } else {
                    rgb(13, 18, 36)
                },
            );
            let _: () = msg_send![
                ui.mini_mic_bg,
                setFillColor: if live {
                    rgb(58, 132, 255)
                } else {
                    rgb(244, 247, 255)
                }
            ];
            paint_wave(&ui.bars, self.mic_on);
        }
        if self.video.is_some()
            && let Some(tip) = video::tooltip()
        {
            let _: () = msg_send![ui.send,setToolTip:&*ns(&tip)];
        }
        if self.compact {
            hide(ui.mini_stop, !busy);
            hide(ui.mini_hint, busy);
            let hint = if self.job.is_some() && !self.task_activity.is_empty() {
                let mode = if self.conversation.session.busy {
                    "正在回答"
                } else if self.mic_on {
                    "正在听"
                } else {
                    "可继续输入"
                };
                format!("{mode} · {}", self.task_activity)
            } else if self.conversation.session.busy {
                "正在回答 · 可继续输入".into()
            } else if busy
                || text(self.status).contains("失败")
                || text(self.status).contains("权限")
                || text(self.status).contains("请")
            {
                text(self.status)
            } else {
                self.profile.model.clone()
            };
            set(ui.mini_status, &hint);
            tint(
                ui.mini_status,
                if busy {
                    rgb(126, 218, 250)
                } else {
                    rgb(143, 157, 194)
                },
            );
            let _: () = msg_send![ui.mini_status,setToolTip:&*ns(&hint)];
        }
    }
    // Any drag path (grip view or window background) settles into a saved spot.
    pub(super) unsafe fn track_position(&mut self) {
        if self.island.state != Surface::Mini || self.island.transition.is_some() {
            return;
        }
        let frame: NSRect = msg_send![self.w, frame];
        let ui = &mut self.island;
        if (frame.origin.x - ui.rest.0).abs() > 0.01 || (frame.origin.y - ui.rest.1).abs() > 0.01 {
            ui.rest = (frame.origin.x, frame.origin.y);
            ui.moved_at = Some(Instant::now());
        } else if ui.moved_at.is_some_and(|t| t.elapsed().as_millis() >= 450) {
            ui.moved_at = None;
            remember_origin(NSPoint::new(ui.rest.0, ui.rest.1));
        }
    }
    // Double-click on the bar re-docks it at the top centre of the screen.
    pub(super) unsafe fn dock_island(&mut self) {
        if self.island.state != Surface::Mini {
            return;
        }
        let p = dock_point(screen_rect(self.w), Surface::Mini.size());
        let _: () = msg_send![self.w, setFrameOrigin: p];
        self.island.rest = (p.x, p.y);
        self.island.moved_at = None;
        remember_origin(p);
    }
    pub(super) unsafe fn remember_position(&mut self) {
        if self.island.state != Surface::Mini {
            return;
        }
        let frame: NSRect = msg_send![self.w, frame];
        self.island.rest = (frame.origin.x, frame.origin.y);
        self.island.moved_at = None;
        remember_origin(frame.origin);
    }
    pub(super) unsafe fn meter_tick(&mut self) {
        if !self.compact {
            return;
        }
        let volume = self.voice.as_ref().map(|v| v.level()).unwrap_or(0.);
        let ui = &mut self.island;
        let old = ui.meter;
        ui.meter = volume.max(old * 0.80);
        if ui.meter < 0.01 && old < 0.01 {
            return;
        }
        let t = ui.activity.elapsed().as_secs_f64();
        for (i, &bar) in ui.bars.iter().enumerate() {
            let base = BAR_HEIGHTS[i];
            let h =
                base + (23. - base) * ui.meter * (0.65 + 0.35 * (t * 17. + i as f64 * 1.7).sin());
            let _: () = msg_send![
                bar,
                setFrame: rect(
                    BAR_X + i as f64 * (BAR_W + BAR_GAP),
                    MINI / 2. - h / 2.,
                    BAR_W,
                    h
                )
            ];
        }
    }
}
#[repr(C)]
pub struct CGColor {
    _private: (),
}
unsafe impl objc2::encode::RefEncode for CGColor {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
}
unsafe fn msg_send_workspace() -> Obj {
    msg_send![class!(NSWorkspace), sharedWorkspace]
}
unsafe fn msg_send_string(v: Obj) -> Obj {
    msg_send![v, string]
}

// Render only the app's synthetic demo views, never desktop pixels.
unsafe fn export(v: Obj, path: &str) {
    let _: () = msg_send![v, layoutSubtreeIfNeeded];
    let bounds: NSRect = msg_send![v, bounds];
    let bitmap: Obj = msg_send![v,bitmapImageRepForCachingDisplayInRect:bounds];
    assert!(!bitmap.is_null());
    let _: () = msg_send![v,cacheDisplayInRect:bounds,toBitmapImageRep:bitmap];
    let options: Obj = msg_send![class!(NSDictionary), dictionary];
    let data: Obj = msg_send![bitmap,representationUsingType:4usize,properties:options];
    let ok: Bool = msg_send![data,writeToFile:&*ns(path),atomically:Bool::YES];
    assert!(ok.as_bool());
}
impl App {
    pub(super) unsafe fn preview_surfaces(&mut self, dir: &str) {
        self.headless = true;
        self.profile = Profile::preset(3);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/chat.png"));
        self.add("你", "你好");
        self.add(
            "WaLi",
            "你好，我是 WaLi。可以直接让我打开应用、操作窗口，或者提问。",
        );
        let model = self.profile.model.clone();
        self.transcript.borrow_mut().finish_local(&model, 0.02);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/greeting.png"));
        self.handle(9);
        set(self.status, "");
        self.refresh_surface();
        let message = "打开一个新的 Excel，做一个漂亮的图表，比如 smart 电车的内容。";
        self.add("你", message);
        self.begin_job();

        self.refresh_surface();
        set(self.status, "正在打开 Microsoft Excel…");
        self.transcript.borrow().preview_hover(message, true);
        export(self.island.chat, &format!("{dir}/hover.png"));
        self.transcript.borrow().preview_hover(message, false);
        let stop_tag: isize = msg_send![self.island.send, tag];
        assert_eq!(stop_tag, 2);
        self.handle(stop_tag);
        self.refresh_surface();
        assert!(self.job.is_none());
        let send_tag: isize = msg_send![self.island.send, tag];
        assert_eq!(send_tag, 1);
        self.handle(9);
        set(self.status, "");
        self.add("你", "打开浏览器搜索小傅哥");
        self.begin_job();
        for tool in ["browser_search", "web_search"] {
            self.add("智能体 · 调用", &format!("{tool} {{}}"));
            self.add("智能体 · 结果", "搜索完成");
        }
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/running.png"));
        self.job = None;
        self.add("WaLi", "已在默认浏览器打开搜索「小傅哥」的结果页面。");
        self.transcript
            .borrow_mut()
            .finish_answer("deepseek-flash", 5300, 130, 1.4);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/steps.png"));
        self.session.remember("打开浏览器搜索小傅哥", "已完成搜索");
        self.remember_item(Item::Usage("deepseek-flash".into(), 5300, 130, 1.4));
        self.handle(50);
        assert!(self.archive.visible);
        export(self.island.chat, &format!("{dir}/history.png"));
        self.handle(70);
        export(self.island.chat, &format!("{dir}/manage.png"));
        self.handle(56);
        self.handle(60);
        assert!(!self.archive.visible && self.session.recent(1).contains("已完成搜索"));
        self.handle(50);
        self.handle(61);
        assert!(self.session.recent(1).is_empty() && self.job.is_none());
        self.handle(9);
        set(self.status, "");
        self.show_access(None);
        export(self.island.chat, &format!("{dir}/access.png"));
        video::check_encoding(&format!("{dir}/access.png"));
        self.close_access();
        self.switch_surface(Surface::Config);
        self.settings.example(false);
        export(self.settings.view, &format!("{dir}/settings.png"));
        self.settings.example(true);
        export(self.settings.view, &format!("{dir}/models.png"));
        self.settings.show_tab(1);
        self.access.recheck();
        if let Some(s) = self.access.probe() {
            self.settings.apply_access(&s);
        }
        export(self.settings.view, &format!("{dir}/auth.png"));
        self.settings.show_tab(0);
        self.switch_surface(Surface::Mini);
        export(self.island.mini, &format!("{dir}/voice.png"));
        self.switch_surface(Surface::Chat);
        self.toggle_demo(true);
        export(self.island.chat, &format!("{dir}/demo.png"));
        self.toggle_demo(false);
        set(self.status, "");
        self.add(
            "你",
            "打开电脑浏览器，搜索小富哥技术博客，把相关的内容整理放到桌面，用 MD 文档保存",
        );
        self.add(
            "智能体 · 调用",
            r#"browser_search {"query":"小富哥技术博客"}"#,
        );
        self.add(
            "智能体 · 结果",
            "已在默认浏览器打开百度搜索「小富哥技术博客」的页面",
        );
        self.add(
            "智能体 · 调用",
            r#"web_search {"query":"小傅哥 bugstack 博客"}"#,
        );
        self.add(
            "智能体 · 结果",
            "关键词「小傅哥 bugstack」的搜索结果：1. 小傅哥 bugstack 虫洞栈…",
        );
        self.add(
            "智能体 · 调用",
            r#"read_page {"url":"https://bugstack.cn/md/about/me/about-me.html"}"#,
        );
        self.add(
            "智能体 · 结果",
            "工具执行失败：页面不可用（HTTP 404），请换搜索结果中的其他链接或该站首页",
        );
        self.add(
            "智能体 · 调用",
            r##"write_desktop_file {"title":"小傅哥技术博客","content":"# 小傅哥技术博客…","ext":"md"}"##,
        );
        self.add(
            "智能体 · 结果",
            "已保存到桌面：小傅哥技术博客.md，并用文本编辑打开",
        );
        self.add(
            "WaLi",
            "已整理并保存到桌面 **小傅哥技术博客.md**。\n\n## 整理内容\n- 博主：小傅哥（bugstack 虫洞栈）\n- 博客：bugstack.cn，覆盖 Java、面经、源码与编程路书\n- 代表作：手写 Spring、重学 Java 设计模式\n\n> 来源：bugstack.cn",
        );
        self.transcript
            .borrow_mut()
            .finish_answer("deepseek-flash", 1860, 420, 863.0);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/dialogue.png"));
        let scroll = self.transcript.borrow().scroll;
        let clip: Obj = msg_send![scroll, contentView];
        let _: () = msg_send![clip, scrollToPoint: NSPoint::new(0., 0.)];
        let _: () = msg_send![scroll, reflectScrolledClipView: clip];
        export(self.island.chat, &format!("{dir}/dialogue_top.png"));
    }
}
#[test]
fn anchor_preserved() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 900.));
    let from = NSRect::new(NSPoint::new(452., 55.), NSSize::new(WIDTH, CHAT));
    let compact = target(from, screen, Surface::Mini);
    assert_eq!(compact.origin.y, from.origin.y);
    assert_eq!(target(compact, screen, Surface::Chat), from);
    let edge = NSRect::new(NSPoint::new(1008., 795.), NSSize::new(MW, MINI));
    let config = target(edge, screen, Surface::Config);
    assert!(config.origin.y + CONFIG <= 900. && config.origin.x + WIDTH <= 1440.);
}

#[test]
fn docked_bar_opens_downward_and_returns() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 875.));
    let d = dock_point(screen, Surface::Mini.size());
    assert_eq!(d.x, (1440. - MW) / 2.);
    assert_eq!(d.y + MINI, 875. - DOCK_GAP);
    let mini = NSRect::new(d, NSSize::new(MW, MINI));
    let chat = target(mini, screen, Surface::Chat);
    assert_eq!(chat.origin.y + CHAT, 875. - DOCK_GAP);
    assert_eq!(chat.origin.x + WIDTH / 2., 720.);
    assert_eq!(target(chat, screen, Surface::Mini), mini);
}

#[test]
fn drag_stays_on_screen() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 875.));
    let top_left = clamp_origin(NSPoint::new(-200., 5000.), Surface::Mini.size(), screen, 0.);
    assert_eq!(top_left.x, 0.);
    assert_eq!(top_left.y, 875. - MINI);
    let moved = clamp_origin(NSPoint::new(1200., 300.), Surface::Mini.size(), screen, 0.);
    assert_eq!(moved.x, 1440. - MW);
    assert_eq!(moved.y, 300.);
    assert_eq!(
        target(
            NSRect::new(moved, NSSize::new(MW, MINI)),
            screen,
            Surface::Chat
        )
        .origin
        .y,
        300.
    );
}

#[test]
fn transition_stays_centered() {
    let from = NSRect::new(
        NSPoint::new(500. - CONFIG_W / 2., 50.),
        NSSize::new(CONFIG_W, CONFIG),
    );
    let to = NSRect::new(NSPoint::new(500. - MW / 2., 50.), NSSize::new(MW, MINI));
    let m = Transition {
        start: Instant::now(),
        from,
        to,
        old: Surface::Config,
        new: Surface::Mini,
    };
    assert_eq!(m.frame(0.), from);
    assert_eq!(m.frame(1.), to);
    for i in 0..=50 {
        let f = m.frame(i as f64 / 50.);
        assert!((f.origin.x + f.size.width / 2. - 500.).abs() <= 1.);
        assert_eq!(f.origin.y, 50.);
        assert!((MINI..=CONFIG).contains(&f.size.height));
    }
}
