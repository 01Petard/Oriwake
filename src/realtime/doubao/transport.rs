// [INPUT]: rustls与TCP连接。
// [OUTPUT]: 完成WebSocket握手及帧收发。
// [POS]: 由 realtime/doubao.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- WebSocket over TLS ----

pub(super) struct Ws {
    tls: StreamOwned<ClientConnection, TcpStream>,
    buf: Vec<u8>,
    fragment_op: u8,
    fragments: Vec<u8>,
}

pub(super) fn connect(api_key: &str) -> Result<Ws, String> {
    let addr = (ENDPOINT_HOST, 443)
        .to_socket_addrs()
        .map_err(|e| format!("无法解析豆包服务地址: {e}"))?
        .next()
        .ok_or("无法解析豆包服务地址")?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(6))
        .map_err(|e| format!("无法连接豆包服务（请检查网络）: {e}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(8)));
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(ENDPOINT_HOST).map_err(|_| "服务域名无效")?;
    let conn = ClientConnection::new(Arc::new(config), name).map_err(|e| format!("TLS 初始化失败: {e}"))?;
    let mut tls = StreamOwned::new(conn, stream);
    while tls.conn.is_handshaking() {
        tls.conn
            .complete_io(&mut tls.sock)
            .map_err(|e| format!("TLS 握手失败: {e}"))?;
    }
    let key = STANDARD.encode(rand_bytes::<16>());
    let request = format!(
        "GET {ENDPOINT_PATH} HTTP/1.1\r\nHost: {ENDPOINT_HOST}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nX-Api-Key: {api_key}\r\n\r\n"
    );
    tls.write_all(request.as_bytes())
        .map_err(|e| format!("握手发送失败: {e}"))?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 32 * 1024 {
            return Err("握手响应过长".into());
        }
        match tls.read(&mut byte) {
            Ok(0) => return Err("握手时连接被关闭".into()),
            Ok(_) => head.push(byte[0]),
            Err(e) if is_timeout(&e) => return Err("握手超时（请检查网络）".into()),
            Err(e) => return Err(format!("握手读取失败: {e}")),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let status = head.lines().next().unwrap_or("").trim();
    if !status.contains("101") {
        let code = status.split_whitespace().nth(1).unwrap_or("");
        let msg = match code {
            "401" | "403" => {
                "鉴权失败：API Key 无效或未开通「豆包端到端实时语音大模型」，请在控制台核对 Key 与开通状态"
            }
            "404" => "接口地址不可用，请确认已开通 Seeduplex 端到端实时语音大模型",
            "429" => "请求过于频繁（触发限流 QPM/TPM），请稍后再试",
            _ => "豆包服务握手失败",
        };
        return Err(format!("{msg}（HTTP {code}）"));
    }
    let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(4)));
    let _ = tls.sock.set_write_timeout(Some(Duration::from_secs(4)));
    Ok(Ws {
        tls,
        buf: Vec::with_capacity(16 * 1024),
        fragment_op: 0,
        fragments: Vec::new(),
    })
}

