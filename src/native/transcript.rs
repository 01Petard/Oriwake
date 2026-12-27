// Conversation surface: clean bubbles for the user, plain markdown answers
// for WaLi, and tool calls folded into one collapsible activity card per run.
use super::*;
use island::{group, ink, rgb};
use std::sync::OnceLock;
use std::time::Instant;

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

const DOC_W: f64 = 500.;
const VIEW_H: f64 = 252.;
const PAD_X: f64 = 8.;
const CONTENT_W: f64 = DOC_W - PAD_X * 2. - 8.;
const BODY: f64 = 13.;
const LINE_GAP: f64 = 4.;
const CARD_PAD_X: f64 = 10.;
const CARD_PAD_Y: f64 = 7.;
const HEADER_H: f64 = 24.;
const STEP_H: f64 = 21.;
const META_SIZE: f64 = 10.5;
const STEP_SIZE: f64 = 11.5;
const COPY_W: f64 = 64.;
const COPY_H: f64 = 21.;
fn blue() -> (u8, u8, u8) {
    (47, 107, 246)
}
unsafe fn text_muted() -> Obj {
    rgb(112, 116, 126)
}
unsafe fn text_faint() -> Obj {
    rgb(146, 150, 160)
}
unsafe fn danger() -> Obj {
    rgb(214, 74, 62)
}
unsafe fn wash_fill() -> Obj {
    rgb(246, 247, 249)
}
unsafe fn hairline() -> Obj {
    rgb(232, 234, 239)
}
unsafe fn success() -> Obj {
    rgb(28, 152, 96)
}
unsafe fn accent() -> Obj {
    rgb(blue().0, blue().1, blue().2)
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Running,
    Done,
    Failed,
}

struct UserBlock {
    view: Obj,
    copy: Obj,
    bubble: Obj,
    gradient: Obj,
    label: Obj,
    text: String,
    y: f64,
    h: f64,
}

struct AssistantBlock {
    view: Obj,
    label: Obj,
    footer: Vec<Obj>,
    copy: Obj,
    text: String,
    meta: bool,
    y: f64,
    h: f64,
    streaming: bool,
}

struct Step {
    icon: Obj,
    action: Obj,
    detail: Obj,
    action_text: String,
    inline: String,
    inline_detail: String,
    state: State,
    symbol: &'static str,
    y: f64,
}

struct ActivityBlock {
    view: Obj,
    header: Obj,
    dot: Obj,
    steps: Vec<Step>,
    started: Option<Instant>,
    running: bool,
    interrupted: bool,
    expanded: bool,
    manual: bool,
    failed: bool,
    y: f64,
    h: f64,
}

enum Block {
    Header {
        view: Obj,
        summary: Obj,
        text: String,
    },
    User(UserBlock),
    Assistant(AssistantBlock),
    Activity(ActivityBlock),
}

pub struct Transcript {
    pub scroll: Obj,
    pub(super) replaying: bool,
    doc: Obj,
    delegate: Obj,
    model: String,
    busy: bool,
    turn_at: Option<Instant>,
    session_prompt: u64,
    session_completion: u64,
    session_secs: f64,
    blocks: Vec<Block>,
    height: f64,
}

unsafe extern "C-unwind" fn is_flipped(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}

unsafe fn flip_class() -> *const objc2::runtime::AnyClass {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let raw = *CLASS.get_or_init(|| {
        let mut b = ClassBuilder::new(c"WaliFlipView", class!(NSView)).unwrap();
        b.add_method(
            sel!(isFlipped),
            is_flipped as unsafe extern "C-unwind" fn(_, _) -> _,
        );
        b.register() as *const objc2::runtime::AnyClass as usize
    });
    raw as *const objc2::runtime::AnyClass
}

unsafe fn new_flip(f: NSRect) -> Obj {
    let cls: &'static objc2::runtime::AnyClass = &*flip_class();
    let v: Allocated<AnyObject> = msg_send![cls, alloc];
    let v: Retained<AnyObject> = msg_send![v, initWithFrame: f];
    Retained::into_raw(v)
}

unsafe fn flip(parent: Obj, f: NSRect) -> Obj {
    let v = new_flip(f);
    add(parent, v, f)
}

