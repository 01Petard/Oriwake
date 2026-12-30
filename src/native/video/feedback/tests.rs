// [INPUT]: feedback.rs的公开与内部接口。
// [OUTPUT]: 验证画面变化判断与动作回执。
// [POS]: 仅在测试构建中编译，由 native/video/feedback.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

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
        fn CVPixelBufferCreate(a: Obj, w: usize, h: usize, fmt: u32, attrs: Obj, out: *mut Obj) -> i32;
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
        *CVPixelBufferGetBaseAddress(buf).cast::<u8>().add(40 * stride + 40 * 4) = 1;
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
        fn CVPixelBufferCreate(a: Obj, w: usize, h: usize, fmt: u32, attrs: Obj, out: *mut Obj) -> i32;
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
    assert_eq!(wait_for(None, 1, Some(Duration::ZERO), Duration::ZERO), Ok(None));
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
