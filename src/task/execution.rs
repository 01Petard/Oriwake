// [INPUT]: Plan与Desktop实现。
// [OUTPUT]: 执行步骤并确认动作终态。
// [POS]: 由 task/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
pub(super) fn observe<D: Desktop>(
    desktop: &mut D,
    step: &Step,
    cancel: &Cancel,
    timeout: Duration,
    verify: bool,
) -> Result<(D::Target, Bounds), String> {
    let start = Instant::now();
    let mut unconfirmed_absence = false;
    loop {
        cancel.check()?;
        let observation = desktop.wait_probe(step, cancel)?;
        cancel.check()?;
        match observation {
            WaitProbe::Found(target, frame) if !verify || desktop.checked(&target) == step.wanted() => {
                return Ok((target, frame));
            }
            WaitProbe::AbsentSettled => {
                return Err(format!("找不到「{}」，已确认当前窗口稳定且没有该目标", step.label));
            }
            WaitProbe::AbsentProvisional => {
                unconfirmed_absence = true;
            }
            WaitProbe::Found(..) => {}
        }
        if start.elapsed() >= timeout {
            return Err(if verify {
                "未能核实变更，已停止，不会重复点击".into()
            } else if unconfirmed_absence {
                format!(
                    "[BLOCKED_OBSERVATION_INCOMPLETE] 观察不完整，暂时无法确认「{}」是否存在；未把稀疏或未稳定观察当作目标不存在",
                    step.label
                )
            } else {
                format!("找不到「{}」，已停止", step.label)
            });
        }
        cancel.check()?;
        std::thread::sleep(Duration::from_millis(65));
        cancel.check()?;
    }
}
pub fn run<D: Desktop>(
    desktop: &mut D,
    plan: Plan,
    cancel: &Cancel,
    tell: impl FnMut(Notice),
) -> Result<String, String> {
    run_inner(desktop, plan, cancel, tell)
}

struct ActionCleanup<'a> {
    cancel: &'a Cancel,
    lease: Option<ActionLease>,
    opened: usize,
}

impl<'a> ActionCleanup<'a> {
    fn new(cancel: &'a Cancel, lease: ActionLease, opened: usize) -> Self {
        Self {
            cancel,
            lease: Some(lease),
            opened,
        }
    }

    fn rollback(&self) -> Result<(), String> {
        let rolled_back = self.opened & !IN_FLIGHT;
        self.cancel
            .0
            .state
            .compare_exchange(self.opened, rolled_back, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| "动作已失效".to_owned())
    }

    fn finish(mut self, outcome: ActionOutcome) -> Result<(), String> {
        let Some(lease) = self.lease else {
            return Ok(());
        };
        let next = self.opened & !IN_FLIGHT;
        let confirm = || {
            self.cancel
                .0
                .state
                .compare_exchange(self.opened, next + 1, Ordering::AcqRel, Ordering::Acquire)
                .map(|_| ())
                .map_err(|_| "动作已失效".to_owned())
        };
        let result = match lease {
            ActionLease::Owned(_) => self.cancel.gate().complete_with(lease, outcome, confirm),
            ActionLease::Borrowed(_) => self.cancel.gate().confirm_shared_with(lease, confirm),
        };
        // Keep the lease until the terminal receipt was actually accepted.
        // If confirmation fails, Drop must still close the reserved slot and
        // turn a dispatched action into sticky UNKNOWN.
        result?;
        self.lease = None;
        Ok(())
    }
}

impl Drop for ActionCleanup<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let confirm = || self.rollback();
            match lease {
                ActionLease::Owned(_) => {
                    let _ = self.cancel.gate().abort_with(lease, confirm);
                }
                ActionLease::Borrowed(_) => {
                    let _ = self.cancel.gate().confirm_shared_with(lease, confirm);
                }
            }
        }
    }
}

/// Owns one outer write slot across a complete tool/task operation. The slot
/// is only retired once a terminal receipt is accepted, so every early return
/// and unwind has exactly one cleanup path. A dispatched but unsettled action
/// is converted to sticky UNKNOWN by `abort_with`; it is never replayed.
pub struct ActionGuard {
    cancel: Cancel,
    lease: Option<ActionLease>,
}

impl ActionGuard {
    pub fn new(cancel: &Cancel, lease: ActionLease) -> Result<Self, String> {
        if !lease.is_owned() {
            return Err("外层工具必须拥有独立动作票据".into());
        }
        if !cancel.lease_is_current(lease)? {
            return Err("动作票据已失效".into());
        }
        Ok(Self {
            cancel: cancel.clone(),
            lease: Some(lease),
        })
    }

    pub fn lease(&self) -> Result<ActionLease, String> {
        self.lease.ok_or_else(|| "动作票据已提交".to_owned())
    }

