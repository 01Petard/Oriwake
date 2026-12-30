// [INPUT]: 屏幕采样和窗口身份。
// [OUTPUT]: 定位并跟踪蓝色圆形目标。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use crate::desktop::coordinator::{ActionOutcome, ObservationSnapshot};
use crate::diagnostics::performance::Span;
use crate::task::{ActionGuard, Cancel, Notice};
use std::time::Duration;

const MAX_FRAME_AGE: Duration = Duration::from_millis(180);
const FEEDBACK_TIMEOUT: Duration = Duration::from_millis(800);
const TRACKING_TIMEOUT: Duration = Duration::from_secs(50);
const MAX_TARGETS: usize = 10;

pub(super) fn requested(goal: &str) -> Option<usize> {
    let request = goal.strip_prefix("连续点击")?;
    let (count, rest) = request.split_once("次蓝色圆形。")?;
    if rest.trim_end_matches('。') != "目标点击后会消失，每次在新位置出现时点一次，消失时等待"
    {
        return None;
    }
    let count = count.trim().parse().ok()?;
    (1..=MAX_TARGETS).contains(&count).then_some(count)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Missing,
    Ambiguous,
    Circle(NSPoint),
}

fn blue(pixel: &[u8]) -> bool {
    let b = u16::from(pixel[0]);
    let g = u16::from(pixel[1]);
    let r = u16::from(pixel[2]);
    b >= 140 && b >= g + 36 && b >= r + 55 && g >= 42
}

fn locate_circle(mut samples: video::PixelSamples) -> Target {
    let video::PixelSamples {
        width,
        height,
        origin,
        step,
        ..
    } = samples;
    let mut target = Target::Missing;
    let mut pending = Vec::new();
    for first in 0..samples.mask.len() {
        if !std::mem::take(&mut samples.mask[first]) {
            continue;
        }
        pending.push(first);
        let mut left = first % width;
        let mut right = left;
        let mut top = first / width;
        let mut bottom = top;
        let mut area = 0;
        while let Some(index) = pending.pop() {
            let x = index % width;
            let y = index / width;
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            area += 1;
            for neighbor in [
                (x > 0).then(|| index - 1),
                (x + 1 < width).then_some(index + 1),
                (y > 0).then(|| index - width),
                (y + 1 < height).then_some(index + width),
            ]
            .into_iter()
            .flatten()
            {
                if std::mem::take(&mut samples.mask[neighbor]) {
                    pending.push(neighbor);
                }
            }
        }
        let columns = right - left + 1;
        let rows = bottom - top + 1;
        let w = columns as f64 * step.width;
        let h = rows as f64 * step.height;
        let coverage = area as f64 / (columns * rows) as f64;
        if left == 0
            || top == 0
            || right + 1 == width
            || bottom + 1 == height
            || !(36. ..=104.).contains(&w)
            || !(36. ..=104.).contains(&h)
            || !(0.86..=1.16).contains(&(w / h))
            || !(0.66..=0.85).contains(&coverage)
        {
            continue;
        }
        if target != Target::Missing {
            return Target::Ambiguous;
        }
        target = Target::Circle(NSPoint::new(
            origin.x + (left + right) as f64 * step.width / 2.,
            origin.y + (top + bottom) as f64 * step.height / 2.,
        ));
    }
    target
}

fn inner_region(frame: NSRect) -> Result<NSRect, String> {
    // Limit automatic visual input to the window interior. Browser chrome
    // and borders are outside the region inspected by the detector.
    let width = frame.size.width - 48.;
    let height = frame.size.height - 126.;
    if width < 240. || height < 180. {
        return Err("窗口内容范围过小，未执行连续点击".into());
    }
    Ok(NSRect::new(
        NSPoint::new(frame.origin.x + 24., frame.origin.y + 106.),
        NSSize::new(width, height),
    ))
}

fn wait_capture(tx: &UiSender, id: u64, cancel: &Cancel) -> Result<(), String> {
    let (reply, received) = mpsc::channel();
    tx.send(Event::AgentCapture(id, cancel.clone(), reply))
        .map_err(|_| "界面已退出")?;
    let deadline = Instant::now() + Duration::from_secs(9);
    loop {
        cancel.check()?;
        match received.recv_timeout(Duration::from_millis(40)) {
            Ok(result) => return result.map(|_| ()),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(_) => return Err("屏幕感知未就绪，未开始连续点击".into()),
        }
    }
}

fn verify_window(pid: i32, window: controls::pilot::CgWindow, cancel: &Cancel) -> Result<(), String> {
    cancel.check()?;
    if unsafe { navigation::screen_locked() } || controls::pilot::tracking_window(pid) != Some(window) {
        return Err("目标窗口或前台应用已变化，连续点击已停止".into());
    }
    Ok(())
}

