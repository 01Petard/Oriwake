// [INPUT]: BlockState与下一轮工具请求。
// [OUTPUT]: 执行一次受限恢复或返回阻塞原因。
// [POS]: 由 harness/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// 每个阻塞状态只允许一次指定恢复。成功后由主循环重新请求模型。
pub(super) fn recover(
    mut state: BlockState,
    turn: Turn,
    goal: &str,
    scoped_lookup: bool,
    tools: &mut impl Tools,
    scope: &Cancel,
    cancel: &Cancel,
    messages: &mut Vec<Value>,
    log: &mut dyn FnMut(&str, &str),
) -> Result<Option<BlockState>, String> {
    if state.code == CapabilityBlock::WriteProtection {
        return Ok(Some(state));
    }
    if state.code == CapabilityBlock::Window && !state.window_recovery_attempted {
        if turn.calls.len() == 1 && window_recovery_tool(&turn.calls[0].name) {
            let recovery = &turn.calls[0];
            log(
                "智能体 · 恢复",
                &format!("window_not_ready · 只读核验一次（{}）", recovery.name),
            );
            let call = turn.calls[0].clone();
            messages.push(json!({
                "role": "assistant",
                "tool_calls": [{
                    "id": call.id,
                    "type": "function",
                    "function": {"name": call.name, "arguments": call.args.to_string()}
                }]
            }));
            let outcome = tools.call(&call.name, &call.args, scope);
            cancel.check()?;
            if matches!(&outcome, Ok(text) if write_protection_error(text))
                || matches!(&outcome, Err(error) if write_protection_error(error))
            {
                return Err(WRITE_PROTECTION_BLOCK.into());
            }
            state.window_recovery_attempted = true;
            match outcome {
                Ok(text) if !text.starts_with("工具执行失败") && capability_block(&text).is_none() => {
                    log("智能体 · 恢复", "只读核验成功，继续原任务");
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": text
                    }));
                    return Ok(None);
                }
                Ok(text) => {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": text
                    }));
                    return Ok(Some(state));
                }
                Err(error) => {
                    if let Some(code) = capability_block(&error) {
                        state.code = code;
                        state.reason = error.lines().next().unwrap_or(&error).trim().to_owned();
                    }
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": format!("工具执行失败：{error}")
                    }));
                    return Ok(Some(state));
                }
            }
        }
    }
    if state.code == CapabilityBlock::ObservationIncomplete && !state.observation_visual_recovery_attempted {
        let mut recovery_index = None;
        for (index, candidate) in turn.calls.iter().enumerate() {
            if observation_visual_recovery_tool(&candidate.name, &candidate.args) == Some(true) {
                recovery_index = Some(index);
                break;
            }
        }
        if let Some(index) = recovery_index {
            let call = turn.calls[index].clone();
            log("智能体 · 恢复", "observation_incomplete · 视觉恢复一次（screen_task）");
            let calls: Vec<Value> = turn
                .calls
                .iter()
                .map(|item| {
                    json!({
                        "id": item.id,
                        "type": "function",
                        "function": {"name": item.name, "arguments": item.args.to_string()}
                    })
                })
                .collect();
            let mut assistant = json!({"role": "assistant", "tool_calls": calls});
            if !turn.content.is_empty() {
                assistant["content"] = json!(turn.content);
            }
            if let Some(reasoning) = turn.continuation {
                assistant["reasoning_content"] = json!(reasoning);
            }
            messages.push(assistant);
            state.observation_visual_recovery_attempted = true;
            let outcome = tools.call(&call.name, &call.args, scope);
            cancel.check()?;
            if matches!(&outcome, Ok(text) if write_protection_error(text))
                || matches!(&outcome, Err(error) if write_protection_error(error))
            {
                return Err(WRITE_PROTECTION_BLOCK.into());
            }
            for (other_index, other) in turn.calls.iter().enumerate() {
                if other_index == index {
                    continue;
                }
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": other.id,
                    "content": "未执行：观察不完整时只允许一次受护栏约束的 screen_task 视觉恢复。"
                }));
            }
            match outcome {
                Ok(text) if !text.starts_with("工具执行失败") && capability_block(&text).is_none() => {
                    log("智能体 · 恢复", "视觉恢复成功，继续原任务");
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": text
                    }));
                    return Ok(None);
                }
                Ok(text) => {
                    if let Some(code) = capability_block(&text) {
                        state.code = code;
                        state.reason = text.lines().next().unwrap_or(&text).trim().to_owned();
                    }
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": text
                    }));
                    return Ok(Some(state));
                }
                Err(error) => {
                    if let Some(code) = capability_block(&error) {
                        state.code = code;
                        state.reason = error.lines().next().unwrap_or(&error).trim().to_owned();
                    }
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": format!("工具执行失败：{error}")
                    }));
                    return Ok(Some(state));
                }
            }
        } else {
            // A non-visual or malformed screen_task is not a valid
            // sparse-AX recovery. Close immediately instead of asking
            // the model for another attempt behind the one-shot guard.
            return Ok(Some(state));
        }
    }
    if state.code == CapabilityBlock::AppResolution && guess_violation(goal, &turn.calls) {
        log("智能体 · 阻塞", "app_resolution · 禁止猜测相似应用（立即收口）");
        return Ok(Some(state));
    }
    let fallback = (!scoped_lookup
        && state.code != CapabilityBlock::ScreenLocked
        && state.code != CapabilityBlock::Window
        && state.code != CapabilityBlock::ObservationIncomplete
        && state.code != CapabilityBlock::WriteProtection)
        .then(|| {
            turn.calls
                .iter()
                .find(|call| matches!(call.name.as_str(), "web_search" | "read_page"))
        })
        .flatten();
    if let Some(call) = fallback {
        if state.background_attempted {
            return Ok(Some(state));
        }
        let calls: Vec<Value> = turn
            .calls
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "type": "function",
                    "function": {"name": c.name, "arguments": c.args.to_string()}
                })
            })
            .collect();
        let mut assistant = json!({"role":"assistant","tool_calls":calls});
        if !turn.content.is_empty() {
            assistant["content"] = json!(turn.content);
        }
        if let Some(reasoning) = turn.continuation {
            assistant["reasoning_content"] = json!(reasoning);
        }
        messages.push(assistant);
        let label = call.args["query"]
            .as_str()
            .or_else(|| call.args["url"].as_str())
            .unwrap_or("后台资料")
            .to_owned();
        let outcome = if call.name == "web_search" {
            crate::services::research::validate_query(call.args["query"].as_str().unwrap_or(""))
                .and_then(|()| tools.call(&call.name, &call.args, scope))
        } else {
            tools.call(&call.name, &call.args, scope)
        };
        cancel.check()?;
        if matches!(&outcome, Ok(text) if write_protection_error(text))
            || matches!(&outcome, Err(error) if write_protection_error(error))
        {
            return Err(WRITE_PROTECTION_BLOCK.into());
        }
        for other in &turn.calls {
            if other.id == call.id {
                continue;
            }
            messages.push(json!({
                "role": "tool",
                "tool_call_id": other.id,
                "content": "未执行：桌面能力已阻塞，只允许一次后台资料降级。"
            }));
        }
        messages.push(json!({
            "role": "tool",
            "tool_call_id": call.id,
            "content": match &outcome {
                Ok(text) => text.clone(),
                Err(e) => format!("工具执行失败：{e}"),
            }
        }));
        state.background_attempted = true;
        if let Ok(result) = outcome {
            state.background_result = Some((label, call.name.clone(), result));
        }
        return Ok(Some(state));
    }
    // This includes finish, empty-call prose and any further desktop
    // call. Close immediately instead of spending the remaining
    // step budget asking the model to guess an alternative.
    Ok(Some(state))
}
