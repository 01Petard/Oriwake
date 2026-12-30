// [INPUT]: Markdown与AppKit字体。
// [OUTPUT]: 绘制富文本、气泡和复制控件。
// [POS]: 由 native/transcript.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

unsafe extern "C-unwind" fn is_flipped(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}

unsafe fn flip_class() -> *const objc2::runtime::AnyClass {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let raw = *CLASS.get_or_init(|| {
        let mut b = ClassBuilder::new(c"WaliFlipView", class!(NSView)).unwrap();
        b.add_method(sel!(isFlipped), is_flipped as unsafe extern "C-unwind" fn(_, _) -> _);
        b.register() as *const objc2::runtime::AnyClass as usize
    });
    raw as *const objc2::runtime::AnyClass
}

pub(super) unsafe fn new_flip(f: NSRect) -> Obj {
    let cls: &'static objc2::runtime::AnyClass = &*flip_class();
    let v: Allocated<AnyObject> = msg_send![cls, alloc];
    let v: Retained<AnyObject> = msg_send![v, initWithFrame: f];
    Retained::into_raw(v)
}

pub(super) unsafe fn flip(parent: Obj, f: NSRect) -> Obj {
    let v = new_flip(f);
    add(parent, v, f)
}

unsafe fn paragraph(gap: f64, before: f64, after: f64, head: f64, first: f64) -> Retained<AnyObject> {
    let style: Retained<AnyObject> = msg_send![class!(NSMutableParagraphStyle), new];
    let _: () = msg_send![&*style, setLineSpacing: gap];
    let _: () = msg_send![&*style, setParagraphSpacingBefore: before];
    let _: () = msg_send![&*style, setParagraphSpacing: after];
    let _: () = msg_send![&*style, setHeadIndent: head];
    let _: () = msg_send![&*style, setFirstLineHeadIndent: first];
    let _: () = msg_send![&*style, setLineBreakMode: 0isize];
    style
}

unsafe fn attrs(font: Obj, color: Obj, style: &AnyObject) -> Obj {
    let dict: Obj = msg_send![class!(NSMutableDictionary), dictionary];
    let _: () = msg_send![dict, setObject: font, forKey: &*ns("NSFont")];
    let _: () = msg_send![dict, setObject: color, forKey: &*ns("NSColor")];
    let _: () = msg_send![dict, setObject: style, forKey: &*ns("NSParagraphStyle")];
    dict
}

pub(super) unsafe fn sys_font(size: f64, weight: f64) -> Obj {
    msg_send![class!(NSFont), systemFontOfSize: size, weight: weight]
}

unsafe fn mono_font(size: f64) -> Obj {
    msg_send![class!(NSFont), monospacedSystemFontOfSize: size, weight: 0.0f64]
}

pub(super) unsafe fn append(out: &AnyObject, text: &str, attrs: Obj) {
    if text.is_empty() {
        return;
    }
    let a: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
    let a: Retained<AnyObject> = msg_send![a, initWithString: &*ns(text), attributes: attrs];
    let _: () = msg_send![out, appendAttributedString: &*a];
}

unsafe fn new_mutable() -> Retained<AnyObject> {
    msg_send![class!(NSMutableAttributedString), new]
}

// Measure an attributed string inside max_w using the same wrapping UIKit/CoreText uses.
pub(super) unsafe fn measure_attr(a: &AnyObject, max_w: f64) -> NSSize {
    let r: NSRect = msg_send![
        a,
        boundingRectWithSize: NSSize::new(max_w.max(8.), 1e7),
        options: 3usize
    ];
    NSSize::new(r.size.width.ceil(), r.size.height.ceil())
}

// Split one markdown line into styled inline runs: plain, bold, code, link.
fn inline_runs(line: &str) -> Vec<(String, u8)> {
    let mut runs = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut code = false;
    let mut chars = line.chars().peekable();
    fn flush(buf: &mut String, runs: &mut Vec<(String, u8)>, bold: bool, code: bool) {
        if !buf.is_empty() {
            let kind = if code {
                2
            } else if bold {
                1
            } else {
                0
            };
            runs.push((std::mem::take(buf), kind));
        }
    }
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') && !code => {
                chars.next();
                flush(&mut buf, &mut runs, bold, code);
                bold = !bold;
            }
            '`' => {
                flush(&mut buf, &mut runs, bold, code);
                code = !code;
            }
            '[' if !code => {
                // [text](url) -> keep the visible text as a link-colored run.
                let mut label = String::new();
                let mut closed = false;
                let mut look = chars.clone();
                while let Some(n) = look.next() {
                    if n == ']' {
                        if look.peek() == Some(&'(') {
                            closed = true;
                        }
                        break;
                    }
                    label.push(n);
                }
                if closed && !label.is_empty() {
                    flush(&mut buf, &mut runs, bold, code);
                    let label_len = label.chars().count();
                    runs.push((label, 3));
                    // Skip the label and the (url) target.
                    let mut skip = 0;
                    while skip < label_len + 1 {
                        chars.next();
                        skip += 1;
                    }
                    if chars.peek() == Some(&'(') {
                        chars.next();
                        for n in chars.by_ref() {
                            if n == ')' {
                                break;
                            }
                        }
                    }
                } else {
                    buf.push('[');
                }
            }
            _ => buf.push(c),
        }
    }
    flush(&mut buf, &mut runs, bold, code);
    runs
}