    fn settle_inner(
        &mut self,
        outcome: ActionOutcome,
        preserve_existing_terminal: bool,
        observation: Option<crate::desktop::coordinator::ObservationSnapshot>,
    ) -> Result<(), String> {
        let lease = self.lease.ok_or_else(|| "动作票据已提交".to_owned())?;
        if self.cancel.gate().terminal_receipt(lease.ticket()).is_some() {
            self.lease = None;
            return if preserve_existing_terminal {
                Ok(())
            } else {
                Err("动作已形成终态，不能重复提交结果".into())
            };
        }
        let result = match outcome {
            ActionOutcome::Succeeded => {
                self.cancel
                    .gate()
                    .complete_with_observation(lease, outcome, observation, || Ok(()))
            }
            ActionOutcome::Failed => {
                let permit = match self.cancel.lease_is_current(lease) {
                    Ok(permit) => permit,
                    Err(error) => {
                        if self.cancel.gate().terminal_receipt(lease.ticket()).is_some() {
                            self.lease = None;
                            return if preserve_existing_terminal {
                                Ok(())
                            } else {
                                Err("动作已形成终态，不能提交失败结果".into())
                            };
                        }
                        return Err(error);
                    }
                };
                if !permit {
                    if self.cancel.gate().terminal_receipt(lease.ticket()).is_some() {
                        self.lease = None;
                        return if preserve_existing_terminal {
                            Ok(())
                        } else {
                            Err("动作已形成终态，不能提交失败结果".into())
                        };
                    }
                    return Err("动作票据已失效".into());
                }
                self.cancel.abort_lease(lease)
            }
            ActionOutcome::Unknown => self.cancel.finish_action(lease, outcome),
            ActionOutcome::Unsubmitted => {
                return Err("动作结果不能保持未提交".into());
            }
        };
        if let Err(error) = result {
            if self.cancel.gate().terminal_receipt(lease.ticket()).is_some() {
                self.lease = None;
                return if preserve_existing_terminal { Ok(()) } else { Err(error) };
            }
            return Err(error);
        }
        self.lease = None;
        Ok(())
    }

    fn settle(&mut self, outcome: ActionOutcome) -> Result<(), String> {
        self.settle_inner(outcome, false, None)
    }

    pub fn finish(&mut self, outcome: ActionOutcome) -> Result<(), String> {
        self.settle(outcome)
    }

    // Workflows settle only after all their error paths have converged. Stop,
    // correction or an unresolved native dispatch may already have produced
    // the one allowed terminal receipt; that receipt is authoritative and
    // must be preserved instead of overwritten by the workflow's summary.
    pub fn finish_preserving_terminal(
        &mut self,
        outcome: ActionOutcome,
        observation: Option<crate::desktop::coordinator::ObservationSnapshot>,
    ) -> Result<(), String> {
        self.settle_inner(outcome, true, observation)
    }
}

impl Drop for ActionGuard {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = self.cancel.abort_lease(lease);
        }
    }
}

