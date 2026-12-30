// [INPUT]: pilot.rs的公开与内部接口。
// [OUTPUT]: 验证逐步驱动屏幕操作并返回回执。
// [POS]: 仅在测试构建中编译，由 native/controls/pilot.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

fn frame(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

#[test]
fn matching_ax_window_still_requires_the_same_window_id_and_geometry() {
    let bounds = frame(10., 20., 900., 700.);
    let window = CgWindow { id: 1, frame: bounds };
    let compositor_bounds = frame(10., 20., 900., 698.);
    let changed = CgWindow {
        id: 1,
        frame: compositor_bounds,
    };
    assert!(same_window_geometry(window, bounds, changed, bounds, true));
    assert!(!same_window_geometry(window, bounds, changed, bounds, false));
    assert!(!same_window_geometry(window, bounds, changed, compositor_bounds, true));
    assert!(!same_window_geometry(
        window,
        bounds,
        CgWindow { id: 2, ..changed },
        bounds,
        true
    ));
}

#[test]
fn strict_cg_window_accepts_only_opaque_normal_windows_with_sane_geometry() {
    let valid = frame(10., 20., 900., 700.);
    assert_eq!(
        strict_cg_window(42, 0, 1.0, 7, valid),
        Some(CgWindow { id: 7, frame: valid })
    );
    assert!(strict_cg_window(0, 0, 1.0, 7, valid).is_none());
    assert!(strict_cg_window(-1, 0, 1.0, 7, valid).is_none());
    assert!(strict_cg_window(42, 1, 1.0, 7, valid).is_none());
    assert!(strict_cg_window(42, 0, 0.0, 7, valid).is_none());
    assert!(strict_cg_window(42, 0, f64::NAN, 7, valid).is_none());
    assert!(strict_cg_window(42, 0, 1.0, 0, valid).is_none());
    assert!(strict_cg_window(42, 0, 1.0, 7, frame(0., 0., 79., 700.)).is_none());
    assert!(strict_cg_window(42, 0, 1.0, 7, frame(0., 0., 900., 79.)).is_none());
    assert!(strict_cg_window(42, 0, 1.0, 7, frame(f64::NAN, 0., 900., 700.)).is_none());
    assert!(strict_cg_window(42, 0, 1.0, 7, frame(0., 0., f64::INFINITY, 700.)).is_none());
}

#[test]
fn cg_window_selection_uses_largest_area_and_stable_tie_order() {
    let small = frame(0., 0., 200., 300.);
    let large = frame(0., 0., 1000., 800.);
    let tie = frame(100., 100., 1000., 800.);
    let chosen =
        choose_cg_window([(42, 0, 1.0, 1, small), (42, 0, 1.0, 2, large), (42, 0, 1.0, 3, tie)].into_iter()).unwrap();
    assert_eq!(chosen.id, 2);

    assert!(
        choose_cg_window(
            [
                (42, 1, 1.0, 1, large),
                (42, 0, 0.0, 2, large),
                (42, 0, 1.0, 3, frame(0., 0., 10., 10.)),
            ]
            .into_iter()
        )
        .is_none()
    );
}

fn window_read() -> WindowRead {
    WindowRead {
        pid: 42,
        ax_window: None,
        cg: CgWindow {
            id: 7,
            frame: frame(10., 20., 900., 700.),
        },
        frame: frame(10., 20., 900., 700.),
        web_area: None,
        region: frame(10., 20., 900., 700.),
        requested_content_only: true,
        actual_content_only: false,
        snapshot: crate::desktop::coordinator::ObservationSnapshot::default(),
        capture: video::CaptureStamp {
            generation: 3,
            token: video::CaptureToken::default(),
        },
        sequence: 11,
        pixels: None,
        text: "ocr".into(),
        ax_text: false,
    }
}

#[test]
fn frame_only_window_read_keeps_requested_and_actual_sources_distinct() {
    let read = window_read();
    assert!(read.requested_content_only());
    assert!(!read.actual_content_only());
    assert!(!read.ax_text);
    assert!(read.ax_window.is_none());
}

#[test]
fn window_identity_changes_invalidate_previous_read() {
    let mut read = window_read();
    assert!(read.same_target(&window_read()));

    let mut changed = window_read();
    changed.pid = 43;
    assert!(!read.same_target(&changed));

    let mut changed = window_read();
    changed.capture.generation = 4;
    assert!(!read.same_target(&changed));

    let mut changed = window_read();
    changed.cg.id = 8;
    assert!(!read.same_target(&changed));

    let mut changed = window_read();
    changed.frame.origin.x += 1.;
    assert!(!read.same_target(&changed));

    let mut changed = window_read();
    changed.region.size.width -= 1.;
    assert!(!read.same_target(&changed));

    // Sequence is a sample-order detail, not target identity. A newer
    // frame for the same stable window and region remains comparable.
    let mut later = window_read();
    later.sequence = 12;
    assert!(read.same_target(&later));

    read.text = "different".into();
    assert!(read.same_target(&later));
    assert_ne!(read.text, later.text);
}

#[test]
fn short_ax_text_waits_but_keeps_the_most_complete_read() {
    assert!(short_ax_text("百度一下"));
    assert!(!short_ax_text(&"搜索结果".repeat(30)));
    assert_eq!(
        pick_ax_text(Some("短".into()), Some("更完整的页面".into())).as_deref(),
        Some("更完整的页面")
    );
    assert_eq!(
        pick_ax_text(Some("完整结果".into()), Some("短".into())).as_deref(),
        Some("完整结果")
    );
    assert_eq!(
        pick_ax_text(Some("旧页面".into()), Some("新页面".into())).as_deref(),
        Some("新页面")
    );
}
#[test]
fn result_frames_arriving_during_dispatch_remain_eligible() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let frames = AtomicU64::new(7);
    let current = || video::FrameMark {
        sequence: frames.load(Ordering::Relaxed),
        ..video::FrameMark::default()
    };
    let (watermark, result) = dispatch_watermark(&current, || {
        frames.store(8, Ordering::Relaxed);
        Ok(false)
    });
    result.unwrap();
    assert!(frames.load(Ordering::Relaxed) > watermark.sequence);
}
#[test]
fn readonly_verification_cannot_dispatch_a_mutation() {
    for action in [
        Decision::Click { x: 1, y: 2 },
        Decision::Key { key: "return".into() },
        Decision::Type { text: "hello".into() },
        Decision::Scroll { x: 5, y: 5, lines: -1 },
    ] {
        assert!(check_mode(&action, true).is_err());
        check_mode(&action, false).unwrap();
    }
    check_mode(
        &Decision::Done {
            note: "observed".into(),
        },
        true,
    )
    .unwrap();
}