pub(super) unsafe fn plain_attr(text: &str, size: f64, weight: f64, color: Obj, gap: f64) -> Retained<AnyObject> {
    let out = new_mutable();
    let style = paragraph(gap, 0., 0., 0., 0.);
    append(&out, text, attrs(sys_font(size, weight), color, &style));
    out
}

// Lightweight markdown renderer: headings, lists, code fences, bold, inline
// code and links. Keeps Oriwake answers readable without an embedded web view.
pub(super) unsafe fn markdown_attr(text: &str) -> Retained<AnyObject> {
    let out = new_mutable();
    let mut code_block = false;
    let mut first = true;
    let mut blank = false;
    for raw in text.split('\n') {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") {
            code_block = !code_block;
            continue;
        }
        if !code_block && trimmed.is_empty() {
            blank = true;
            continue;
        }
        let (body, size, weight, color, gap, before, after, head, prefix): (
            String,
            f64,
            f64,
            Obj,
            f64,
            f64,
            f64,
            f64,
            Option<&str>,
        ) = if code_block {
            (raw.to_owned(), 11.5, 0.0, rgb(72, 78, 90), 2., 0., 0., 12., None)
        } else if let Some(stripped) = trimmed.strip_prefix("### ") {
            (stripped.to_owned(), 14., 0.36, ink(), LINE_GAP, 7., 2., 0., None)
        } else if let Some(stripped) = trimmed.strip_prefix("## ") {
            (stripped.to_owned(), 15.5, 0.38, ink(), LINE_GAP, 10., 3., 0., None)
        } else if let Some(stripped) = trimmed.strip_prefix("# ") {
            (stripped.to_owned(), 17., 0.40, ink(), LINE_GAP, 11., 3., 0., None)
        } else if let Some(stripped) = trimmed.strip_prefix("> ") {
            (
                stripped.to_owned(),
                BODY,
                0.0,
                text_muted(),
                LINE_GAP,
                1.,
                1.,
                10.,
                None,
            )
        } else if let Some(stripped) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            (
                stripped.to_owned(),
                BODY,
                0.0,
                ink(),
                LINE_GAP,
                1.,
                1.,
                16.,
                Some("•  "),
            )
        } else if let Some(stripped) = trimmed.strip_prefix("---") {
            if stripped.trim().is_empty() {
                ("────────────────".into(), 11., 0.0, text_faint(), 6., 4., 4., 0., None)
            } else {
                (raw.to_owned(), BODY, 0.0, ink(), LINE_GAP, 0., 0., 0., None)
            }
        } else {
            (raw.to_owned(), BODY, 0.0, ink(), LINE_GAP, 0., 0., 0., None)
        };
        let before = if first {
            0.
        } else if blank {
            before.max(8.)
        } else {
            before
        };
        blank = false;
        let style = paragraph(gap, before, after, head, 0.);
        let bold_font = sys_font(size, weight.max(0.36));
        let normal_font = sys_font(size, weight);
        if let Some(p) = prefix {
            append(&out, p, attrs(normal_font, ink(), &style));
        }
        for (piece, kind) in inline_runs(&body) {
            let (font, col) = match kind {
                1 => (bold_font, color),
                2 => (mono_font((size - 1.).max(11.)), rgb(180, 70, 50)),
                3 => (normal_font, rgb(47, 107, 246)),
                _ => (normal_font, color),
            };
            append(&out, &piece, attrs(font, col, &style));
        }
        // Every line carries its own paragraph style, so terminate it here.
        append(&out, "\n", attrs(normal_font, color, &style));
        first = false;
    }
    out
}

pub(super) unsafe fn style_label(label: Obj, attr: &AnyObject) {
    let _: () = msg_send![label, setAttributedStringValue: attr];
}