fn is_timeout(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

impl Ws {
    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push(0x80 | opcode);
        let len = payload.len();
        if len < 126 {
            out.push(0x80 | len as u8);
        } else if len <= 0xffff {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = rand_bytes::<4>();
        out.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            out.push(b ^ mask[i & 3]);
        }
        self.tls.write_all(&out).map_err(|e| format!("发送失败: {e}"))?;
        self.tls.flush().map_err(|e| format!("发送失败: {e}"))
    }

    pub(super) fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    /// 尝试解析并返回下一个完整文本帧（弹出一条 JSON 事件）；无数据返回 None。
    pub(super) fn poll_text(&mut self) -> Result<Option<String>, String> {
        loop {
            if let Some((opcode, fin, payload)) = self.take_frame()? {
                match opcode {
                    0x1 | 0x2 => {
                        if fin {
                            if opcode == 0x1 {
                                return Ok(Some(String::from_utf8_lossy(&payload).into_owned()));
                            }
                        } else {
                            self.fragment_op = opcode;
                            self.fragments = payload;
                        }
                    }
                    0x0 => {
                        self.fragments.extend_from_slice(&payload);
                        if self.fragments.len() > 8 * 1024 * 1024 {
                            return Err("服务端消息过大".into());
                        }
                        if fin {
                            let op = std::mem::take(&mut self.fragment_op);
                            let body = std::mem::take(&mut self.fragments);
                            if op == 0x1 {
                                return Ok(Some(String::from_utf8_lossy(&body).into_owned()));
                            }
                        }
                    }
                    0x8 => return Err("服务端关闭连接".into()),
                    0x9 => {
                        self.send_frame(0xA, &payload)?;
                    }
                    0xA => {}
                    _ => {}
                }
                continue;
            }
            let mut tmp = [0u8; 8192];
            match self.tls.read(&mut tmp) {
                Ok(0) => return Err("服务端关闭连接".into()),
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(e) if is_timeout(&e) => return Ok(None),
                Err(e) => return Err(format!("接收失败: {e}")),
            }
        }
    }

    fn take_frame(&mut self) -> Result<Option<(u8, bool, Vec<u8>)>, String> {
        let buf = &self.buf;
        if buf.len() < 2 {
            return Ok(None);
        }
        let fin = buf[0] & 0x80 != 0;
        let opcode = buf[0] & 0x0f;
        let masked = buf[1] & 0x80 != 0;
        let len7 = buf[1] & 0x7f;
        let (mut off, len) = match len7 {
            126 => {
                if buf.len() < 4 {
                    return Ok(None);
                }
                (4, u16::from_be_bytes([buf[2], buf[3]]) as usize)
            }
            127 => {
                if buf.len() < 10 {
                    return Ok(None);
                }
                let n = u64::from_be_bytes(buf[2..10].try_into().unwrap());
                if n > 16 * 1024 * 1024 {
                    return Err("服务端帧过大".into());
                }
                (10, n as usize)
            }
            n => (2, n as usize),
        };
        let mask = if masked {
            if buf.len() < off + 4 {
                return Ok(None);
            }
            let m = [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]];
            off += 4;
            Some(m)
        } else {
            None
        };
        if buf.len() < off + len {
            return Ok(None);
        }
        let mut payload = buf[off..off + len].to_vec();
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        self.buf.drain(..off + len);
        Ok(Some((opcode, fin, payload)))
    }
}

// ---- 会话主循环 ----

fn random_seed() -> u32 {
    static COUNTER: AtomicU32 = AtomicU32::new(0x9e37_79b9);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() ^ d.as_secs() as u32);
    COUNTER.fetch_add(0x9e37_79b9, Ordering::Relaxed) ^ t.rotate_left(13) ^ 0xa5a5_5a5a
}

fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut state = random_seed() | 1;
    let mut out = [0u8; N];
    for b in out.iter_mut() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *b = (state & 0xff) as u8;
    }
    out
}

pub(super) fn random_hex(n: usize) -> String {
    let bytes = rand_bytes::<16>();
    let mut out = String::new();
    for b in bytes.iter().cycle().take(n) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(super) fn next_event_id(seq: &mut u64) -> String {
    let id = format!("event_{}", *seq);
    *seq += 1;
    id
}

pub(super) fn send_simple(ws: &mut Ws, ty: &str, seq: &mut u64) -> Result<(), String> {
    let id = next_event_id(seq);
    ws.send_text(&json!({"type": ty, "event_id": id}).to_string())
}

pub(super) fn send_audio_chunk(ws: &mut Ws, pcm: &[u8]) -> Result<(), String> {
    let audio = STANDARD.encode(pcm);
    ws.send_text(&json!({"type": "input_audio_buffer.append", "audio": audio}).to_string())
}