unsafe fn paragraph(
    gap: f64,
    before: f64,
    after: f64,
    head: f64,
    first: f64,
) -> Retained<AnyObject> {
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

unsafe fn sys_font(size: f64, weight: f64) -> Obj {
    msg_send![class!(NSFont), systemFontOfSize: size, weight: weight]
}

unsafe fn mono_font(size: f64) -> Obj {
    msg_send![class!(NSFont), monospacedSystemFontOfSize: size, weight: 0.0f64]
}

unsafe fn append(out: &AnyObject, text: &str, attrs: Obj) {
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
unsafe fn measure_attr(a: &AnyObject, max_w: f64) -> NSSize {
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

unsafe fn plain_attr(
    text: &str,
    size: f64,
    weight: f64,
    color: Obj,
    gap: f64,
) -> Retained<AnyObject> {
    let out = new_mutable();
    let style = paragraph(gap, 0., 0., 0., 0.);
    append(&out, text, attrs(sys_font(size, weight), color, &style));
    out
}

// Lightweight markdown renderer: headings, lists, code fences, bold, inline
// code and links. Keeps WaLi answers readable without an embedded web view.
unsafe fn markdown_attr(text: &str) -> Retained<AnyObject> {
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
            (
                raw.to_owned(),
                11.5,
                0.0,
                rgb(72, 78, 90),
                2.,
                0.,
                0.,
                12.,
                None,
            )
        } else if let Some(stripped) = trimmed.strip_prefix("### ") {
            (
                stripped.to_owned(),
                14.,
                0.36,
                ink(),
                LINE_GAP,
                7.,
                2.,
                0.,
                None,
            )
        } else if let Some(stripped) = trimmed.strip_prefix("## ") {
            (
                stripped.to_owned(),
                15.5,
                0.38,
                ink(),
                LINE_GAP,
                10.,
                3.,
                0.,
                None,
            )
        } else if let Some(stripped) = trimmed.strip_prefix("# ") {
            (
                stripped.to_owned(),
                17.,
                0.40,
                ink(),
                LINE_GAP,
                11.,
                3.,
                0.,
                None,
            )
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
                (
                    "────────────────".into(),
                    11.,
                    0.0,
                    text_faint(),
                    6.,
                    4.,
                    4.,
                    0.,
                    None,
                )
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

unsafe fn style_label(label: Obj, attr: &AnyObject) {
    let _: () = msg_send![label, setAttributedStringValue: attr];
}

unsafe fn make_label(
    parent: Obj,
    text: &str,
    size: f64,
    weight: f64,
    color: Obj,
    single: bool,
) -> Obj {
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
    let a: Retained<AnyObject> = msg_send![a, initWithString: &*ns(text), attributes: attrs(sys_font(size, weight), color, &style)];
    let _: () = msg_send![v, setAttributedStringValue: &*a];
    v
}

unsafe fn circle(parent: Obj, size: f64, color: Obj) -> Obj {
    let v = group(parent, rect(0., 0., size, size));
    let _: () = msg_send![v, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let cg: *mut island::CGColor = msg_send![color, CGColor];
    let _: () = msg_send![layer, setBackgroundColor: cg];
    let _: () = msg_send![layer, setCornerRadius: size / 2.];
    v
}

unsafe fn set_circle_color(v: Obj, color: Obj) {
    let layer: Obj = msg_send![v, layer];
    let cg: *mut island::CGColor = msg_send![color, CGColor];
    let _: () = msg_send![layer, setBackgroundColor: cg];
}
// User bubble: a soft blue gradient capsule, slightly lighter at the top-left
// so the bubble reads as a lit surface instead of flat paint.
unsafe fn bubble(parent: Obj) -> (Obj, Obj) {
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
unsafe fn gradient_avatar(parent: Obj, size: f64) -> Obj {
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

unsafe fn symbol_image(name: &str, point: f64, color: Obj) -> Obj {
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
unsafe fn button_icon(b: Obj, name: &str, point: f64, tint: Obj) {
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
unsafe fn chip_style(b: Obj, fill: Obj, edge: Obj) {
    let _: () = msg_send![b, setWantsLayer: Bool::YES];
    let layer: Obj = msg_send![b, layer];
    let bg: *mut island::CGColor = msg_send![fill, CGColor];
    let border: *mut island::CGColor = msg_send![edge, CGColor];
    let _: () = msg_send![layer, setBackgroundColor: bg];
    let _: () = msg_send![layer, setBorderColor: border];
    let _: () = msg_send![layer, setBorderWidth: 0.6f64];
    let _: () = msg_send![layer, setCornerRadius: 7f64];
}
unsafe fn copy_button(view: Obj, delegate: Obj, index: usize) -> Obj {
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
// Tolerant JSON value reader: agent log details are shortened before logging.
fn arg(args: &str, key: &str) -> String {
    let needle = format!("\"{key}\":\"");
    let Some(start) = args.find(&needle) else {
        return String::new();
    };
    let rest = &args[start + needle.len()..];
    let mut out = String::new();
    let mut escaped = false;
    for c in rest.chars() {
        if escaped {
            if c != '"' && c != '\\' {
                out.push('\\');
            }
            out.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            break;
        } else {
            out.push(c);
        }
    }
    out
}

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

fn short_url(raw: &str) -> String {
    let rest = raw.split("://").nth(1).unwrap_or(raw);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    clip(rest.trim_end_matches('/'), 30)
}

fn trimmed_num(v: f64, decimals: usize) -> String {
    let text = format!("{v:.decimals$}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{}K", trimmed_num(n as f64 / 1_000., 1))
    } else {
        format!("{}M", trimmed_num(n as f64 / 1_000_000., 2))
    }
}

fn format_elapsed(secs: f64) -> String {
    let secs = secs.max(0.);
    if secs < 60. {
        return format!("{:.1}s", secs);
    }
    let total = secs.round() as u64;
    if total < 3_600 {
        format!("{}m{:02}s", total / 60, total % 60)
    } else {
        format!("{}h{:02}m", total / 3_600, (total % 3_600) / 60)
    }
}

struct ToolView {
    symbol: &'static str,
    action: String,
    detail: String,
}

fn tool_view(name: &str, args: &str) -> ToolView {
    let (symbol, action, detail): (&'static str, String, String) = match name {
        "web_search" => (
            "magnifyingglass",
            "搜索".into(),
            clip(&arg(args, "query"), 26),
        ),
        "browser_search" => (
            "globe",
            "在浏览器搜索".into(),
            clip(&arg(args, "query"), 24),
        ),
        "list_running_apps" => ("rectangle.stack", "查看运行中的应用".into(), String::new()),
        "open_app" if args.contains("\"running_only\":true") => (
            "arrow.left.arrow.right", "切换应用".into(), clip(&arg(args, "name"), 20),
        ),
        "open_app" => (
            "arrow.up.forward.app",
            "打开应用".into(),
            clip(&arg(args, "name"), 20),
        ),
        "open_url" => ("link", "打开网页".into(), short_url(&arg(args, "url"))),
        "read_page" => ("doc.text", "读取网页".into(), short_url(&arg(args, "url"))),
        crate::workbook::TOOL => (
            "chart.bar",
            "生成 Excel 图表".into(),
            clip(&arg(args, "title"), 20),
        ),
        crate::presentation::TOOL => (
            "rectangle.on.rectangle",
            "生成 PowerPoint".into(),
            clip(&arg(args, "title"), 20),
        ),
        crate::workbook::TABLE_TOOL => (
            "tablecells",
            "生成 Excel 表格".into(),
            clip(&arg(args, "title"), 20),
        ),
        crate::workbook_edit::TOOL => (
            "paintbrush",
            "美化工作表".into(),
            clip(&arg(args, "sheet"), 20),
        ),
        crate::workbook_edit::EDIT_TOOL => (
            "tablecells.badge.ellipsis",
            "编辑工作表".into(),
            clip(&arg(args, "sheet"), 20),
        ),
        crate::word::TOOL => (
            "doc.richtext",
            "生成 Word 文档".into(),
            clip(&arg(args, "title"), 20),
        ),
        "screen_read" => ("eye", "读取当前画面".into(), "直接识别文字".into()),
        "screen_task" => ("display", "看屏操作".into(), clip(&arg(args, "goal"), 24)),
        "ui_sequence" => (
            "list.bullet",
            "执行短流程".into(),
            "逐步核验，条件不符即停止".into(),
        ),
        "write_desktop_file" => {
            let ext = if arg(args, "ext") == "md" { ".md" } else { "" };
            (
                "square.and.pencil",
                "保存到桌面".into(),
                format!("{}{ext}", clip(&arg(args, "title"), 20)),
            )
        }
        "find_apps" => (
            "magnifyingglass.circle",
            "查找应用".into(),
            clip(&arg(args, "keyword"), 20),
        ),
        "ui_inspect" => ("eye", "观察窗口".into(), String::new()),
        "ui_find" => ("scope", "定位".into(), clip(&arg(args, "label"), 20)),
        "ui_click" => (
            "cursorarrow.click",
            "点击".into(),
            clip(&arg(args, "label"), 20),
        ),
        "ui_wait" => ("hourglass", "等待".into(), clip(&arg(args, "label"), 20)),
        "ui_type" => ("pencil", "填写".into(), clip(&arg(args, "label"), 20)),
        "ui_check" => (
            "checkmark.square",
            if arg(args, "checked") == "true" {
                "勾选".into()
            } else {
                "取消勾选".into()
            },
            clip(&arg(args, "label"), 20),
        ),
        "type_text" => ("keyboard", "输入文字".into(), clip(&arg(args, "text"), 22)),
        "key_press" => ("keyboard", "按键".into(), clip(&arg(args, "key"), 14)),
        other => ("wrench.and.screwdriver", clip(other, 16), String::new()),
    };
    ToolView {
        symbol,
        action,
        detail,
    }
}

fn failed_note(detail: &str) -> bool {
    detail.starts_with("工具执行失败")
        || detail.starts_with("已取消")
        || detail.starts_with("未找到")
        || detail.starts_with("错误")
        || detail.starts_with("缺少")
}

unsafe fn make_step(parent: Obj, tv: ToolView, state: State) -> Step {
    let tint = match state {
        State::Running => rgb(blue().0, blue().1, blue().2),
        State::Done => text_faint(),
        State::Failed => danger(),
    };
    let icon = symbol_image(tv.symbol, 10.5, tint);
    let icon = add(parent, icon, rect(0., 0., 15., 15.));
    let action = make_label(parent, &tv.action, STEP_SIZE, 0.30, text_muted(), true);
    let detail = make_label(parent, &tv.detail, STEP_SIZE, 0.0, text_faint(), true);
    let inline = if tv.detail.is_empty() {
        tv.action.clone()
    } else {
        format!("{} {}", tv.action, tv.detail)
    };
    Step {
        icon,
        action,
        detail,
        action_text: tv.action,
        inline,
        inline_detail: tv.detail,
        state,
        symbol: tv.symbol,
        y: 0.,
    }
}

unsafe fn restyle_step(step: &Step) {
    let (color, symbol) = match step.state {
        State::Running => (rgb(blue().0, blue().1, blue().2), step.symbol),
        State::Done => (text_faint(), step.symbol),
        State::Failed => (danger(), "exclamationmark.triangle"),
    };
    let image: Obj = msg_send![
        class!(NSImage),
        imageWithSystemSymbolName: &*ns(symbol),
        accessibilityDescription: &*ns("")
    ];
    if !image.is_null() {
        let cfg: Obj = msg_send![
            class!(NSImageSymbolConfiguration),
            configurationWithPointSize: 10.5f64,
            weight: 0.28f64
        ];
        let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
        let _: () = msg_send![step.icon, setImage: sym];
    }
    let _: () = msg_send![step.icon, setContentTintColor: color];
}

impl AssistantBlock {
    unsafe fn set_tags(&mut self, tags: &[String]) {
        for tag in self.footer.drain(..) {
            let _: () = msg_send![tag, removeFromSuperview];
        }
        let mut x = 0.;
        let mut widths: Vec<_> = tags
            .iter()
            .map(|s| {
                measure_attr(&plain_attr(s, META_SIZE, 0.18, text_muted(), 0.), 9999.).width + 18.
            })
            .collect();
        let gap = 5.;
        let available = CONTENT_W - COPY_W - 10. - gap * (tags.len() - 1) as f64;
        if widths.len() == 3 {
            widths[1] = widths[1].min((available - widths[0] - widths[2]).max(42.));
        }
        for (i, (title, w)) in tags.iter().zip(widths).enumerate() {
            let tag = flip(self.view, rect(x, 0., w, COPY_H));
            let (bg, fg) = if i == 0 {
                (rgb(232, 243, 255), rgb(43, 96, 174))
            } else if i == 1 && tags.len() == 3 {
                (rgb(241, 238, 255), rgb(100, 78, 165))
            } else {
                (rgb(241, 244, 248), rgb(81, 98, 122))
            };
            chip_style(tag, bg, bg);
            let label = make_label(tag, title, META_SIZE, 0.18, fg, true);
            let _: () = msg_send![label,setFrame:rect(7.,3.5,w-14.,15.)];
            let _: () = msg_send![label,setToolTip:&*ns(title)];
            self.footer.push(tag);
            x += w + gap;
        }
        let _: () = msg_send![self.copy,setHidden:Bool::NO];
        self.meta = true;
    }
}

impl Transcript {
    pub unsafe fn build(chat: Obj, delegate: Obj) -> Self {
        let scroll: Retained<AnyObject> = msg_send![class!(NSScrollView), new];
        let scroll = add(
            chat,
            Retained::as_ptr(&scroll) as Obj,
            rect(18., 150., DOC_W, VIEW_H),
        );
        let _: () = msg_send![scroll, setHasVerticalScroller: Bool::YES];
        let _: () = msg_send![scroll, setHasHorizontalScroller: Bool::NO];
        let _: () = msg_send![scroll, setAutohidesScrollers: Bool::YES];
        let _: () = msg_send![scroll, setDrawsBackground: Bool::NO];
        let _: () = msg_send![scroll, setBorderType: 0usize];
        let doc = new_flip(rect(0., 0., DOC_W, VIEW_H));
        let _: () = msg_send![scroll, setDocumentView: doc];
        Self {
            scroll,
            replaying: false,
            doc,
            delegate,
            model: String::new(),
            busy: false,
            turn_at: None,
            session_prompt: 0,
            session_completion: 0,
            session_secs: 0.,
            blocks: Vec::new(),
            height: 0.,
        }
    }
    fn elapsed(&self) -> f64 {
        self.turn_at
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.)
    }
    // Steps and the final reply share one header in the scrolling document.
    unsafe fn ensure_header(&mut self) {
        if matches!(
            self.blocks.last(),
            Some(Block::Header { .. } | Block::Activity(_))
        ) {
            return;
        }
        let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 20.));
        let avatar = gradient_avatar(view, 16.);
        let name = make_label(view, "WaLi", 11., 0.38, text_muted(), true);
        let summary = make_label(view, "", 11., 0., text_muted(), true);
        let _: () = msg_send![avatar,setFrame:rect(0.,2.,16.,16.)];
        let _: () = msg_send![name,setFrame:rect(22.,1.5,60.,16.)];
        let _: () = msg_send![summary,setFrame:rect(0.,22.,CONTENT_W,16.)];
        let _: () = msg_send![summary,setHidden:Bool::YES];
        self.blocks.push(Block::Header {
            view,
            summary,
            text: String::new(),
        });
    }
    unsafe fn update_summary(&mut self) {
        let mut value = if self.busy {
            format!("正在处理 {}", format_elapsed(self.elapsed()))
        } else {
            format!("累计处理 {}", format_elapsed(self.session_secs))
        };
        let total = self.session_prompt + self.session_completion;
        if total > 0 {
            value.push_str(&format!("  ·  会话累计 {} tokens", format_tokens(total)));
        }
        for block in self.blocks.iter_mut().rev() {
            match block {
                Block::User(_) => break,
                Block::Header { summary, text, .. } => {
                    if value != *text {
                        let _: () = msg_send![*summary,setStringValue:&*ns(&value)];
                        let _: () = msg_send![*summary,setTextColor:if self.busy {accent()} else {text_muted()}];
                        let _: () = msg_send![*summary,setHidden:Bool::NO];
                        *text = value;
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    pub unsafe fn start_busy(&mut self, model: &str) {
        if !model.trim().is_empty() {
            self.model = model.trim().to_owned();
        }
        self.busy = true;
        self.turn_at = Some(Instant::now());
        self.ensure_header();
        self.update_summary();
        self.relayout(true);
    }
    pub unsafe fn tick_busy(&mut self, _secs: f64) {
        if self.busy {
            self.update_summary();
        }
    }
    pub unsafe fn stop_busy(&mut self) {
        if !self.busy {
            return;
        }
        self.busy = false;
        if let Some(t) = self.turn_at.take() {
            self.session_secs += t.elapsed().as_secs_f64();
        }
        self.update_summary();
    }
    // Record usage for the answer that just finished: per-answer footer with
    // elapsed time, model, token split and a copy button.
    pub unsafe fn finish_answer(&mut self, model: &str, prompt: u64, completion: u64, secs: f64) {
        if !model.trim().is_empty() {
            self.model = model.trim().to_owned();
        }
        self.busy = false;
        self.turn_at = None;
        self.session_prompt += prompt;
        self.session_completion += completion;
        self.session_secs += secs;
        let follow = self.at_bottom();
        if let Some(Block::Assistant(a)) = self.blocks.last_mut()
            && !a.text.trim().is_empty()
        {
            let mut tags = vec![format!("耗时 {}", format_elapsed(secs))];
            if prompt + completion > 0 {
                if !self.model.is_empty() {
                    tags.push(self.model.clone());
                }
                tags.push(format!(
                    "输入 {}  ·  输出 {} tokens",
                    format_tokens(prompt),
                    format_tokens(completion)
                ));
            }
            a.set_tags(&tags);
        }
        self.update_summary();
        self.relayout(follow);
    }
    pub unsafe fn finish_local(&mut self, model: &str, secs: f64) {
        self.finish_answer(model, 0, 0, secs);
    }
    pub(super) unsafe fn check_answer_visible(&self, expected: &str) {
        let Some(Block::Assistant(answer)) = self.blocks.last() else {
            panic!("missing persistent task answer");
        };
        assert_eq!(answer.text, expected);
        assert_eq!(text(answer.label).trim_end(), expected);
        assert!(answer.h > 20.);
    }
    fn copy_target(&self, index: usize) -> Option<(Obj, &str)> {
        match self.blocks.get(index)? {
            Block::User(u) => Some((u.copy, &u.text)),
            Block::Assistant(a) => Some((a.copy, &a.text)),
            _ => None,
        }
    }
    // Exercise the same tracking data and copy payload without touching the system clipboard.
    pub(super) unsafe fn preview_hover(&self, expected: &str, entered: bool) {
        let Some(Block::User(u)) = self.blocks.first() else {
            panic!("missing preview message")
        };
        let areas: Obj = msg_send![u.view, trackingAreas];
        let area: Obj = msg_send![areas, firstObject];
        let info: Obj = msg_send![area, userInfo];
        assert!(island::copy_hover(info, entered));
        let hidden: Bool = msg_send![u.copy, isHidden];
        assert_ne!(hidden.as_bool(), entered);
        let index: isize = msg_send![u.copy, tag];
        assert_eq!(self.copy_target(index as usize), Some((u.copy, expected)));
        let button: NSRect = msg_send![u.copy, frame];
        let bubble: NSRect = msg_send![u.bubble, frame];
        assert!(button.origin.x + button.size.width < bubble.origin.x);
    }
    pub unsafe fn copy_answer(&mut self, index: usize) {
        let Some((button, text)) = self.copy_target(index) else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        let pb: Obj = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: () = msg_send![pb, clearContents];
        let ok: Bool = msg_send![
            pb,
            setString: &*ns(text),
            forType: &*ns("public.utf8-plain-text")
        ];
        if !ok.as_bool() {
            return;
        }
        let _: () = msg_send![button, setTitle: &*ns("已复制")];
        button_icon(button, "checkmark", 9., success());
        chip_style(button, rgb(235, 248, 241), rgb(198, 232, 214));
        let block = block2::RcBlock::new(move |timer: Obj| {
            let _: () = msg_send![timer, invalidate];
            super::dispatch(|app| app.reset_copy(index as isize));
        });
        let _: Obj = msg_send![
            class!(NSTimer),
            scheduledTimerWithTimeInterval: 1.6f64,
            repeats: Bool::NO,
            block: &*block
        ];
    }
    pub unsafe fn reset_copy(&mut self, index: usize) {
        if let Some((button, _)) = self.copy_target(index) {
            let _: () = msg_send![button, setTitle: &*ns("复制")];
            button_icon(button, "doc.on.doc", 9., text_muted());
            chip_style(button, wash_fill(), hairline());
        }
    }
    unsafe fn at_bottom(&self) -> bool {
        let vis: NSRect = msg_send![self.scroll, documentVisibleRect];
        vis.origin.y + vis.size.height >= self.height - 24.
    }
    unsafe fn scroll_to_end(&self) {
        let y = (self.height - 6.).max(0.);
        let _: Bool = msg_send![self.doc, scrollRectToVisible: rect(0., y, 1., 6.)];
    }
    pub unsafe fn clear(&mut self) {
        for block in self.blocks.drain(..) {
            let v = match block {
                Block::Header { view, .. } => view,
                Block::User(u) => u.view,
                Block::Assistant(a) => a.view,
                Block::Activity(a) => a.view,
            };
            let _: () = msg_send![v, removeFromSuperview];
        }
        self.height = 0.;
        self.busy = false;
        self.turn_at = None;
        self.session_prompt = 0;
        self.session_completion = 0;
        self.session_secs = 0.;
        let _: () = msg_send![self.doc, setFrame: rect(0., 0., DOC_W, VIEW_H)];
        let clip: Obj = msg_send![self.scroll, contentView];
        let _: () = msg_send![self.scroll, reflectScrolledClipView: clip];
    }
    unsafe fn apply_height(&self) {
        let _: () = msg_send![self.doc, setFrame: rect(0., 0., DOC_W, self.height.max(VIEW_H))];
    }
    // Toggle an activity card by its block index (header click).
    pub unsafe fn toggle(&mut self, index: usize) {
        let follow = self.at_bottom();
        let Some(Block::Activity(act)) = self.blocks.get_mut(index) else {
            return;
        };
        act.expanded = !act.expanded;
        act.manual = true;
        self.relayout(follow);
    }
    unsafe fn make_activity(&self, index: usize) -> ActivityBlock {
        let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 30.));
        let _: () = msg_send![view, setWantsLayer: Bool::YES];
        let layer: Obj = msg_send![view, layer];
        let bg: *mut island::CGColor = msg_send![wash_fill(), CGColor];
        let edge: *mut island::CGColor = msg_send![rgb(234, 236, 240), CGColor];
        let _: () = msg_send![layer, setBackgroundColor: bg];
        let _: () = msg_send![layer, setBorderColor: edge];
        let _: () = msg_send![layer, setBorderWidth: 0.6f64];
        let _: () = msg_send![layer, setCornerRadius: 11f64];
        let dot = circle(view, 7., rgb(169, 172, 180));
        let header: Obj = msg_send![
            class!(NSButton),
            buttonWithTitle: &*ns("执行过程"),
            target: self.delegate,
            action: sel!(toggleActivity:)
        ];
        let _: () = msg_send![header, setTag: index as isize];
        let _: () = msg_send![header, setBordered: Bool::NO];
        let _: () = msg_send![header, setFocusRingType: 1usize];
        let _: () = msg_send![header, setAlignment: 0isize];
        let _: () = msg_send![header, setFont: sys_font(12., 0.30)];
        let _: () = msg_send![header, setContentTintColor: text_muted()];
        let _: () = msg_send![header, setImagePosition: 2usize];
        let _: () = msg_send![header, setImageScaling: 0usize];
        let header = add(view, header, rect(0., 0., 100., HEADER_H));
        ActivityBlock {
            view,
            header,
            dot,
            steps: Vec::new(),
            started: (!self.replaying).then(Instant::now),
            running: true,
            interrupted: false,
            expanded: true,
            manual: false,
            failed: false,
            y: 0.,
            h: 30.,
        }
    }
    unsafe fn push_step(&mut self, tv: ToolView, state: State) -> usize {
        let follow = self.at_bottom();
        let index = match self.running_activity() {
            Some(index) => index,
            _ => {
                self.ensure_header();
                let act = self.make_activity(self.blocks.len());
                self.blocks.push(Block::Activity(act));
                self.blocks.len() - 1
            }
        };
        if let Some(Block::Activity(act)) = self.blocks.get_mut(index) {
            act.running = true;
            if state == State::Failed {
                act.failed = true;
            }
            if !act.manual {
                act.expanded = true;
            }
            let step = make_step(act.view, tv, state);
            act.steps.push(step);
            self.refresh_activity(index);
        }
        self.relayout(follow);
        index
    }
    unsafe fn refresh_activity(&mut self, index: usize) {
        let Some(Block::Activity(act)) = self.blocks.get_mut(index) else {
            return;
        };
        let title = if act.interrupted {
            let done = act.steps.iter().filter(|s| s.state == State::Done).count();
            format!("任务已中断 · 已完成 {done} 步")
        } else if act.running {
            match act.steps.last() {
                Some(step) => format!("正在执行 · {}", clip(&step.inline, 34)),
                None => "正在执行…".into(),
            }
        } else {
            let failed = act
                .steps
                .iter()
                .filter(|s| s.state == State::Failed)
                .count();

            if failed > 0 {
                format!("已执行 {} 步 · {} 项失败", act.steps.len(), failed)
            } else {
                if let Some(started) = act.started {
                    format!(
                        "已完成 {} 步 · {:.1} 秒",
                        act.steps.len(),
                        started.elapsed().as_secs_f64()
                    )
                } else {
                    format!("已完成 {} 步", act.steps.len())
                }
            }
        };
        let _: () = msg_send![act.header, setTitle: &*ns(&format!("  {title}"))];
        let _: () = msg_send![act.header, setTag: index as isize];
        let chevron = if act.expanded {
            "chevron.down"
        } else {
            "chevron.right"
        };
        let image: Obj = msg_send![
            class!(NSImage),
            imageWithSystemSymbolName: &*ns(chevron),
            accessibilityDescription: &*ns("")
        ];
        if !image.is_null() {
            let cfg: Obj = msg_send![
                class!(NSImageSymbolConfiguration),
                configurationWithPointSize: 11f64,
                weight: 0.25f64
            ];
            let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
            let _: () = msg_send![act.header, setImage: sym];
        }
        let any_failed = act.steps.iter().any(|s| s.state == State::Failed);
        let dot_color = if act.running {
            rgb(blue().0, blue().1, blue().2)
        } else if any_failed || act.failed || act.interrupted {
            danger()
        } else {
            rgb(169, 172, 180)
        };
        set_circle_color(act.dot, dot_color);
        // Single finished step is shown flat: no card chrome, no header.
        let flat = !act.running && !act.interrupted && act.steps.len() == 1;
        let layer: Obj = msg_send![act.view, layer];
        let (bg, border) = if flat {
            (
                msg_send![class!(NSColor), clearColor],
                msg_send![class!(NSColor), clearColor],
            )
        } else {
            (wash_fill(), rgb(234, 236, 240))
        };
        let bgc: *mut island::CGColor = msg_send![bg, CGColor];
        let brc: *mut island::CGColor = msg_send![border, CGColor];
        let _: () = msg_send![layer, setBackgroundColor: bgc];
        let _: () = msg_send![layer, setBorderColor: brc];
        let _: () = msg_send![act.header, setHidden: Bool::new(flat)];
        let _: () = msg_send![act.dot, setHidden: Bool::new(flat)];
        let _ = index;
    }
    // Live process line: while a tool step is running, the executor's progress
    // captions (观察/定位/提交/写入) overwrite the running step's result label
    // in place. Transient on purpose — completion restores the step's own
    // inline_detail, so the final result still wins.
    pub unsafe fn progress(&mut self, caption: &str) {
        let Some(idx) = self.running_activity() else {
            return;
        };
        if let Some(Block::Activity(act)) = self.blocks.get_mut(idx)
            && let Some(step) = act
                .steps
                .iter_mut()
                .rev()
                .find(|s| s.state == State::Running)
        {
            let text = clip(caption, 30);
            let _: () = msg_send![step.detail, setStringValue: &*ns(&text)];
        }
    }
    unsafe fn finish_activity(&mut self) {
        let Some(idx) = self.running_activity() else {
            return;
        };
        if let Some(Block::Activity(act)) = self.blocks.get_mut(idx) {
            act.running = false;
            for step in act.steps.iter_mut().filter(|s| s.state == State::Running) {
                act.interrupted = true;
                step.state = State::Failed;
                let _: () = msg_send![step.detail,setStringValue:&*ns("已中断，未收到执行结果")];
                restyle_step(step);
            }
            if !act.manual {
                act.expanded = false;
            }
        }
        self.refresh_activity(idx);
    }
    pub(super) unsafe fn check_interrupted(&self) {
        let Some(Block::Activity(act)) = self.blocks.last() else {
            panic!("missing activity")
        };
        assert!(act.interrupted && !act.running);
        assert_eq!(act.steps.last().unwrap().state, State::Failed);
        let title: *const NSString = msg_send![act.header, title];
        assert!((*title).to_string().contains("任务已中断 · 已完成 0 步"));
    }
    pub unsafe fn end_activity(&mut self) {
        let follow = self.at_bottom();
        if let Some(index) = self.running_activity()
            && let Some(Block::Activity(act)) = self.blocks.get_mut(index)
        {
            act.interrupted = true;
        }
        self.finish_activity();
        self.stop_busy();
        self.relayout(follow);
    }
    pub(super) unsafe fn finish_replayed_activity(&mut self) {
        self.finish_activity();
    }
    pub(super) unsafe fn finish_replay(&mut self) {
        self.replaying = false;
        self.relayout(true);
    }
    unsafe fn relayout(&mut self, follow: bool) {
        if self.replaying {
            return;
        }
        let mut y = 2.;
        let mut prev: Option<u8> = None; // 0 user, 1 assistant, 2 activity
        for i in 0..self.blocks.len() {
            let kind = match &self.blocks[i] {
                Block::Header { .. } => 3,
                Block::User(_) => 0,
                Block::Assistant(_) => 1,
                Block::Activity(_) => 2,
            };
            if let Some(prev_kind) = prev {
                y += match (prev_kind, kind) {
                    (3, _) => 5.,
                    (0, 0) => 12.,
                    (0, 1) => 11.,
                    (0, 2) => 10.,
                    (1, 0) => 16.,
                    (1, 1) => 12.,
                    (1, 2) => 11.,
                    (2, 0) => 13.,
                    (2, 1) => 11.,
                    _ => 9.,
                };
            }
            match &mut self.blocks[i] {
                Block::Header { view, text, .. } => {
                    let h = if text.is_empty() { 20. } else { 40. };
                    let _: () = msg_send![*view,setFrame:rect(PAD_X,y,CONTENT_W,h)];
                    y += h;
                }
                Block::User(u) => {
                    let max_bubble = CONTENT_W * 0.82;
                    let max_text = max_bubble - 28.;
                    let attr = plain_attr(&u.text, BODY, 0., rgb(255, 255, 255), 3.);
                    let ts = measure_attr(&attr, max_text);
                    let bw = (ts.width + 28. + 2.).min(max_bubble).max(40.);
                    let bh = (ts.height + 17.).max(32.);
                    // Keep the bubble, gap and copy button in one tracking area.
                    let bx = COPY_W + 8.;
                    let _: () = msg_send![u.view,setFrame:rect(PAD_X+CONTENT_W-bw-bx,y,bw+bx,bh)];
                    let _: () = msg_send![u.copy,setFrame:rect(0.,(bh-COPY_H)/2.,COPY_W,COPY_H)];
                    let _: () = msg_send![u.bubble, setFrame: rect(bx, 0., bw, bh)];
                    let _: () = msg_send![u.gradient, setFrame: rect(0., 0., bw, bh)];
                    let _: () = msg_send![u.label, setFrame: rect(bx + 14., 8.5, bw - 28. + 2., ts.height + 2.)];
                    u.y = y;
                    u.h = bh;
                    y += bh;
                }
                Block::Assistant(a) => {
                    let attr = markdown_attr(&a.text);
                    let ts = if a.text.trim().is_empty() {
                        NSSize::new(0., 17.)
                    } else {
                        measure_attr(&attr, CONTENT_W)
                    };
                    let top = 0.;
                    // Markdown already includes a trailing line. Leave space above the tags.
                    let meta_y = top + ts.height - 5.;
                    let h = if a.meta {
                        meta_y + 24.
                    } else {
                        top + ts.height + 2.
                    };
                    let _: () = msg_send![a.view, setFrame: rect(PAD_X, y, CONTENT_W, h)];
                    let _: () =
                        msg_send![a.label, setFrame: rect(0., top, CONTENT_W, ts.height + 4.)];
                    if a.meta {
                        for tag in &a.footer {
                            let frame: NSRect = msg_send![*tag, frame];
                            let _: () =
                                msg_send![*tag,setFrameOrigin:NSPoint::new(frame.origin.x,meta_y)];
                        }
                        let _: () = msg_send![
                            a.copy,
                            setFrame: rect(CONTENT_W - COPY_W, meta_y, COPY_W, COPY_H)
                        ];
                    }
                    if !a.text.trim().is_empty() {
                        style_label(a.label, &attr);
                    }
                    a.y = y;
                    a.h = h;
                    y += h;
                }
                Block::Activity(act) => {
                    let flat = !act.running && !act.interrupted && act.steps.len() == 1;
                    let show_steps = flat || act.expanded || act.running;
                    let inner_w = CONTENT_W - CARD_PAD_X * 2.;
                    let card_h = if flat {
                        22.
                    } else {
                        let rows = if show_steps {
                            act.steps.len() as f64 * STEP_H + 2.
                        } else {
                            0.
                        };
                        CARD_PAD_Y * 2. + HEADER_H + rows
                    };
                    let _: () = msg_send![act.view, setFrame: rect(PAD_X, y, CONTENT_W, card_h)];
                    if flat {
                        let _: () = msg_send![act.header, setHidden: Bool::new(true)];
                        let _: () = msg_send![act.dot, setHidden: Bool::new(true)];
                    } else {
                        let _: () = msg_send![act.header, setHidden: Bool::new(false)];
                        let _: () = msg_send![act.dot, setHidden: Bool::new(false)];
                        let _: () = msg_send![act.dot, setFrame: rect(CARD_PAD_X, CARD_PAD_Y + (HEADER_H - 7.) / 2., 7., 7.)];
                        let _: () = msg_send![act.header, setFrame: rect(CARD_PAD_X + 14., CARD_PAD_Y, inner_w - 14., HEADER_H)];
                    }
                    let step_x = if flat { 2. } else { CARD_PAD_X + 3. };
                    let mut sy = if flat { 3. } else { CARD_PAD_Y + HEADER_H + 2. };
                    for step in &mut act.steps {
                        let visible = show_steps;
                        let _: () = msg_send![step.icon, setHidden: Bool::new(!visible)];
                        let _: () = msg_send![step.action, setHidden: Bool::new(!visible)];
                        let _: () = msg_send![step.detail, setHidden: Bool::new(!visible)];
                        if !visible {
                            continue;
                        }
                        let aw = measure_attr(
                            &plain_attr(&step.action_text, STEP_SIZE, 0.30, text_muted(), 0.),
                            9999.,
                        )
                        .width;
                        let action_w = aw.min(inner_w - 60.);
                        let detail_x = step_x + 19. + action_w + 6.;
                        let detail_w = (CONTENT_W - CARD_PAD_X - 3. - detail_x).max(20.);
                        let _: () = msg_send![step.icon, setFrame: rect(step_x, sy + 3., 15., 15.)];
                        let _: () = msg_send![step.action, setFrame: rect(step_x + 19., sy + 1., action_w + 2., 18.)];
                        let _: () = msg_send![step.detail, setFrame: rect(detail_x, sy + 1., detail_w, 18.)];
                        step.y = sy;
                        sy += STEP_H;
                    }
                    act.y = y;
                    act.h = card_h;
                    y += card_h;
                }
            }
            prev = Some(kind);
        }
        self.height = y + 10.;
        self.apply_height();

        if follow {
            self.scroll_to_end();
        }
    }
    unsafe fn push_assistant(&mut self, text: String, streaming: bool) {
        let follow = self.at_bottom();
        self.ensure_header();
        let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 40.));
        let label = make_label(view, "", BODY, 0., ink(), false);
        let index = self.blocks.len();
        let copy = copy_button(view, self.delegate, index);
        let _: () = msg_send![copy, setHidden: Bool::YES];
        self.blocks.push(Block::Assistant(AssistantBlock {
            view,
            label,
            footer: Vec::new(),
            copy,
            text,
            meta: false,
            y: 0.,
            h: 40.,
            streaming,
        }));
        self.relayout(follow);
    }
    pub unsafe fn push(&mut self, who: &str, msg: &str) {
        let msg = msg.trim_end_matches('\n');
        if msg.trim().is_empty() {
            return;
        }
        match who {
            "你" => {
                let view = flip(self.doc, rect(PAD_X, 0., CONTENT_W, 40.));
                let (b, g) = bubble(view);
                let l = make_label(view, msg, BODY, 0., rgb(255, 255, 255), false);
                let copy = copy_button(view, self.delegate, self.blocks.len());
                let _: () = msg_send![copy,setHidden:Bool::YES];
                let _: () = msg_send![copy,setToolTip:&*ns("复制发送的消息")];
                let _: () = msg_send![copy,setAccessibilityLabel:&*ns("复制发送的消息")];
                let info: Obj = msg_send![class!(NSDictionary),dictionaryWithObject:copy,forKey:&*ns("messageCopy")];
                let area: Allocated<AnyObject> = msg_send![class!(NSTrackingArea), alloc];
                let area: Retained<AnyObject> = msg_send![area,initWithRect:NSRect::default(),options:0x281usize,owner:self.delegate,userInfo:info];
                let _: () = msg_send![view,addTrackingArea:&*area];
                self.blocks.push(Block::User(UserBlock {
                    view,
                    copy,
                    bubble: b,
                    gradient: g,
                    label: l,
                    text: msg.to_owned(),
                    y: 0.,
                    h: 40.,
                }));
                self.relayout(true);
            }
            "WaLi" => {
                self.finish_activity();
                self.push_assistant(msg.to_owned(), false);
            }
            label if crate::outcome::TaskOutcome::from_label(label)
                .is_some_and(|outcome| !outcome.is_success()) =>
            {
                // One arm for every non-success terminal state, so a new
                // outcome can never fall through to the generic step list.
                let outcome = crate::outcome::TaskOutcome::from_label(label)
                    .expect("guarded by from_label above");
                self.push_step(
                    ToolView {
                        symbol: outcome.symbol().into(),
                        action: outcome.title().into(),
                        detail: String::new(),
                    },
                    State::Failed,
                );
                self.finish_activity();
                self.push_assistant(msg.to_owned(), false);
            }
            "WaLi · 对话" => self.push_assistant(msg.to_owned(), false),
            "智能体 · 任务" => {}
            "智能体 · 调用" => {
                let (name, args) = msg.split_once(' ').unwrap_or((msg, ""));
                if name == "finish" {
                    // finish ends the turn; it is not a user-visible step.
                    return;
                }
                let tv = tool_view(name, args);
                self.push_step(tv, State::Running);
            }
            "智能体 · 结果" => {
                let failed = failed_note(msg);
                let Some(idx) = self.running_activity() else {
                    return;
                };
                let follow = self.at_bottom();
                if let Some(Block::Activity(act)) = self.blocks.get_mut(idx) {
                    let Some(step) = act
                        .steps
                        .iter_mut()
                        .rev()
                        .find(|s| s.state == State::Running)
                    else {
                        return;
                    };
                    if failed {
                        step.state = State::Failed;
                        act.failed = true;
                        let clean = msg
                            .trim_start_matches("工具执行失败：")
                            .trim_start_matches("工具执行失败")
                            .trim();
                        let detail = clip(clean, 30);
                        let _: () = msg_send![step.detail, setStringValue: &*ns(&detail)];
                        step.inline_detail = detail;
                        step.inline = format!("{} {}", step.action_text, step.inline_detail);
                    } else {
                        step.state = State::Done;
                        let _: () =
                            msg_send![step.detail, setStringValue: &*ns(&step.inline_detail)];
                    }
                    restyle_step(step);
                }
                self.refresh_activity(idx);
                self.relayout(follow);
            }
            "智能体 · 补充" => {
                self.push_step(
                    ToolView {
                        symbol: "sparkles",
                        action: "补充说明".into(),
                        detail: clip(msg, 26),
                    },
                    State::Done,
                );
            }
            "智能体 · 提醒" => {
                self.push_step(
                    ToolView {
                        symbol: "bell",
                        action: "继续完成".into(),
                        detail: clip(msg, 24),
                    },
                    State::Done,
                );
            }
            "已停止" => {
                let follow = self.at_bottom();
                let idx = match self.running_activity() {
                    Some(index) => index,
                    _ => {
                        self.ensure_header();
                        let act = self.make_activity(self.blocks.len());
                        self.blocks.push(Block::Activity(act));
                        self.blocks.len() - 1
                    }
                };
                if let Some(Block::Activity(act)) = self.blocks.get_mut(idx) {
                    act.failed = true;
                    act.running = false;
                    let step = make_step(
                        act.view,
                        ToolView {
                            symbol: "xmark.circle",
                            action: "已停止".into(),
                            detail: clip(msg, 26),
                        },
                        State::Failed,
                    );
                    act.steps.push(step);
                }
                self.refresh_activity(idx);
                self.relayout(follow);
            }
            _ => {
                let (symbol, action) = if let Some(rest) = who.strip_prefix("计划 · ") {
                    ("list.bullet", format!("执行计划 · {rest}"))
                } else {
                    match who {
                        "联网检索" => ("globe", "联网检索".into()),
                        "改口" => ("arrow.triangle.2.circlepath", "改口".into()),
                        "已暂停" => ("pause.circle", "已暂停".into()),
                        "继续任务" => ("play.circle", "继续任务".into()),
                        "队列" => ("text.append", "队列".into()),
                        "已定位" => ("scope", "已定位".into()),
                        "进度" => ("checkmark.circle", "进度".into()),
                        "等待授权" => ("lock.shield", "等待授权".into()),
                        "听写草稿 · 未发送" => ("mic.fill", "听写草稿".into()),
                        other => ("circle.fill", clip(other, 16)),
                    }
                };
                self.push_step(
                    ToolView {
                        symbol,
                        action,
                        detail: clip(msg, 34),
                    },
                    State::Done,
                );
            }
        }
    }
    pub unsafe fn begin_assistant(&mut self) {
        self.finish_activity();
        self.push_assistant(String::new(), true);
    }
    fn running_activity(&self) -> Option<usize> {
        self.blocks
            .iter()
            .rposition(|b| matches!(b, Block::Activity(a) if a.running))
    }
    pub(super) fn check_running_steps(&self, expected: usize) {
        let index = self
            .running_activity()
            .expect("activity was prematurely finished by dialogue");
        let Block::Activity(activity) = &self.blocks[index] else {
            unreachable!()
        };
        assert_eq!(activity.steps.len(), expected);
        assert!(!activity.interrupted);
    }
    pub(super) fn last_index(&self) -> usize {
        self.blocks.len().saturating_sub(1)
    }
    pub(super) unsafe fn begin_parallel(&mut self) -> usize {
        self.push_assistant(String::new(), true);
        self.last_index()
    }
    pub(super) unsafe fn parallel_delta(&mut self, index: usize, delta: &str) {
        let follow = self.at_bottom();
        if let Some(Block::Assistant(answer)) = self.blocks.get_mut(index)
            && answer.streaming
        {
            answer.text.push_str(delta);
        }
        self.relayout(follow);
    }
    pub(super) unsafe fn end_parallel(&mut self, index: usize, note: &str) {
        let follow = self.at_bottom();
        if let Some(Block::Assistant(answer)) = self.blocks.get_mut(index) {
            answer.streaming = false;
            answer.text.push_str(&format!("\n\n_{note}_"));
        }
        self.relayout(follow);
    }
    pub(super) unsafe fn finish_parallel(
        &mut self,
        index: usize,
        model: &str,
        usage: crate::model::Usage,
        elapsed: f64,
    ) {
        let follow = self.at_bottom();
        if let Some(Block::Assistant(answer)) = self.blocks.get_mut(index) {
            answer.streaming = false;
            answer.set_tags(&[format!(
                "并行对话 · {model} · {} · 输入 {} / 输出 {} tokens",
                format_elapsed(elapsed),
                usage.prompt,
                usage.completion
            )]);
        }
        self.session_prompt += usage.prompt;
        self.session_completion += usage.completion;
        self.update_summary();
        self.relayout(follow);
    }
    pub unsafe fn stream(&mut self, delta: &str) {
        let follow = self.at_bottom();
        let Some(Block::Assistant(a)) = self.blocks.last_mut() else {
            return;
        };
        if !a.streaming {
            return;
        }
        a.text.push_str(delta);
        self.relayout(follow);
    }
    pub unsafe fn finish_stream(&mut self) {
        let follow = self.at_bottom();
        match self.blocks.last_mut() {
            Some(Block::Assistant(a)) if a.streaming => {
                a.streaming = false;
                a.text = a.text.trim_end().to_owned();
            }
            _ => return,
        }
        self.relayout(follow);
    }
    pub unsafe fn interrupt_stream(&mut self, note: &str) {
        let follow = self.at_bottom();
        self.finish_activity();
        if let Some(Block::Assistant(a)) = self.blocks.last_mut()
            && a.streaming
        {
            a.streaming = false;
            a.text.push_str(&format!("\n\n_{note}_"));
            if !a.meta {
                a.set_tags(&["已停止".to_owned()]);
            }
        }
        self.relayout(follow);
    }
}