pub(super) unsafe fn make_label(parent: Obj, text: &str, size: f64, weight: f64, color: Obj, single: bool) -> Obj {
    let v: Obj = msg_send![class!(NSTextField), labelWithString: &*ns(text)];
    let _: () = msg_send![v, setBordered: Bool::NO];
    let _: () = msg_send![v, setBezeled: Bool::NO];
    let _: () = msg_send![v, setEditable: Bool::NO];
    let _: () = msg_send![v, setDrawsBackground: Bool::NO];
    let _: () = msg_send![v, setFocusRingType: 1usize];
    let _: () = msg_send![v, setSelectable: Bool::NO];
    if single {
        let _: () = msg_send![v, setUsesSingleLineMode: Bool::YES];
        let _: () = msg_send![v, setMaximumNumberOfLines: 1isize];
        let _: () = msg_send![v, setLineBreakMode: 4isize];
        let cell: Obj = msg_send![v, cell];
        let _: () = msg_send![cell, setWraps: Bool::NO];
        let _: () = msg_send![cell, setLineBreakMode: 4isize];
    } else {
        let _: () = msg_send![v, setUsesSingleLineMode: Bool::NO];
        let _: () = msg_send![v, setMaximumNumberOfLines: 0isize];
        let cell: Obj = msg_send![v, cell];
        let _: () = msg_send![cell, setWraps: Bool::YES];
        let _: () = msg_send![cell, setLineBreakMode: 0isize];
    }
    let v = add(parent, v, rect(0., 0., 10., 10.));
    let style = paragraph(if single { 0. } else { LINE_GAP }, 0., 0., 0., 0.);
    let a: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
    let a: Retained<AnyObject> =
        msg_send![a, initWithString: &*ns(text), attributes: attrs(sys_font(size, weight), color, &style)];
    let _: () = msg_send![v, setAttributedStringValue: &*a];
    v
}

