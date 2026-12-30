// [INPUT]: 步数上限和已核实资料。
// [OUTPUT]: 汇总未完成任务的可用结果。
// [POS]: 由 harness/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(super) fn wrap_up(
    brain: &mut impl Brain,
    tools: &impl Tools,
    goal: &str,
    cancel: &Cancel,
    inbox: &mut dyn FnMut() -> Option<String>,
    log: &mut dyn FnMut(&str, &str),
    messages: &[Value],
    research_material: &str,
    research_queries: &[String],
) -> Result<TaskAnswer, String> {
    let scope = cancel.scoped();
    if inbox().is_some() {
        return finish_error_or_preserve(
            "已收到新的补充，但本轮执行预算耗尽，请重新提交剩余目标",
            research_material,
            research_queries,
            None,
            tools.needs_verification(),
        );
    }
    let notes = wrap_notes(messages);
    log("智能体 · 提醒", "步数用尽，整理已有结果");
    let wrapped = brain.wrap_up_scoped(goal, &notes, &scope);
    match wrapped {
        Ok(text) if !text.trim().is_empty() && scope.try_finish() => {
            if partial_result_material(research_material, research_queries).is_some() {
                // The wrap-up is still useful, but the verified source must
                // survive even if the model omits it from its summary.
                match finish_partial_or_error(
                    &format!("任务在 {MAX_STEPS} 步内未完成桌面部分"),
                    research_material,
                    research_queries,
                    None,
                    false,
                ) {
                    Ok(context) => Ok(TaskAnswer {
                        source: None,
                        outcome: TaskOutcome::Partial,
                        text: format!("{}\n\n{}", text.trim(), context.text),
                    }),
                    Err(_) => Ok(TaskAnswer {
                        source: None,
                        outcome: TaskOutcome::Partial,
                        text: text.trim().to_owned(),
                    }),
                }
            } else {
                Ok(TaskAnswer {
                    source: None,
                    outcome: TaskOutcome::Partial,
                    text: text.trim().to_owned(),
                })
            }
        }
        _ => finish_partial_or_error(
            &format!("任务在 {MAX_STEPS} 步内仍未完成，已停止；请缩小范围、指定网站或分步再试"),
            research_material,
            research_queries,
            None,
            false,
        ),
    }
}
