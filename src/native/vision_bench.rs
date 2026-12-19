// All pixels originate here. No desktop or camera access in this fixture.
use super::*;
#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferCreate(a: Obj, w: usize, h: usize, fmt: u32, attrs: Obj, out: *mut Obj) -> i32;
    fn CVPixelBufferLockBaseAddress(buf: Obj, options: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buf: Obj, options: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(buf: Obj) -> *mut c_void;
    fn CVPixelBufferGetBytesPerRow(buf: Obj) -> usize;
    fn CGColorSpaceCreateDeviceRGB() -> Obj;
    fn CGBitmapContextCreate(
        base: *mut c_void,
        w: usize,
        h: usize,
        depth: usize,
        stride: usize,
        space: Obj,
        flags: u32,
    ) -> Obj;
    fn CGContextSetRGBFillColor(ctx: Obj, r: f64, g: f64, b: f64, a: f64);
    fn CGContextFillRect(ctx: Obj, rect: NSRect);
    fn CGContextSetTextPosition(ctx: Obj, x: f64, y: f64);
    fn CFRelease(o: Obj);
}
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTLineCreateWithAttributedString(attr: Obj) -> Obj;
    fn CTLineDraw(line: Obj, ctx: Obj);
}
const W: usize = 1440;
const H: usize = 900;
unsafe fn paint(n: usize, repeat: bool) -> (Obj, NSRect, &'static str) {
    let spatial = (266..366).contains(&n);
    let mut buf = NIL;
    assert_eq!(
        CVPixelBufferCreate(NIL, W, H, u32::from_be_bytes(*b"BGRA"), NIL, &mut buf),
        0
    );
    assert_eq!(CVPixelBufferLockBaseAddress(buf, 0), 0);
    let space = CGColorSpaceCreateDeviceRGB();
    let ctx = CGBitmapContextCreate(
        CVPixelBufferGetBaseAddress(buf),
        W,
        H,
        8,
        CVPixelBufferGetBytesPerRow(buf),
        space,
        0x2002,
    );
    assert!(!ctx.is_null());
    let bg = if n % 4 >= 2 { 0.12 } else { 1.0 };
    CGContextSetRGBFillColor(ctx, bg, bg, bg, 1.);
    CGContextFillRect(ctx, rect(0., 0., W as f64, H as f64));
    let labels = if n.is_multiple_of(2) {
        ["保存文稿", "打开目录", "返回首页", "取消操作"]
    } else {
        ["Preview", "Save File", "Open Folder", "Cancel"]
    };
    let size = [18., 24., 32.][n % 3];
    let key = (n * 13 + n / 5) % 6;
    let mut expected = NSRect::default();
    let font: Obj = msg_send![class!(NSFont),systemFontOfSize:size];
    let attrs: Obj = msg_send![class!(NSMutableDictionary), dictionary];
    let fg = 1. - bg;
    let color: Obj = msg_send![class!(NSColor),colorWithWhite:fg,alpha:1f64];
    let _: () = msg_send![attrs,setObject:font,forKey:&*ns("NSFont")];
    let _: () = msg_send![attrs,setObject:color,forKey:&*ns("NSColor")];
    for i in 0..6 {
        let x = (70 + 450 * (i % 3) + (n * 11 + i * 5) % 96) as f64;
        let y = (110 + 430 * (i / 3) + (n * 71 + i * 21) % 170) as f64;
        let y = if spatial {
            (130 + 430 * (i / 3) + (n * 71) % 140) as f64
        } else {
            y
        };
        let target = if spatial { i == 4 } else { i == key };
        if target {
            expected = rect(x - 8., y - 12., 220., 60.);
        }
        let s = if spatial {
            if n.is_multiple_of(2) {
                ["订单甲", "查看", "取消", "订单乙", "查看", "取消"][i]
            } else {
                [
                    "Order Alpha",
                    "Review",
                    "Cancel",
                    "Order Beta",
                    "Review",
                    "Cancel",
                ][i]
            }
        } else if target || (repeat && i == (key + 1) % 6) {
            labels[0]
        } else {
            labels[1 + i % 3]
        };
        let alloc: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
        let attr: Retained<AnyObject> = msg_send![alloc,initWithString:&*ns(s),attributes:attrs];
        let line = CTLineCreateWithAttributedString(Retained::as_ptr(&attr) as Obj);
        CGContextSetTextPosition(ctx, x, y);
        CTLineDraw(line, ctx);
        CFRelease(line);
    }
    CFRelease(ctx);
    CFRelease(space);
    assert_eq!(CVPixelBufferUnlockBaseAddress(buf, 0), 0);
    (
        buf,
        expected,
        if !spatial {
            labels[0]
        } else if n.is_multiple_of(2) {
            "订单乙右侧的查看"
        } else {
            "Order Beta右侧的Review"
        },
    )
}
pub unsafe fn bench() {
    let mut timings = Vec::new();
    let mut hits = [0; 2];
    let mut wrong = 0;
    let mut duplicate = 0;
    let mut absent = 0;
    let mut spatial_hits = [0; 2];
    let mut spatial_wrong = 0;
    let mut spatial_times = Vec::new();
    let mut near = 0;
    for n in 0..390 {
        objc2::rc::autoreleasepool(|_| {
            let (buf, f, label) = paint(n, (206..216).contains(&n));
            let label = if n >= 366 {
                if n % 2 == 0 {
                    "保存文档"
                } else {
                    "Previem"
                }
            } else if !(216..266).contains(&n) {
                label
            } else if n % 2 == 0 {
                "保存草稿"
            } else {
                "Review menu"
            };
            let start = Instant::now();
            let result = video::locate(buf, label);
            let elapsed = start.elapsed().as_micros();
            CFRelease(buf);
            if n >= 366 {
                near += usize::from(result.is_some());
                return;
            }
            if n < 6 {
                return;
            }
            if (216..266).contains(&n) {
                absent += usize::from(result.is_some());
                return;
            }
            if (206..216).contains(&n) {
                duplicate += usize::from(result.is_some());
                return;
            }
            if n >= 266 {
                spatial_times.push(elapsed)
            } else {
                timings.push(elapsed)
            }
            if let Some(r) = result {
                let x = (r.origin.x + r.size.width / 2.) * W as f64;
                let y = (r.origin.y + r.size.height / 2.) * H as f64;
                if x >= f.origin.x
                    && x <= f.origin.x + f.size.width
                    && y >= f.origin.y
                    && y <= f.origin.y + f.size.height
                {
                    if n >= 266 {
                        spatial_hits[n % 2] += 1
                    } else {
                        hits[n % 2] += 1;
                    }
                } else if n >= 266 {
                    spatial_wrong += 1
                } else {
                    wrong += 1
                }
            }
        });
    }
    println!("near_false_positive={near}/24");
    timings.sort_unstable();
    println!(
        "vision_1440x900 n=200 zh={}/100 en={}/100 wrong={} duplicate_false_positive={}/10 absent_false_positive={absent}/50 p50_us={} p95_us={} p99_us={}",
        hits[0], hits[1], wrong, duplicate, timings[99], timings[189], timings[197]
    );

    spatial_times.sort_unstable();
    println!(
        "spatial n=100 zh={}/50 en={}/50 wrong={spatial_wrong} p50_us={} p95_us={}",
        spatial_hits[0], spatial_hits[1], spatial_times[49], spatial_times[94]
    );
}
