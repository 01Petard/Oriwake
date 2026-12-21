// SSE framing is independent of HTTP chunk boundaries and UTF-8 boundaries.
#[derive(Default)]
pub struct Events {
    pending: Vec<u8>,
    data: String,
    pub done: bool,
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
        if data.trim() == "[DONE]" {
            self.done = true;
        } else {
            output.push(serde_json::from_str(&data).map_err(|_| "无法解析流式响应")?);
        }
        Ok(())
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
    }
    #[test]
    fn malformed_or_oversized_data_fails() {
        assert!(Events::default().feed(b"data: invalid\n\n").is_err());
        assert!(Events::default().feed(&vec![b'x'; 1_000_001]).is_err());
    }
}