fn run_inner<D: Desktop>(
    desktop: &mut D,
    plan: Plan,
    cancel: &Cancel,
    mut tell: impl FnMut(Notice),
) -> Result<String, String> {
    let total = plan.0.len();
    let mut presses = 0;
    let mut submitted = 0usize;
    let mut verified_steps = 0usize;
    let mut filled = None;
    for (i, step) in plan.0.iter().enumerate() {
        cancel.check()?;
        let started = Instant::now();
        let caption = format!("{}/{}  {}", i + 1, total, step.describe());
        tell(Notice::Progress(caption.clone()));
        match step.op {
            Op::Assist | Op::Shortcut => return Err("请通过交互式执行器运行此操作".into()),
            Op::Digest => return Err("请通过交互式执行器运行此操作".into()),
            Op::Document | Op::Folder | Op::Web => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                let result = desktop.resource(step, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                if step.op == Op::Document {
                    verified_steps += 1;
                    tell(Notice::Verified(result.clone()));
                } else {
                    submitted += 1;
                    tell(Notice::Progress(result.clone()));
                }
                if total == 1 {
                    return Ok(result);
                }
                continue;
            }
            Op::Baidu => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                let query = step.text.as_deref().expect("validated Baidu request");
                desktop.baidu(&step.label, query, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                tell(Notice::Progress("浏览器已接收百度页面请求".into()));
                return Ok(if query.is_empty() {
                    "已向浏览器发送百度首页请求 · 可以继续说「百度搜索」和关键词".into()
                } else {
                    "已向浏览器提交百度搜索".into()
                });
            }
            Op::Scroll => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                let lines = step.label.parse::<i32>().map_err(|_| "滚动行数无效".to_string())?;
                desktop.scroll(lines, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                submitted += 1;
                tell(Notice::Progress(format!("{caption} · 已提交滚动")));
                continue;
            }
            Op::Switch | Op::Open => {
                let lease = cancel
                    .change(i, i | IN_FLIGHT)?
                    .expect("entering an action slot returns a lease");
                let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
                desktop.switch(&step.label, step.op == Op::Open, cancel, lease)?;
                cleanup.finish(ActionOutcome::Succeeded)?;
                submitted += 1;
                tell(Notice::Progress(format!("{caption} · 已切换前台应用")));
                continue;
            }
            Op::Mark => {
                let frame = desktop.mark(&step.label, cancel)?;
                cancel.change(i, i + 1)?;
                tell(Notice::Located(frame, caption));
                continue;
            }
            _ => {}
        }
        let timeout = if step.op == Op::Wait {
            Duration::from_secs(12)
        } else if i > 0 {
            Duration::from_secs(3)
        } else {
            Duration::ZERO
        };
        let (target, frame) = observe(desktop, step, cancel, timeout, false)?;
        if !step.modifies() {
            cancel.change(i, i + 1)?;
            verified_steps += 1;
            tell(Notice::Located(frame, caption));
            continue;
        }
        if let Some(wanted) = step.wanted() {
            if desktop.checked(&target) == Some(wanted) {
                cancel.change(i, i + 1)?;
                verified_steps += 1;
                tell(Notice::Verified(format!("{caption} · 已是目标状态")));
                continue;
            }
            // An unknown state no longer stops the plan: the desktop layer
            // either writes the wanted value idempotently (Chromium web AX
            // hides AXValue but accepts writes) or refuses outright — it
            // never blind-toggles.
        }
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + CONFIRM;
        let preview = match &step.text {
            Some(text) => format!("{caption} · 将字段内容设为「{text}」"),
            None => caption.clone(),
        };
        let observed_ms = started.elapsed().as_millis();
        tell(Notice::Confirm(frame, preview, tx, deadline));
        await_permission(rx, deadline, cancel)?;
        let lease = cancel
            .change(i, i | IN_FLIGHT)?
            .expect("entering an action slot returns a lease");
        let cleanup = ActionCleanup::new(cancel, lease, i | IN_FLIGHT);
        if let Some(text) = &step.text {
            let approved = Instant::now();
            desktop.fill(step, text, target, cancel, lease)?;
            let filled_ms = approved.elapsed().as_millis();
            cleanup.finish(ActionOutcome::Succeeded)?;
            verified_steps += 1;
            filled = Some((step.label.clone(), text.chars().count()));
            tell(Notice::Verified(format!(
                "{caption} · 已读回字段 · 定位 {observed_ms} ms · 执行 {filled_ms} ms · 确认后核验 {} ms",
                approved.elapsed().as_millis() - filled_ms
            )));
        } else if step.wanted().is_some() {
            let was_known = desktop.checked(&target).is_some();
            desktop.press(step, target, cancel, lease)?;
            match observe(desktop, step, cancel, Duration::from_secs(2), true) {
                Ok(_) => {
                    cleanup.finish(ActionOutcome::Succeeded)?;
                    verified_steps += 1;
                    tell(Notice::Verified(format!("{caption} · 状态已核实")));
                }
                Err(e) => {
                    if was_known {
                        return Err(e);
                    }
                    // The app never exposed the checkbox state, so the
                    // post-write lookup can never confirm it. The action was
                    // committed once — report honestly instead of looping.
                    cleanup.finish(ActionOutcome::Unknown)?;
                    submitted += 1;
                    tell(Notice::Progress(format!(
                        "{caption} · 已提交（应用未暴露复选框状态，无法核实）"
                    )));
                }
            }
        } else {
            let pressed = Instant::now();
            desktop.press(step, target, cancel, lease)?;
            let press_ms = pressed.elapsed().as_millis();
            cleanup.finish(ActionOutcome::Succeeded)?;
            presses += 1;
            submitted += 1;
            tell(Notice::Progress(format!(
                "{caption} · 已提交按键 · 定位 {observed_ms} ms · 执行 {press_ms} ms"
            )));
        }
    }
    cancel.check()?;
    Ok(if let Some((label, chars)) = filled {
        if total == 1 {
            format!(
                "已向「{label}」写入并精确读回 {chars} 字，AXValue 与预期完整一致；无需再次 ui_inspect 或 screen_read。"
            )
        } else if submitted > 0 {
            format!(
                "已处理 {total} 步 · {verified_steps} 步已核实 · {submitted} 步仅确认提交，结果尚未独立核验；已向「{label}」写入并精确读回 {chars} 字，AXValue 与预期完整一致"
            )
        } else {
            format!(
                "已核实 {total} 步；已向「{label}」写入并精确读回 {chars} 字，AXValue 与预期完整一致；无需再次 ui_inspect 或 screen_read。"
            )
        }
    } else if submitted > 0 {
        format!(
            "已处理 {total} 步 · {verified_steps} 步已核实 · {submitted} 步仅确认提交，结果尚未独立核验{}",
            if presses > 0 {
                format!(" · {presses} 次按钮操作仅确认提交")
            } else {
                String::new()
            }
        )
    } else {
        format!("已核实 {total} 步")
    })
}