fn track(
    pid: i32,
    screen: NSSize,
    window: controls::pilot::CgWindow,
    count: usize,
    cancel: &Cancel,
    mut tell: impl FnMut(Notice),
) -> Result<String, String> {
    let region = inner_region(window.frame)?;
    let timing = Span::new("continuous_target");
    let mut after = video::current_frame();
    after.sequence = after.sequence.saturating_sub(1);
    let deadline = Instant::now() + TRACKING_TIMEOUT;
    let mut verified = 0;
    let mut previous: Option<NSPoint> = None;
    timing.record("ready", serde_json::json!({ "count": count }));
    while verified < count && Instant::now() < deadline {
        if unsafe { active() } != pid {
            return Err("目标应用离开前台，连续点击已停止".into());
        }
        let Some(frame) = video::Reference::next_window_frame(
            after.capture,
            after.sequence,
            deadline.min(Instant::now() + Duration::from_millis(100)),
            cancel,
        )?
        else {
            continue;
        };
        after = frame.frame();
        let Target::Circle(at) = locate_circle(frame.sample_window(region, screen, blue)?) else {
            continue;
        };
        if frame.age() > MAX_FRAME_AGE
            || previous.is_some_and(|old| (at.x - old.x).hypot(at.y - old.y) < 36.)
            || frame.verify(screen, at).is_err()
        {
            continue;
        }
        verify_window(pid, window, cancel)?;
        let snapshot = ObservationSnapshot::new(
            cancel.session_id(),
            cancel.task_id(),
            cancel.intent_id(),
            cancel.revision(),
        );
        cancel.record_snapshot(snapshot)?;
        let lease = cancel.begin_action()?;
        let mut guard = ActionGuard::new(cancel, lease)?;
        let watermark = video::current_frame();
        let start = Instant::now();
        controls::pilot::tracking_click(pid, window, at, cancel, lease, || {
            if frame.age() > MAX_FRAME_AGE {
                return Err("目标画面过期".into());
            }
            frame.verify(screen, at)
        })?;
        timing.record(
            "dispatched",
            serde_json::json!({
                "frame_sequence": after.sequence,
                "action_id": lease.ticket().action.get(),
                "frame_age_ms": frame.age().as_millis(),
            }),
        );

        after = watermark;
        loop {
            let Some(later) =
                video::Reference::next_window_frame(after.capture, after.sequence, start + FEEDBACK_TIMEOUT, cancel)?
            else {
                return Err(format!(
                    "已核实 {verified}/{count} 次。最后一次点击后未能核实目标消失，已停止"
                ));
            };
            after = later.frame();
            if frame.same_patch(&later, screen, at)? {
                continue;
            }
            verify_window(pid, window, cancel)?;
            match locate_circle(later.sample_window(region, screen, blue)?) {
                Target::Missing => break,
                Target::Circle(next) if (at.x - next.x).hypot(at.y - next.y) >= 36. => {
                    // A new frame can contain the next target. Let the outer
                    // loop inspect it without retrying the previous action.
                    after.sequence -= 1;
                    break;
                }
                _ => {}
            }
        }
        guard.finish(ActionOutcome::Succeeded)?;
        verified += 1;
        previous = Some(at);
        timing.record(
            "verified",
            serde_json::json!({
                "action_id":lease.ticket().action.get(), "count":verified,
                "feedback_ms":start.elapsed().as_millis()
            }),
        );
        tell(Notice::Verified(format!(
            "已核实 {verified}/{count} 次点击后蓝色圆形消失"
        )));
    }
    if verified == count {
        Ok(format!("已点击 {verified} 次蓝色圆形，逐次核实点击后目标消失。"))
    } else {
        Err(format!("已核实 {verified}/{count} 次。等待新位置目标超时，已停止"))
    }
}

pub(super) unsafe fn start(app: &mut App, goal: &str, count: usize) {
    let pid = active();
    let window = controls::focus::is_chrome(pid)
        .then(|| controls::pilot::tracking_window(pid))
        .flatten();
    app.begin_job();
    let Some(window) = window else {
        return app.complete(Err("请先将目标 Chrome 窗口放在前台，未开始连续点击".into()));
    };
    app.pid = pid;
    let job = app.job.as_mut().expect("started tracking job");
    job.pid = pid;
    job.goal = Some(goal.into());
    let cancel = job.cancel.scoped();
    let id = app.session.revision;
    let tx = app.tx.clone();
    let screen = screen_frame().size;
    app.task_activity = "正在持续观察蓝色圆形".into();
    set(app.status, &app.task_activity);
    std::thread::spawn(move || {
        let result = wait_capture(&tx, id, &cancel).and_then(|()| {
            track(pid, screen, window, count, &cancel, |notice| {
                let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
            })
        });
        if cancel.try_finish() || cancel.check().is_ok() {
            let _ = tx.send(Event::Completed(id, result));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(shapes: &[(isize, isize, bool)]) -> video::PixelSamples {
        let mask = (0..32)
            .flat_map(|y| {
                (0..48).map(move |x| {
                    shapes.iter().any(|&(cx, cy, circle)| {
                        let dx: isize = x - cx;
                        let dy: isize = y - cy;
                        if circle {
                            dx * dx + dy * dy <= 100
                        } else {
                            dx.abs() <= 10 && dy.abs() <= 10
                        }
                    })
                })
            })
            .collect();
        video::PixelSamples {
            width: 48,
            height: 32,
            mask,
            origin: NSPoint::new(0., 0.),
            step: NSSize::new(3., 3.),
        }
    }

    #[test]
    fn finds_a_single_circle_and_rejects_squares_and_ambiguous_targets() {
        assert_eq!(
            locate_circle(painted(&[(13, 15, true), (35, 15, false)])),
            Target::Circle(NSPoint::new(39., 45.))
        );
        assert_eq!(locate_circle(painted(&[(13, 15, false)])), Target::Missing);
        assert_eq!(
            locate_circle(painted(&[(13, 15, true), (35, 15, true)])),
            Target::Ambiguous
        );
        assert_eq!(locate_circle(painted(&[(8, 15, true)])), Target::Missing);
    }
}
