// SSE framing is independent of HTTP chunk boundaries and UTF-8 boundaries.
#[derive(Default)]
pub struct Events {
    pending: Vec<u8>,
    data: String,
    pub done: bool,
    emitted: u64,
}
impl Events {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<serde_json::Value>, String> {
        let mut output = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                self.line(&mut output)?;
            } else {
                if self.pending.len() >= 1_000_000 {
                    return Err("流式响应单行过大".into());
                }
                self.pending.push(byte);
            }
        }
        Ok(output)
    }
    fn line(&mut self, output: &mut Vec<serde_json::Value>) -> Result<(), String> {
        let bytes = std::mem::take(&mut self.pending);
        let line = std::str::from_utf8(&bytes).map_err(|_| "流式响应编码无效")?;
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            self.emit(output)?;
        } else if let Some(data) = line.strip_prefix("data:") {
            if self.data.len() + data.len() > 1_000_000 {
                return Err("流式响应事件过大".into());
            }
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(data.strip_prefix(' ').unwrap_or(data));
        }
        Ok(())
    }
    fn emit(&mut self, output: &mut Vec<serde_json::Value>) -> Result<(), String> {
        let data = std::mem::take(&mut self.data);
        if self.done || data.is_empty() {
            return Ok(());
        }
        self.emitted = self.emitted.saturating_add(1);
        if data.trim() == "[DONE]" {
            self.done = true;
        } else {
            output.push(serde_json::from_str(&data).map_err(|_| "无法解析流式响应")?);
        }
        Ok(())
    }
    pub fn emitted(&self) -> u64 {
        self.emitted
    }
    pub fn finish(&mut self) -> Result<Vec<serde_json::Value>, String> {
        let mut output = Vec::new();
        if !self.pending.is_empty() {
            self.line(&mut output)?;
        }
        self.emit(&mut output)?;
        Ok(output)
    }
}

// Streaming counters for latency diagnosis. This deliberately stores counts
// and timings only; prompts, replies, reasoning, tool names and arguments must
// never enter the performance log through this type.
#[derive(Default, Debug, Clone)]
pub struct DecisionStats {
    pub http_chunks: u64,
    pub sse_events: u64,
    pub content_events: u64,
    pub reasoning_events: u64,
    pub tool_call_events: u64,
    pub tool_argument_bytes: u64,
    pub first_delta_ms: Option<u64>,
    pub last_delta_ms: Option<u64>,
    pub finish_reason_ms: Option<u64>,
    pub max_gap_ms: u64,
    last_nonempty_ms: Option<u64>,
}

impl DecisionStats {
    pub fn observe_event(&mut self, event: &serde_json::Value, elapsed_ms: u64) {
        self.sse_events = self.sse_events.saturating_add(1);
        let Some(choice) = event["choices"].as_array().and_then(|c| c.first()) else {
            return;
        };
        let delta = &choice["delta"];
        let mut nonempty = false;
        for (field, counter) in [
            ("content", &mut self.content_events),
            ("reasoning_content", &mut self.reasoning_events),
        ] {
            if delta[field].as_str().is_some_and(|s| !s.is_empty()) {
                *counter = counter.saturating_add(1);
                nonempty = true;
            }
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            let mut tool_event = false;
            for call in calls {
                let function = &call["function"];
                if call["id"].as_str().is_some_and(|s| !s.is_empty())
                    || function["name"].as_str().is_some_and(|s| !s.is_empty())
                    || function["arguments"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
                {
                    tool_event = true;
                }
                if let Some(arguments) = function["arguments"].as_str() {
                    self.tool_argument_bytes = self
                        .tool_argument_bytes
                        .saturating_add(arguments.len() as u64);
                }
            }
            if tool_event {
                self.tool_call_events = self.tool_call_events.saturating_add(1);
                nonempty = true;
            }
        }
        if nonempty {
            if self.first_delta_ms.is_none() {
                self.first_delta_ms = Some(elapsed_ms);
            }
            if let Some(previous) = self.last_nonempty_ms {
                self.max_gap_ms = self.max_gap_ms.max(elapsed_ms.saturating_sub(previous));
            }
            self.last_nonempty_ms = Some(elapsed_ms);
            self.last_delta_ms = Some(elapsed_ms);
        }
        if choice["finish_reason"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            self.finish_reason_ms = Some(elapsed_ms);
        }
    }

    pub fn set_event_count(&mut self, count: u64) {
        self.sse_events = count;
    }

    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        json!({
            "http_chunks": self.http_chunks,
            "sse_events": self.sse_events,
            "content_events": self.content_events,
            "reasoning_events": self.reasoning_events,
            "tool_call_events": self.tool_call_events,
            "tool_argument_bytes": self.tool_argument_bytes,
            "first_delta_ms": self.first_delta_ms,
            "last_delta_ms": self.last_delta_ms,
            "finish_reason_ms": self.finish_reason_ms,
            "max_gap_ms": self.max_gap_ms,
        })
    }
}

