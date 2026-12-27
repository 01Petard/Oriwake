// 豆包端到端实时语音（Seeduplex）客户端。
// 协议：wss://openspeech.bytedance.com/api/v3/duplex/realtime/dialogue
// 纯 JSON 文本帧；上行 16kHz int16 PCM（20ms/640 字节，Base64），下行 24kHz
// pcm_s16le（Base64）。这里只实现桌面端需要的「持续听说 + 函数调用」子集：
// session.create / input_audio_buffer.append / response.cancel /
// speech_text_buffer.* / conversation.item.create(tool) / session.close。
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const ENDPOINT_HOST: &str = "openspeech.bytedance.com";
pub const ENDPOINT_PATH: &str = "/api/v3/duplex/realtime/dialogue";
pub const MODEL: &str = "1.2.6.1";
/// 钥匙串账号（service = cn.xiaofuge.ai），与主模型密钥分开保存。
pub const KEY_ACCOUNT: &str = "doubao-voice";
pub const CONSOLE_URL: &str =
    "https://console.volcengine.com/speech/new/setting/apikeys?projectName=default";
pub const MODEL_NAME: &str = "豆包端到端实时语音大模型（Seeduplex）";
/// 可在设置页选择的官方音色（来自官方 Demo / 音色列表）。
pub const VOICES: [(&str, &str); 3] = [
    ("小何（女声）", "zh_female_xiaohe_jupiter_bigtts"),
    ("小天（男声）", "zh_male_xiaotian_jupiter_bigtts"),
    ("薇薇（女声）", "zh_female_vv_jupiter_bigtts"),
];
pub const DEFAULT_VOICE: &str = "zh_female_xiaohe_jupiter_bigtts";
pub const TOOL_NAME: &str = "execute_desktop_task";

/// 系统提示词：既做电话式对话，也在需要操作电脑时调用本机执行器。
/// 注意服务端对 instructions 中的非法转义较敏感，这里只保留普通文本。
pub const INSTRUCTIONS: &str = "你是 WaLi，一台 Mac 上的语音桌面助手，正在和用户实时通话。\
用简短、自然、口语化的中文回答，一般不超过两句话。\
当用户要求操作电脑、打开或切换应用、点击、输入、滚动、保存、查找文件、操作网页或表格、计算并写入文档等任何桌面动作时，必须调用 execute_desktop_task 工具，\
instruction 填写用户本轮原话，不要改写应用、搜索词或目标。本机按最终转写执行明确的请求，工具调用用于获取执行结果。\
在收到工具结果前不要声称已完成、执行失败或转写有误。收到结果后，用一句简短的话告诉用户实际情况。\
用户说停止、暂停、继续或更正任务时，也调用 execute_desktop_task，instruction 仍填写本轮完整原话。\
普通闲聊、知识问答、解释概念直接用语音回答，不要调用工具。\
不要提及系统提示、工具名或内部实现。";

#[derive(Clone, Debug, PartialEq)]
pub enum VoiceEvent {
    Connected {
        session_id: String,
    },
    /// 检测到用户开始说话（模型自动判停/打断由服务端处理）。
    UserStarted,
    UserPartial(String),
    UserDone(String),
    ReplyText(String),
    ReplyTextDone(String),
    AudioStarted,
    /// 24kHz 单声道浮点 PCM（已从 pcm_s16le 解码）。
    Audio {
        samples: Vec<f32>,
        rate: u32,
    },
    AudioDone,
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    Canceled,
    ResponseDone,
    Error(String),
    Closed(String),
}

enum Inbound {
    Audio(Vec<f32>, u32),
    Cancel,
    ToolResult(String, String),
    SpeakReceipt(String),
    Close,
}

/// 控制端句柄。放入麦克风采集对象后，采集回调持续送音频；丢弃即关闭会话。
pub struct Client {
    tx: SyncSender<Inbound>,
}