pub(super) unsafe fn circle(parent: Obj, size: f64, color: Obj) -> Obj {
    let v = group(parent, rect(0., 0., size, size));
    let _: () = msg_send![v, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let cg: *mut island::CGColor = msg_send![color, CGColor];
    let _: () = msg_send![layer, setBackgroundColor: cg];
    let _: () = msg_send![layer, setCornerRadius: size / 2.];
    v
}

pub(super) unsafe fn set_circle_color(v: Obj, color: Obj) {
    let layer: Obj = msg_send![v, layer];
    let cg: *mut island::CGColor = msg_send![color, CGColor];
    let _: () = msg_send![layer, setBackgroundColor: cg];
}
// User bubble: a soft blue gradient capsule, slightly lighter at the top-left
// so the bubble reads as a lit surface instead of flat paint.
pub(super) unsafe fn bubble(parent: Obj) -> (Obj, Obj) {
    let v = group(parent, rect(0., 0., 40., 20.));
    let _: () = msg_send![v, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let _: () = msg_send![layer, setCornerRadius: 15f64];
    let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
    let g: Retained<AnyObject> = msg_send![class!(CAGradientLayer), new];
    let _: () = msg_send![&*g, setFrame: rect(0., 0., 40., 20.)];
    let a: *mut island::CGColor = msg_send![rgb(64, 132, 252), CGColor];
    let b: *mut island::CGColor = msg_send![rgb(38, 92, 232), CGColor];
    let colors = [a, b];
    let arr: Obj = msg_send![
        class!(NSArray),
        arrayWithObjects: colors.as_ptr() as *const Obj,
        count: 2usize
    ];
    let _: () = msg_send![&*g, setColors: arr];
    let _: () = msg_send![&*g, setStartPoint: NSPoint::new(0., 1.)];
    let _: () = msg_send![&*g, setEndPoint: NSPoint::new(1., 0.)];
    let _: () = msg_send![layer, addSublayer: &*g];
    let g = Retained::into_raw(g);
    (v, g)
}
pub(super) unsafe fn gradient_avatar(parent: Obj, size: f64) -> Obj {
    let v = group(parent, rect(0., 0., size, size));
    let _: () = msg_send![v, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let _: () = msg_send![layer, setCornerRadius: size / 2.];
    let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
    let g: Retained<AnyObject> = msg_send![class!(CAGradientLayer), new];
    let _: () = msg_send![&*g, setFrame: rect(0., 0., size, size)];
    let a: *mut island::CGColor = msg_send![rgb(60, 159, 249), CGColor];
    let b: *mut island::CGColor = msg_send![rgb(202, 86, 249), CGColor];
    let colors = [a, b];
    let arr: Obj = msg_send![
        class!(NSArray),
        arrayWithObjects: colors.as_ptr() as *const Obj,
        count: 2usize
    ];
    let _: () = msg_send![&*g, setColors: arr];
    let _: () = msg_send![&*g, setStartPoint: NSPoint::new(0., 0.5)];
    let _: () = msg_send![&*g, setEndPoint: NSPoint::new(1., 0.5)];
    let _: () = msg_send![layer, addSublayer: &*g];
    let image: Obj = msg_send![
        class!(NSImage),
        imageWithSystemSymbolName: &*ns("waveform"),
        accessibilityDescription: &*ns("")
    ];
    if !image.is_null() {
        let cfg: Obj = msg_send![
            class!(NSImageSymbolConfiguration),
            configurationWithPointSize: size * 0.52,
            weight: 0.36f64
        ];
        let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
        let iv: Retained<AnyObject> = msg_send![class!(NSImageView), new];
        let iv = add(v, Retained::as_ptr(&iv) as Obj, rect(0., 0., size, size));
        let _: () = msg_send![iv, setImage: sym];
        let _: () = msg_send![iv, setContentTintColor: rgb(255, 255, 255)];
        let _: () = msg_send![iv, setImageScaling: 3usize];
    }
    v
}

pub(super) unsafe fn symbol_image(name: &str, point: f64, color: Obj) -> Obj {
    let iv: Retained<AnyObject> = msg_send![class!(NSImageView), new];
    let iv = Retained::into_raw(iv);
    let image: Obj = msg_send![
        class!(NSImage),
        imageWithSystemSymbolName: &*ns(name),
        accessibilityDescription: &*ns("")
    ];
    if !image.is_null() {
        let cfg: Obj = msg_send![
            class!(NSImageSymbolConfiguration),
            configurationWithPointSize: point,
            weight: 0.28f64
        ];
        let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
        let _: () = msg_send![iv, setImage: sym];
    }
    let _: () = msg_send![iv, setContentTintColor: color];
    let _: () = msg_send![iv, setImageScaling: 3usize];
    iv
}
// Swap a borderless NSButton's template icon and tint (used by the copy chip).
pub(super) unsafe fn button_icon(b: Obj, name: &str, point: f64, tint: Obj) {
    let image: Obj = msg_send![
        class!(NSImage),
        imageWithSystemSymbolName: &*ns(name),
        accessibilityDescription: &*ns("")
    ];
    if !image.is_null() {
        let cfg: Obj = msg_send![
            class!(NSImageSymbolConfiguration),
            configurationWithPointSize: point,
            weight: 0.30f64
        ];
        let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
        let _: () = msg_send![b, setImage: sym];
    }
    let _: () = msg_send![b, setContentTintColor: tint];
}
pub(super) unsafe fn chip_style(b: Obj, fill: Obj, edge: Obj) {
    let _: () = msg_send![b, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![b, layer];
    let bg: *mut island::CGColor = msg_send![fill, CGColor];
    let border: *mut island::CGColor = msg_send![edge, CGColor];
    let _: () = msg_send![layer, setBackgroundColor: bg];
    let _: () = msg_send![layer, setBorderColor: border];
    let _: () = msg_send![layer, setBorderWidth: 0.6f64];
    let _: () = msg_send![layer, setCornerRadius: 7f64];
}
pub(super) unsafe fn copy_button(view: Obj, delegate: Obj, index: usize) -> Obj {
    let copy: Obj = msg_send![
        class!(NSButton),
        buttonWithTitle: &*ns("复制"),
        target: delegate,
        action: sel!(copyAnswer:)
    ];
    let _: () = msg_send![copy, setTag: index as isize];
    let _: () = msg_send![copy, setBordered: Bool::NO];
    let _: () = msg_send![copy, setFocusRingType: 1usize];
    let _: () = msg_send![copy, setAlignment: 1isize];
    let _: () = msg_send![copy, setFont: sys_font(META_SIZE, 0.26)];
    let _: () = msg_send![copy, setImagePosition: 2usize];
    let _: () = msg_send![copy, setImageScaling: 0usize];
    button_icon(copy, "doc.on.doc", 9., text_muted());
    let _: () = msg_send![copy, setToolTip: &*ns("复制这条回复的 Markdown 原文")];
    let _: () = msg_send![copy, setAccessibilityLabel: &*ns("复制回复")];
    chip_style(copy, wash_fill(), hairline());
    add(view, copy, rect(0., 0., COPY_W, COPY_H))
}