#[test]
fn single_action_mode_stops_after_submission_or_success_but_allows_unsubmitted_precheck_retry() {
    let single = Mode {
        single_action: true,
        ..Mode::default()
    };
    let multi = Mode::default();
    assert_eq!(single_action_step(single, true, false), DriveStep::Stop);
    assert_eq!(single_action_step(single, true, true), DriveStep::Stop);
    assert_eq!(single_action_step(single, false, true), DriveStep::Stop);
    assert_eq!(single_action_step(single, false, false), DriveStep::Continue);
    assert_eq!(single_action_step(multi, true, true), DriveStep::Continue);
    assert_eq!(single_action_step(multi, false, false), DriveStep::Continue);
}

#[test]
fn action_baseline_requires_a_ready_view_and_nonzero_structure_fingerprint() {
    assert!(action_baseline_ready(true, 1));
    assert!(action_baseline_ready(true, u64::MAX));
    assert!(!action_baseline_ready(false, 1));
    assert!(!action_baseline_ready(true, 0));
    assert!(!action_baseline_ready(false, 0));
}

#[test]
fn structure_guard_rejects_stale_broken_or_unknown_baselines() {
    assert!(structure_guard_accepts(true, 42, true));
    assert!(!structure_guard_accepts(false, 42, true));
    assert!(!structure_guard_accepts(true, 0, true));
    assert!(!structure_guard_accepts(true, 42, false));
    assert!(!structure_guard_accepts(false, 0, false));
}