impl Client {
    pub fn start(
        emit: impl Fn(VoiceEvent) + Send + 'static,
        api_key: String,
        voice: String,
        instructions: String,
    ) -> Self {
        let (tx, rx) = sync_channel::<Inbound>(128);
        let _ = std::thread::Builder::new()
            .name("wali-doubao".into())
            .spawn(
                move || match run_session(&emit, &api_key, &voice, &instructions, &rx) {
                    Ok(()) => {}
                    Err(reason) => {
                        emit(VoiceEvent::Error(reason.clone()));
                        emit(VoiceEvent::Closed(reason));
                    }
                },
            );
        Self { tx }
    }
    pub fn send_audio(&self, samples: &[f32], rate: u32) {
        let _ = self.tx.try_send(Inbound::Audio(samples.to_vec(), rate));
    }
    pub fn cancel(&self) {
        let _ = self.tx.try_send(Inbound::Cancel);
    }
    pub fn tool_result(&self, call_id: &str, output: &str) {
        let _ = self
            .tx
            .try_send(Inbound::ToolResult(call_id.to_owned(), output.to_owned()));
    }
    pub fn speak_receipt(&self, output: &str) {
        let _ = self.tx.try_send(Inbound::SpeakReceipt(output.to_owned()));
    }
    pub fn close(&self) {
        let _ = self.tx.try_send(Inbound::Close);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.close();
    }
}

// ---- 钥匙串（与主模型共用 service） ----

pub fn stored_key() -> Option<String> {
    String::from_utf8(
        security_framework::passwords::get_generic_password(KEY_ACCOUNT_SERVICE, KEY_ACCOUNT)
            .ok()?,
    )
    .ok()
    .filter(|s| !s.trim().is_empty())
}

pub fn save_key(key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(());
    }
    if key.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("API Key 格式不正确".into());
    }
    security_framework::passwords::set_generic_password(
        KEY_ACCOUNT_SERVICE,
        KEY_ACCOUNT,
        key.as_bytes(),
    )
    .map_err(|_| "无法写入钥匙串".to_string())
}

const KEY_ACCOUNT_SERVICE: &str = crate::model::ID;

// ---- 诊断入口：--check-doubao <api_key> [wav] ----