// Accumulate an OpenAI-style decision stream. No partial tool arguments are
// exposed to the executor, even when they happen to form valid JSON early.
#[derive(Default)]
pub struct DecisionStream {
    content: String,
    reasoning: String,
    calls: std::collections::BTreeMap<u64, ToolDelta>,
    finish: Option<String>,
    bytes: usize,
}
#[derive(Default)]
struct ToolDelta {
    id: String,
    name: String,
    args: String,
}
impl DecisionStream {
    pub fn completed(&self) -> bool {
        self.finish.is_some()
    }
    pub fn feed(&mut self, event: &serde_json::Value) -> Result<bool, String> {
        if event.get("error").is_some() {
            return Err("模型返回流式错误".into());
        }
        let Some(choice) = event["choices"].as_array().and_then(|c| c.first()) else {
            return Ok(false);
        };
        let delta = &choice["delta"];
        let mut emitted = false;
        let mut append = |to: &mut String, value: &serde_json::Value| -> Result<(), String> {
            if let Some(fragment) = value.as_str().filter(|s| !s.is_empty()) {
                if self.finish.is_some() {
                    return Err("模型在结束后继续输出动作".into());
                }
                self.bytes = self.bytes.saturating_add(fragment.len());
                if self.bytes > 1_000_000 {
                    return Err("模型动作流过大".into());
                }
                to.push_str(fragment);
                emitted = true;
            }
            Ok(())
        };
        append(&mut self.content, &delta["content"])?;
        append(&mut self.reasoning, &delta["reasoning_content"])?;
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                let index = call["index"]
                    .as_u64()
                    .filter(|i| *i < 32)
                    .ok_or("动作流中的工具序号无效")?;
                let slot = self.calls.entry(index).or_default();
                append(&mut slot.id, &call["id"])?;
                append(&mut slot.name, &call["function"]["name"])?;
                append(&mut slot.args, &call["function"]["arguments"])?;
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            if !matches!(reason, "stop" | "tool_calls") {
                return Err("模型动作流未完整结束".into());
            }
            self.finish = Some(reason.to_owned());
        }
        Ok(emitted)
    }
    pub fn finish(self) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let reason = self.finish.ok_or("模型动作流提前结束，未提交任何动作")?;
        let mut calls = Vec::new();
        for (index, call) in self.calls {
            if call.name.trim().is_empty() {
                return Err("模型未完整生成工具名称".into());
            }
            // Validate the complete payload before making it available.
            let args: serde_json::Value =
                serde_json::from_str(&call.args).map_err(|_| "模型未完整生成工具参数")?;
            if !args.is_object() {
                return Err("模型工具参数必须是 JSON 对象".into());
            }
            calls.push(json!({"id":if call.id.is_empty() {format!("call_{index}")} else {call.id}, "type":"function", "function":{"name":call.name,"arguments":call.args}}));
        }
        if reason == "tool_calls" && calls.is_empty() {
            return Err("模型没有返回完整工具调用".into());
        }
        Ok(
            json!({"message":{"content":self.content,"reasoning_content":self.reasoning,"tool_calls":calls},"finish_reason":reason}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_byte_can_be_a_transport_chunk() {
        let wire = ": heartbeat\r\ndata: {\"text\":\"你好\"}\r\n\r\ndata: [DONE]\r\n\r\n";
        for width in 1..=wire.len() {
            let mut events = Events::default();
            let mut result = Vec::new();
            for chunk in wire.as_bytes().chunks(width) {
                result.extend(events.feed(chunk).unwrap());
            }
            result.extend(events.finish().unwrap());
            assert_eq!(result, vec![serde_json::json!({"text":"你好"})]);
            assert!(events.done);
            assert_eq!(events.emitted(), 2);
        }
    }
    #[test]
    fn multiline_and_unterminated_final_event() {
        let mut events = Events::default();
        assert!(
            events
                .feed(b"event: message\ndata: {\ndata: \"text\": 1}")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            events.finish().unwrap(),
            vec![serde_json::json!({"text":1})]
        );
        assert!(!events.done);
        assert_eq!(events.emitted(), 1);
    }

    #[test]
    fn decision_stats_are_counts_and_timings_without_payload_text() {
        use serde_json::json;
        let mut stats = DecisionStats::default();
        stats.observe_event(
            &json!({"choices":[{"delta":{"content":"UNIQUE_CONTENT_MARKER"}}]}),
            100,
        );
        stats.observe_event(
            &json!({"choices":[{"delta":{"reasoning_content":"UNIQUE_REASONING_MARKER"}}]}),
            140,
        );
        stats.observe_event(
            &json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"UNIQUE_CALL_MARKER","function":{"name":"UNIQUE_TOOL_MARKER","arguments":"{\"secret\":\"UNIQUE_ARGUMENT_MARKER\"}"}}]}}]}),
            190,
        );
        stats.observe_event(
            &json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            250,
        );
        stats.set_event_count(5);
        let serialized = stats.to_json().to_string();
        assert!(serialized.contains("\"sse_events\":5"));
        assert!(serialized.contains("\"tool_argument_bytes\":35"));
        assert!(serialized.contains("\"max_gap_ms\":50"));
        for marker in [
            "UNIQUE_CONTENT_MARKER",
            "UNIQUE_REASONING_MARKER",
            "UNIQUE_CALL_MARKER",
            "UNIQUE_TOOL_MARKER",
            "UNIQUE_ARGUMENT_MARKER",
        ] {
            assert!(!serialized.contains(marker));
        }
    }
    #[test]
    fn malformed_or_oversized_data_fails() {
        assert!(Events::default().feed(b"data: invalid\n\n").is_err());
        assert!(Events::default().feed(&vec![b'x'; 1_000_001]).is_err());
    }
}