#[test]
fn unchanged_inputs_stop_before_another_model_request() {
    let mut guard = ProgressGuard::default();
    let scroll = Decision::Scroll {
        x: 500,
        y: 500,
        lines: -5,
    };
    guard.observe("same", None).unwrap();
    guard.observe("same", Some(&scroll)).unwrap();
    assert!(guard.observe("same", Some(&scroll)).is_err());
}
#[test]
fn distinct_inputs_and_unsubmitted_actions_do_not_trip_stagnation() {
    let mut guard = ProgressGuard::default();
    let a = Decision::Key { key: "cmd+a".into() };
    let b = Decision::Key { key: "return".into() };
    guard.observe("same", None).unwrap();
    guard.observe("same", Some(&a)).unwrap();
    guard.observe("same", Some(&b)).unwrap();
    guard.observe("same", None).unwrap();
    guard.observe("same", Some(&b)).unwrap();
    guard.observe("changed", Some(&b)).unwrap();
    assert_eq!(guard.unchanged, 0);
}
#[test]
fn grid_and_commands() {
    let s = NSSize::new(1440., 900.);
    assert_eq!(point(s, 500, 500).unwrap(), NSPoint::new(720., 450.));
    assert!(point(s, 1000, 100).is_err());
    // An unknown action name is still rejected outright.
    assert!(serde_json::from_str::<Decision>(r#"{"action":"shell","cmd":"echo"}"#).is_err());
    // Extra fields are ignored instead of failing the whole step: the
    // executor parses exactly one Decision, so a chained "then" can never
    // dispatch a second command — it runs the click only, and the post
    // verification decides whether the goal advanced.
    assert!(serde_json::from_str::<Decision>(r#"{"action":"click","x":100,"y":200,"then":"press"}"#).is_ok());
    // cmd+q (退出应用) and cmd+<digit> (模式切换) are legitimate; long
    // modifier names normalize to short ones. Unknown combos still fail.
    assert!(Decision::Key { key: "cmd+2".into() }.caption().is_ok());
    assert!(
        Decision::Key {
            key: "command+2".into()
        }
        .caption()
        .is_ok()
    );
    assert!(
        Decision::Key {
            key: "cmd+shift+4".into()
        }
        .caption()
        .is_err()
    );
    assert!(Decision::Scroll { x: 1, y: 1, lines: 99 }.caption().is_err());
    let body = request(&Profile::preset(3), "找下载", &[], "[[1,2,\"下载\"]]".into(), false);
    assert!(!body.to_string().contains("image_url"));
    assert!(body["messages"][1]["content"].as_str().unwrap().contains("找下载"));
}
#[test]
fn build_events_without_posting() {
    unsafe {
        for e in [
            CGEventCreateMouseEvent(NIL, 1, NSPoint::new(12., 34.), 0),
            CGEventCreateKeyboardEvent(NIL, 48, true),
            CGEventCreateScrollWheelEvent2(NIL, 1, 1, -2, 0, 0),
        ] {
            assert!(!e.is_null());
            CFRelease(e);
        }
    }
}

#[test]
fn replace_paste_is_cmd_a_then_cmd_v_without_return() {
    assert_eq!(
        REPLACE_PASTE_KEYS,
        [chord("cmd+a").unwrap().0, chord("cmd+v").unwrap().0]
    );
    assert_eq!(REPLACE_PASTE_KEYS, [0, 9]);
    assert!(!REPLACE_PASTE_KEYS.contains(&36));
}