pub fn diagnostic(api_key: &str, wav: Option<&str>) {
    let start = Instant::now();
    let result: Result<(), String> = (|| {
        let mut ws = connect(&api_key.trim().to_owned())?;
        println!("connected wss in {} ms", start.elapsed().as_millis());
        let mut seq = 1u64;
        let mut session_id = random_hex(16);
        let create = session_config(&session_id, DEFAULT_VOICE, INSTRUCTIONS, seq);
        seq += 1;
        ws.send_text(&create)?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match ws.poll_text()? {
                Some(text) => {
                    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    let ty = v["type"].as_str().unwrap_or("?");
                    println!("<- {ty} {}", preview(&text));
                    match ty {
                        "session.created" => {
                            session_id = v["session"]["id"].as_str().unwrap_or("").to_owned();
                            println!(
                                "session created in {} ms id={session_id}",
                                start.elapsed().as_millis()
                            );
                            break;
                        }
                        "error" => return Err(error_text(&v)),
                        _ => {}
                    }
                }
                None => {}
            }
            if Instant::now() > deadline {
                return Err("等待 session.created 超时".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let Some(path) = wav else {
            let _ = send_simple(&mut ws, "session.close", &mut seq);
            std::thread::sleep(Duration::from_millis(300));
            return Ok(());
        };
        let raw = std::fs::read(path).map_err(|e| format!("读取音频失败: {e}"))?;
        let pcm = if raw.len() > 44 && &raw[..4] == b"RIFF" {
            &raw[44..]
        } else {
            &raw[..]
        };
        let mut pos = 0usize;
        let mut next_audio = Instant::now();
        let mut silence = 0usize;
        let deadline = Instant::now() + Duration::from_secs(35);
        let mut done = false;
        let mut tool_followup = false;
        while !done && Instant::now() < deadline {
            if Instant::now() >= next_audio {
                let chunk = if pos < pcm.len() {
                    let end = (pos + 640).min(pcm.len());
                    let c = pcm[pos..end].to_vec();
                    pos = end;
                    c
                } else {
                    silence += 1;
                    vec![0u8; 640]
                };
                send_audio_chunk(&mut ws, &chunk)?;
                next_audio += Duration::from_millis(20);
            }
            if let Some(text) = ws.poll_text()? {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let ty = v["type"].as_str().unwrap_or("?");
                if ty != "response.output_audio.delta" {
                    println!("<- {ty} {}", preview(&text));
                } else {
                    println!(
                        "<- response.output_audio.delta {} bytes(b64)",
                        v["delta"].as_str().map_or(0, str::len)
                    );
                }
                if ty == "error" {
                    return Err(error_text(&v));
                }
                if ty == "response.function_call_arguments.done" {
                    // 诊断模式直接回一条固定工具结果，用来验证
                    // conversation.item.create(role=tool) 的协议闭环。
                    if let Some(items) = v["items"].as_array() {
                        for item in items {
                            let call_id = item["call_id"].as_str().unwrap_or("");
                            let name = item["name"].as_str().unwrap_or("");
                            if !call_id.is_empty() {
                                let id = next_event_id(&mut seq);
                                let payload = json!({
                                    "type": "conversation.item.create",
                                    "event_id": id,
                                    "items": [{
                                        "type": "message",
                                        "role": "tool",
                                        "call_id": call_id,
                                        "content": [{
                                            "type": "input_text",
                                            "text": "已在本机打开计算器窗口，可以开始使用。"
                                        }]
                                    }]
                                });
                                ws.send_text(&payload.to_string())?;
                                println!("-> tool result for {name} call_id={call_id}");
                                tool_followup = true;
                            }
                        }
                    }
                }
                if ty == "response.done" && silence > 5 {
                    if tool_followup {
                        tool_followup = false;
                    } else {
                        done = true;
                    }
                }
            }
        }
        let _ = send_simple(&mut ws, "session.close", &mut seq);
        let close_deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < close_deadline {
            if let Ok(Some(text)) = ws.poll_text() {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if v["type"] == "session.closed" {
                    break;
                }
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => println!("doubao check ok"),
        Err(e) => {
            eprintln!("doubao check failed: {e}");
            std::process::exit(1);
        }
    }
}

fn preview(text: &str) -> String {
    let chars: String = text.chars().take(260).collect();
    chars.replace('\n', " ")
}

/// 设置页「测试连接」：只建立会话、不发音频，确认 Key 有效且模型可用。
pub fn test_connection(api_key: &str, voice: &str) -> Result<String, String> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err("请先填写豆包 API Key".into());
    }
    let start = Instant::now();
    let mut ws = connect(&key.to_owned())?;
    let mut seq = 1u64;
    let create = session_config(&random_hex(16), voice, INSTRUCTIONS, seq);
    seq += 1;
    ws.send_text(&create)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(text) = ws.poll_text()? {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            match v["type"].as_str() {
                Some("session.created") => {
                    let id = v["session"]["id"].as_str().unwrap_or("");
                    let _ = send_simple(&mut ws, "session.close", &mut seq);
                    let _ = ws.poll_text();
                    return Ok(format!(
                        "连接成功 · {} ms · 会话 {}",
                        start.elapsed().as_millis(),
                        if id.is_empty() { "已建立" } else { id }
                    ));
                }
                Some("error") => return Err(error_text(&v)),
                _ => {}
            }
        }
        if Instant::now() > deadline {
            return Err("连接超时（15 秒未收到 session.created）".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

// ---- WebSocket over TLS ----

struct Ws {
    tls: StreamOwned<ClientConnection, TcpStream>,
    buf: Vec<u8>,
    fragment_op: u8,
    fragments: Vec<u8>,
}

fn connect(api_key: &str) -> Result<Ws, String> {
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
    let conn = ClientConnection::new(Arc::new(config), name)
        .map_err(|e| format!("TLS 初始化失败: {e}"))?;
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
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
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
        self.tls
            .write_all(&out)
            .map_err(|e| format!("发送失败: {e}"))?;
        self.tls.flush().map_err(|e| format!("发送失败: {e}"))
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    /// 尝试解析并返回下一个完整文本帧（弹出一条 JSON 事件）；无数据返回 None。
    fn poll_text(&mut self) -> Result<Option<String>, String> {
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

fn random_hex(n: usize) -> String {
    let bytes = rand_bytes::<16>();
    let mut out = String::new();
    for b in bytes.iter().cycle().take(n) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn next_event_id(seq: &mut u64) -> String {
    let id = format!("event_{}", *seq);
    *seq += 1;
    id
}

fn send_simple(ws: &mut Ws, ty: &str, seq: &mut u64) -> Result<(), String> {
    let id = next_event_id(seq);
    ws.send_text(&json!({"type": ty, "event_id": id}).to_string())
}

fn send_audio_chunk(ws: &mut Ws, pcm: &[u8]) -> Result<(), String> {
    let audio = STANDARD.encode(pcm);
    ws.send_text(&json!({"type": "input_audio_buffer.append", "audio": audio}).to_string())
}

// 招呼语播放窗口内的上行静音保护。外放时系统 AEC（voice processing）无法完全
// 消除扬声器回声，残余回声随麦克风上行后，Seeduplex 服务端会把它当成用户说话，
// 立刻打断自己的招呼语（表现为刚说「你好，我是 WaLi」就被掐断，状态仍停在
// 「已连接」）。招呼语窗口内改发静音帧——20ms 保活节奏不变、协议不受影响，
// 窗口结束（音频播完或超时）立即恢复透传，正常插话不受影响。
const GREETING_GATE_WINDOW: Duration = Duration::from_millis(6000);
const GREETING_GATE_TAIL: Duration = Duration::from_millis(250);

struct MicGate {
    until: Instant,
}

impl MicGate {
    fn new() -> Self {
        Self {
            until: Instant::now(),
        }
    }
    fn arm(&mut self, now: Instant) {
        self.until = now + GREETING_GATE_WINDOW;
    }
    // 招呼语音频播完（或被打断）后只保留极短的尾部混响保护。
    fn release(&mut self, now: Instant) {
        self.until = now + GREETING_GATE_TAIL;
    }
    fn active(&self, now: Instant) -> bool {
        now < self.until
    }
}

fn greeting_gate_chunk(gate: &MicGate, queue: &mut VecDeque<u8>, now: Instant) -> [u8; 640] {
    let mut chunk = [0u8; 640];
    if gate.active(now) {
        return chunk;
    }
    for b in chunk.iter_mut() {
        *b = queue.pop_front().unwrap_or(0);
    }
    chunk
}

fn session_config(session_id: &str, voice: &str, instructions: &str, seq: u64) -> String {
    json!({
        "type": "session.create",
        "event_id": format!("event_{seq}"),
        "session": {
            "id": session_id,
            "model": MODEL,
            "instructions": instructions,
            "audio": {
                "input": {"format": {"type": "pcm", "rate": 16000}},
                "output": {
                    "format": {"type": "pcm_s16le", "rate": 24000},
                    "voice": voice,
                    "speed": 0,
                    "loudness": 0
                }
            },
            "tools": [{
                "type": "function",
                "name": TOOL_NAME,
                "description": "在用户的 Mac 上执行桌面操作。用户要求打开/切换应用、点击按钮、输入文字、滚动、截图找内容、保存文档、操作浏览器/表格/演示文稿、计算并写入文件，或要求停止当前任务时，都调用本工具；instruction 填用户完整的中文请求原话。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "instruction": {
                            "type": "string",
                            "description": "要在电脑上执行的中文指令，保留应用名、文件名、数字和全部目标，不要改写为泛泛的一句话。"
                        }
                    },
                    "required": ["instruction"]
                }
            }]
        },
        "extension": {
            "asr": {"extra": {}},
            "tts": {"extra": {}},
            "dialog": {"extra": {"enable_loudness_norm": true, "enable_music": false}}
        }
    })
    .to_string()
}

struct LinearResampler {
    step: f64,
    pos: f64,
    prev: f32,
    primed: bool,
}
impl LinearResampler {
    fn new(src: f64, dst: f64) -> Self {
        Self {
            step: src / dst,
            pos: 0.,
            prev: 0.,
            primed: false,
        }
    }
    fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        for &sample in input {
            if !self.primed {
                self.primed = true;
                self.prev = sample;
                continue;
            }
            while self.pos <= 1.0 {
                out.push(self.prev + (sample - self.prev) * self.pos as f32);
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = sample;
        }
    }
}

fn append_pcm_i16(queue: &mut VecDeque<u8>, samples: &[f32]) {
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        queue.extend(v.to_le_bytes());
    }
}

fn error_text(v: &Value) -> String {
    let e = &v["error"];
    let message = e["message"]
        .as_str()
        .or_else(|| v["message"].as_str())
        .unwrap_or("服务端返回错误");
    let code_num = e["code"]
        .as_i64()
        .map(|n| n.to_string())
        .or_else(|| e["code"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let hint = match code_num.as_str() {
        "45000003" => "（长时间无交互，连接已释放）",
        "55000001" => "（会话异常终止，请重试）",
        "50000000" | "52000022" | "52000035" => "（模型推理出错，请稍后重试）",
        "50700000" => "（模型响应超时）",
        _ => "",
    };
    if code_num.is_empty() {
        format!("豆包语音：{message}{hint}")
    } else {
        format!("豆包语音：{message}{hint} [{code_num}]")
    }
}

fn emit_parsed(emit: &dyn Fn(VoiceEvent), v: &Value) -> Result<bool, String> {
    // 返回 Ok(true) 表示会话已结束。
    match v["type"].as_str().unwrap_or("") {
        "session.created" => {
            let id = v["session"]["id"].as_str().unwrap_or("").to_owned();
            emit(VoiceEvent::Connected { session_id: id });
        }
        "conversation.item.input_audio_transcription.started" => {
            emit(VoiceEvent::UserStarted);
        }
        "conversation.item.input_audio_transcription.delta" => {
            if let Some(d) = v["delta"].as_str() {
                emit(VoiceEvent::UserPartial(d.to_owned()));
            }
        }
        "conversation.item.input_audio_transcription.completed" => {
            let text = v["transcript"]
                .as_str()
                .or_else(|| v["text"].as_str())
                .unwrap_or("");
            if !text.trim().is_empty() {
                emit(VoiceEvent::UserDone(text.to_owned()));
            }
        }
        "conversation.item.input_audio_transcription.failed" => {
            emit(VoiceEvent::Error("语音识别失败，请再说一次".into()));
        }
        "response.output_text.delta" => {
            if let Some(d) = v["delta"].as_str() {
                emit(VoiceEvent::ReplyText(d.to_owned()));
            }
        }
        "response.output_text.done" => {
            if let Some(t) = v["text"].as_str() {
                emit(VoiceEvent::ReplyTextDone(t.to_owned()));
            }
        }
        "response.output_audio.started" => emit(VoiceEvent::AudioStarted),
        "response.output_audio.delta" => {
            if let Some(delta) = v["delta"].as_str() {
                match STANDARD.decode(delta) {
                    Ok(bytes) => {
                        let samples: Vec<f32> = bytes
                            .chunks_exact(2)
                            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
                            .collect();
                        if !samples.is_empty() {
                            emit(VoiceEvent::Audio {
                                samples,
                                rate: 24000,
                            });
                        }
                    }
                    Err(_) => emit(VoiceEvent::Error("下行音频解码失败".into())),
                }
            }
        }
        "response.output_audio.done" => emit(VoiceEvent::AudioDone),
        "response.function_call_arguments.done" => {
            if let Some(items) = v["items"].as_array() {
                for item in items {
                    emit(VoiceEvent::FunctionCall {
                        call_id: item["call_id"].as_str().unwrap_or("").to_owned(),
                        name: item["name"].as_str().unwrap_or("").to_owned(),
                        arguments: item["arguments"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| item["arguments"].to_string()),
                    });
                }
            }
        }
        "response.canceled" => emit(VoiceEvent::Canceled),
        "response.done" => emit(VoiceEvent::ResponseDone),
        "session.closed" => {
            emit(VoiceEvent::Closed("会话已结束".into()));
            return Ok(true);
        }
        "error" => {
            let msg = error_text(v);
            emit(VoiceEvent::Error(msg.clone()));
            // 鉴权/参数类错误直接结束；模型瞬时错误保留连接等下一轮。
            let code = v["error"]["code"].as_i64().or_else(|| {
                v["error"]["code"]
                    .as_str()
                    .and_then(|s| s.parse::<i64>().ok())
            });
            if matches!(code, Some(40000000..=49999999)) && code != Some(45000003) {
                emit(VoiceEvent::Closed(msg));
                return Ok(true);
            }
        }
        _ => {}
    }
    Ok(false)
}

fn handle_inbound(
    cmd: Inbound,
    queue: &mut VecDeque<u8>,
    resampler: &mut Option<(u32, LinearResampler, Vec<f32>)>,
    ws: &mut Ws,
    ready: bool,
    seq: &mut u64,
) -> Result<bool, String> {
    match cmd {
        Inbound::Audio(samples, rate) => {
            if rate == 0 {
                return Ok(false);
            }
            if rate == 16000 {
                append_pcm_i16(queue, &samples);
            } else {
                if resampler.as_ref().is_some_and(|r| r.0 != rate) {
                    *resampler = None;
                }
                let entry = resampler.get_or_insert_with(|| {
                    (
                        rate,
                        LinearResampler::new(rate as f64, 16000.0),
                        Vec::with_capacity(samples.len()),
                    )
                });
                entry.2.clear();
                entry.1.push(&samples, &mut entry.2);
                append_pcm_i16(queue, &entry.2);
            }
            // 只保留最近约 1.5 秒，避免处理延迟越积越多。
            let max = 16000 * 2 * 3 / 2;
            if queue.len() > max {
                let drop = queue.len() - max;
                queue.drain(..drop);
            }
        }
        Inbound::Cancel => {
            if ready {
                send_simple(ws, "response.cancel", seq)?;
            }
        }
        Inbound::ToolResult(call_id, output) => {
            if ready {
                let id = next_event_id(seq);
                let payload = json!({
                    "type": "conversation.item.create",
                    "event_id": id,
                    "items": [{
                        "type": "message",
                        "role": "tool",
                        "call_id": call_id,
                        "content": [{"type": "input_text", "text": output}]
                    }]
                });
                ws.send_text(&payload.to_string())?;
            }
        }
        Inbound::SpeakReceipt(output) => {
            if ready {
                let id = next_event_id(seq);
                ws.send_text(
                    &json!({
                        "type": "speech_text_buffer.commit",
                        "event_id": id,
                        "text": output
                    })
                    .to_string(),
                )?;
            }
        }
        Inbound::Close => return Ok(true),
    }
    Ok(false)
}

fn close_gracefully(ws: &mut Ws, seq: &mut u64) {
    let _ = send_simple(ws, "session.close", seq);
    let deadline = Instant::now() + Duration::from_millis(900);
    while Instant::now() < deadline {
        match ws.poll_text() {
            Ok(Some(text)) => {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if v["type"] == "session.closed" {
                    break;
                }
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
}

fn run_session(
    emit: &dyn Fn(VoiceEvent),
    api_key: &str,
    voice: &str,
    instructions: &str,
    rx: &Receiver<Inbound>,
) -> Result<(), String> {
    let mut ws = connect(api_key)?;
    let mut seq = 1u64;
    let session_id = random_hex(16);
    let create = session_config(&session_id, voice, instructions, seq);
    seq += 1;
    ws.send_text(&create)?;
    let mut ready = false;
    let mut queue: VecDeque<u8> = VecDeque::new();
    let mut resampler: Option<(u32, LinearResampler, Vec<f32>)> = None;
    let mut next_send = Instant::now();
    let mut greeting_sent = false;
    let mut gate = MicGate::new();
    let mut greeting_pending = false;
    loop {
        // 1. 处理麦克风与 UI 指令。
        loop {
            match rx.try_recv() {
                Ok(cmd) => {
                    if handle_inbound(cmd, &mut queue, &mut resampler, &mut ws, ready, &mut seq)? {
                        if ready {
                            close_gracefully(&mut ws, &mut seq);
                        }
                        return Ok(());
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if ready {
                        close_gracefully(&mut ws, &mut seq);
                    }
                    return Ok(());
                }
            }
        }
        // 2. 严格按 20ms 节奏发送一帧 16k/16bit 单声道 PCM（静音补零保活）。
        //    招呼语窗口内上行固定静音，防止外放回声触发服务端自动打断。
        if ready {
            let now = Instant::now();
            if now >= next_send {
                let chunk = greeting_gate_chunk(&gate, &mut queue, now);
                send_audio_chunk(&mut ws, &chunk)?;
                next_send += Duration::from_millis(20);
                if next_send + Duration::from_millis(80) < now {
                    next_send = now + Duration::from_millis(20);
                }
            }
        }
        // 3. 读取服务端事件（socket 4ms 超时，同时给发送节奏让路）。
        while let Some(text) = ws.poll_text()? {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if v["type"] == "session.created" && !ready {
                ready = true;
                queue.clear();
                next_send = Instant::now();
                if !greeting_sent {
                    greeting_sent = true;
                    // 官方协议：打招呼 = 一条 speech_text_buffer.commit，text 即完整招呼语。
                    // 不要再用 speech_text_buffer.append 预塞缓冲，否则文本会被播报两遍。
                    let id = next_event_id(&mut seq);
                    let commit = json!({
                        "type": "speech_text_buffer.commit",
                        "event_id": id,
                        "text": "你好，我是 WALi，直接说话就能让我操作电脑。"
                    })
                    .to_string();
                    ws.send_text(&commit)?;
                    gate.arm(Instant::now());
                    greeting_pending = true;
                }
            }
            if greeting_pending
                && matches!(
                    v["type"].as_str().unwrap_or(""),
                    "response.output_audio.done" | "response.canceled" | "response.done"
                )
            {
                greeting_pending = false;
                gate.release(Instant::now());
            }
            if emit_parsed(emit, &v)? {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn mic_gate_is_inactive_before_being_armed() {
        let gate = MicGate::new();
        assert!(!gate.active(Instant::now()));
    }

    #[test]
    fn armed_gate_silences_upstream_and_releases_on_greeting_audio_done() {
        let mut gate = MicGate::new();
        let now = Instant::now();
        gate.arm(now);
        assert!(gate.active(now + Duration::from_secs(1)));
        assert!(gate.active(now + GREETING_GATE_WINDOW - Duration::from_millis(1)));
        assert!(!gate.active(now + GREETING_GATE_WINDOW));

        let mut queue: VecDeque<u8> = (0u8..=255).collect();
        let chunk = greeting_gate_chunk(&gate, &mut queue, now + Duration::from_millis(100));
        assert!(chunk.iter().all(|b| *b == 0));
        assert_eq!(queue.len(), 256);

        gate.release(now + Duration::from_secs(2));
        assert!(gate.active(now + Duration::from_secs(2) + Duration::from_millis(100)));
        let chunk = greeting_gate_chunk(&gate, &mut queue, now + Duration::from_secs(3));
        assert!(chunk.iter().any(|b| *b != 0));
        assert!(queue.len() < 256);
    }

    #[test]
    fn gate_releases_only_for_greeting_completion_events() {
        let mut gate = MicGate::new();
        let now = Instant::now();
        gate.arm(now);
        let mut queue: VecDeque<u8> = VecDeque::new();
        let chunk = greeting_gate_chunk(&gate, &mut queue, now + Duration::from_millis(50));
        assert!(chunk.iter().all(|b| *b == 0));
    }
}
