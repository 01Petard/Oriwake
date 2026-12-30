// [INPUT]: video.rs的公开与内部接口。
// [OUTPUT]: 验证采集流生命周期及帧归属。
// [POS]: 仅在测试构建中编译，由 native/video.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[test]
fn capture_permission_failures_keep_the_hard_block_code() {
    let permission = capture_error_reason(Some(-3801), "屏幕采集启动失败，请重试");
    assert_eq!(permission, screen_permission_error());
    assert!(permission.starts_with("[BLOCKED_PERMISSION_SCREEN]"));

    let missing = screen_permission_error();
    assert!(missing.starts_with("[BLOCKED_PERMISSION_SCREEN]"));

    let transient = capture_error_reason(Some(-3802), "屏幕采集启动失败，请重试");
    assert_eq!(transient, "屏幕采集启动失败，请重试");
    assert!(!transient.starts_with("[BLOCKED_"));
}

#[test]
fn capture_tokens_are_unique_and_only_the_selected_capture_is_current() {
    let first = CaptureToken::next();
    let second = CaptureToken::next();
    assert!(first.is_valid() && second.is_valid());
    assert_ne!(first, second);

    let first_stamp = CaptureStamp {
        generation: 1,
        token: first,
    };
    let second_stamp = CaptureStamp {
        generation: 2,
        token: second,
    };
    assert_ne!(first_stamp, second_stamp);
    assert!(first_stamp.is_valid());
    assert!(!CaptureStamp::default().is_valid());
}

#[test]
fn task_capture_never_stops_or_claims_a_user_stream() {
    let mut ownership = CaptureOwnership::default();
    let user = CaptureToken::next();
    assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Start);
    assert_eq!(ownership.request(CaptureOwner::User), CaptureRequest::Start);

    assert_eq!(ownership.begin(CaptureOwner::User, user), None);
    assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Wait);
    assert_eq!(ownership.finish(user, true), Some(CaptureOwner::User));
    assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Reuse);
    assert_eq!(ownership.stop_task(), None);
    assert_eq!(ownership.owner(), Some(CaptureOwner::User));
    assert_eq!(ownership.token(), Some(user));
}

#[test]
fn task_stream_is_reused_only_by_the_task_and_can_be_stopped_by_it() {
    let mut ownership = CaptureOwnership::default();
    let task = CaptureToken::next();
    assert_eq!(ownership.begin(CaptureOwner::Task, task), None);
    assert_eq!(ownership.finish(task, true), Some(CaptureOwner::Task));
    assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Reuse);
    // A user toggle must cancel/replace the task owner explicitly rather
    // than silently reclassifying the existing stream as user-owned.
    assert_eq!(ownership.request(CaptureOwner::User), CaptureRequest::Wait);
    assert_eq!(ownership.stop_task(), Some(task));
    assert!(!ownership.is_requested());
}

#[test]
fn late_callbacks_cannot_retire_or_replace_a_new_capture_generation() {
    let mut ownership = CaptureOwnership::default();
    let old = CaptureToken::next();
    let new = CaptureToken::next();
    assert_eq!(ownership.begin(CaptureOwner::Task, old), None);
    assert_eq!(ownership.begin(CaptureOwner::Task, new), Some(old));
    assert_eq!(ownership.finish(old, true), None);
    assert_eq!(ownership.finish(old, false), None);
    assert!(!ownership.stop_token(old));
    assert_eq!(ownership.token(), Some(new));
    assert_eq!(ownership.finish(new, true), Some(CaptureOwner::Task));
}

#[test]
fn capture_ownership_accepts_one_current_receipt_and_cleans_up_failures() {
    let mut ownership = CaptureOwnership::default();
    let current = CaptureToken::next();
    assert_eq!(ownership.begin(CaptureOwner::User, current), None);
    assert_eq!(ownership.finish(current, true), Some(CaptureOwner::User));
    assert_eq!(ownership.finish(current, true), None);
    assert_eq!(ownership.finish(current, false), None);
    assert_eq!(ownership.owner(), Some(CaptureOwner::User));
    assert_eq!(ownership.token(), Some(current));
    assert_eq!(ownership.stop_task(), None);

    let failed = CaptureToken::next();
    assert_eq!(ownership.begin(CaptureOwner::Task, failed), Some(current));
    assert_eq!(ownership.finish(failed, false), Some(CaptureOwner::Task));
    assert!(!ownership.is_requested());
    assert_eq!(ownership.owner(), None);
    assert_eq!(ownership.token(), None);
    assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Start);
}

#[test]
fn expired_capture_callbacks_cannot_clear_or_replace_the_new_stream() {
    let mut ownership = CaptureOwnership::default();
    let old = CaptureToken::next();
    let new = CaptureToken::next();
    assert_eq!(ownership.begin(CaptureOwner::Task, old), None);
    assert_eq!(ownership.finish(old, true), Some(CaptureOwner::Task));
    assert_eq!(ownership.begin(CaptureOwner::Task, new), Some(old));
    assert_eq!(ownership.finish(old, true), None);
    assert_eq!(ownership.finish(old, false), None);
    assert_eq!(ownership.finish(new, true), Some(CaptureOwner::Task));
    assert_eq!(ownership.finish(old, true), None);
    assert_eq!(ownership.finish(old, false), None);
    assert!(!ownership.stop_token(old));
    assert_eq!(ownership.owner(), Some(CaptureOwner::Task));
    assert_eq!(ownership.token(), Some(new));
    assert_eq!(ownership.request(CaptureOwner::Task), CaptureRequest::Reuse);
    assert_eq!(ownership.stop_task(), Some(new));
}
