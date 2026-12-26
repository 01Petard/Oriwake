// A minimal RFC 6455 websocket client, just enough for a realtime audio
// model gateway: one blocking worker thread per connection, JSON text frames
// for events, binary frames for audio. No TLS — realtime models are reached
// through a local gateway (WaLIAPI on 127.0.0.1), which is the deployment
// this project targets; a remote wss endpoint would need a tunnel anyway.
//
// The worker never blocks the caller: `dial` spawns the thread and returns
// immediately, connection progress arrives as `ServerEvent::Closed` on
// failure (success is silent — the session just starts delivering events).
//
// Wire protocol v2 (text frames are JSON):
//   client → server: binary "WAU1" + u32 LE rate + f32 LE mono samples (mic);
//                    binary "WVF1" + u64 seq + u64 captured_ms +
//                            u32 width + u32 height + encoded frame bytes;
//                    {"type":"text","text":…}; {"type":"interrupt"}
//   server → client: {"type":"partial"|"final","text":…} (recognition);
//                    {"type":"reply_chunk","text":…}; {"type":"reply_done"};
//                    binary "WAR1" + u32 LE rate + f32 LE samples (reply audio)
// Both directions are real websocket frames; the magic prefixes keep audio
// and video apart without breaking JSON text events.
use super::{Msg, ServerEvent, Session, VideoFrame};
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    time::Duration,
};

/// Per-connection channel depth: audio chunks arrive every few milliseconds,
/// so a full queue means the link is stale and the newest chunk is droppable.
const COMMANDS: usize = 64;
/// A frame larger than this is a protocol error, not data (audio replies are
/// ~100 KB at worst; text replies are far smaller).
const MAX_FRAME: usize = 16 * 1024 * 1024;
const IO_SLICE: Duration = Duration::from_millis(16);

/// Spawn the worker for `url` (`ws://host:port/path`) and return its handle
/// immediately. Connection success/failure surfaces through `recv`.
pub fn dial(url: &str) -> Result<Box<dyn Session>, String> {
    Ok(Box::new(TcpSession::spawn(url)))
}

struct TcpSession {
    commands: SyncSender<Msg>,
    events: Receiver<ServerEvent>,
}

impl TcpSession {
    fn spawn(url: &str) -> Self {
        let url = url.to_owned();
        let (commands, cmd_rx) = sync_channel::<Msg>(COMMANDS);
        let (events_tx, events) = sync_channel::<ServerEvent>(64);
        std::thread::Builder::new()
            .name("wali-realtime".into())
            .spawn(move || worker(url, cmd_rx, events_tx))
            .expect("spawn realtime worker");
        Self { commands, events }
    }
}

impl Session for TcpSession {
    fn send(&mut self, msg: Msg) -> Result<(), String> {
        match self.commands.try_send(msg) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Ok(()), // stale audio dropped on purpose
            Err(TrySendError::Disconnected(_)) => Err("连接已关闭".into()),
        }
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<ServerEvent>, String> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("连接已关闭".into()),
        }
    }
    fn close(&mut self) {
        self.commands = {
            let (tx, _) = sync_channel(1);
            tx
        };
    }
}

fn worker(url: String, commands: Receiver<Msg>, events: SyncSender<ServerEvent>) {
    if let Err(reason) = serve(&url, &commands, &events) {
        let _ = events.send(ServerEvent::Closed(reason));
    }
}

fn serve(
    url: &str,
    commands: &Receiver<Msg>,
    events: &SyncSender<ServerEvent>,
) -> Result<(), String> {
    let (addr, path) = parse_url(url)?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|e| format!("连接失败: {e}"))?;
    let _ = stream.set_nodelay(true);
    handshake(&mut stream, &addr.to_string(), &path)?;
    let _ = stream.set_read_timeout(Some(IO_SLICE));
    let _ = stream.set_write_timeout(Some(IO_SLICE));
    let mut frames = FrameReader::new(stream);
    let mut fragments: Vec<u8> = Vec::new();
    let mut fragment_kind = 0u8;
    loop {
        // Outgoing first so interrupt wins the race against the next reply
        // frame; a full command queue drops the chunk (try_send upstream).
        while let Ok(msg) = commands.try_recv() {
            let frame = encode_msg(&msg)?;
            frames
                .stream
                .write_all(&frame)
                .map_err(|e| format!("发送失败: {e}"))?;
        }
        match frames.next() {
            Ok(Some((opcode, fin, payload))) => match opcode {
                0x1 | 0x2 => {
                    if fin {
                        deliver(opcode, &payload, events)?;
                    } else {
                        fragment_kind = opcode;
                        fragments = payload;
                    }
                }
                0x0 => {
                    fragments.extend_from_slice(&payload);
                    if fin {
                        let (kind, data) = (fragment_kind, std::mem::take(&mut fragments));
                        deliver(kind, &data, events)?;
                    }
                }
                0x8 => return Err("服务端关闭连接".into()),
                0x9 => {
                    let pong = encode_frame(0xA, &payload);
                    frames
                        .stream
                        .write_all(&pong)
                        .map_err(|e| format!("pong 失败: {e}"))?;
                }
                _ => {}
            },
            Ok(None) => {}
            Err(e) => return Err(format!("连接中断: {e}")),
        }
    }
}

fn deliver(opcode: u8, payload: &[u8], events: &SyncSender<ServerEvent>) -> Result<(), String> {
    match opcode {
        0x1 => match decode_event(&String::from_utf8_lossy(payload)) {
            Some(event) => events.send(event).map_err(|_| "接收端已退出".to_owned()),
            None => Ok(()), // unknown gateway event: ignore, stay compatible
        },
        0x2 => match decode_audio(payload) {
            Some((rate, samples)) => events
                .send(ServerEvent::ReplyAudio { samples, rate })
                .map_err(|_| "接收端已退出".to_owned()),
            None => Ok(()), // unknown binary extension: ignore
        },
        _ => Ok(()),
    }
}

fn parse_url(url: &str) -> Result<(std::net::SocketAddr, String), String> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| "仅支持 ws:// 实时网关（本地部署）".to_owned())?;
    let (host_port, path) = match rest.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}")),
        None => (rest, "/".into()),
    };
    use std::net::ToSocketAddrs;
    host_port
        .to_socket_addrs()
        .map_err(|e| format!("地址解析失败: {e}"))?
        .next()
        .map(|addr| (addr, path))
        .ok_or_else(|| format!("地址无可用解析: {host_port}"))
}

// ---- Handshake ----

fn handshake(stream: &mut TcpStream, host: &str, path: &str) -> Result<(), String> {
    let key = base64(&random_bytes(16));
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("握手发送失败: {e}"))?;
    let mut response = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream
            .read(&mut byte)
            .map_err(|e| format!("握手读取失败: {e}"))?;
        response.push(byte[0]);
        if response.ends_with(b"\r\n\r\n") {
            break;
        }
        if response.len() > 8 * 1024 {
            return Err("握手响应异常".into());
        }
    }
    let head = String::from_utf8_lossy(&response);
    if !head.starts_with("HTTP/1.1 101") {
        return Err(format!("握手被拒绝: {}", head.lines().next().unwrap_or("")));
    }
    // The Sec-WebSocket-Accept check is skipped on purpose: this client only
    // talks to a local gateway we control; the hash adds no trust there.
    Ok(())
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_err()
    {
        // Clock entropy is fine for masking; the handshake key is cosmetic
        // here since the accept hash is not validated.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (nanos >> (i % 4 * 8)) as u8 ^ i as u8;
        }
    }
    buf
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        let pad = 3 - chunk.len();
        for i in 0..4 {
            if i < 4 - pad {
                out.push(TABLE[(n >> (18 - i * 6)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---- Frame codec ----

pub const AUDIO_MAGIC: &[u8; 4] = b"WAU1";
pub const VIDEO_MAGIC: &[u8; 4] = b"WVF1";
pub const REPLY_AUDIO_MAGIC: &[u8; 4] = b"WAR1";

fn audio_payload(magic: &[u8; 4], rate: u32, samples: &[f32]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(8 + samples.len() * 4);
    payload.extend_from_slice(magic);
    payload.extend_from_slice(&rate.to_le_bytes());
    for sample in samples {
        payload.extend_from_slice(&sample.to_le_bytes());
    }
    payload
}

fn decode_audio(payload: &[u8]) -> Option<(u32, Vec<f32>)> {
    if payload.len() < 8 || &payload[..4] != REPLY_AUDIO_MAGIC {
        return None;
    }
    let rate = u32::from_le_bytes(payload[4..8].try_into().ok()?);
    let body = &payload[8..];
    if body.len() % 4 != 0 {
        return None;
    }
    Some((
        rate,
        body.chunks_exact(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect(),
    ))
}

fn encode_msg(msg: &Msg) -> Result<Vec<u8>, String> {
    match msg {
        Msg::Audio { samples, rate } => Ok(encode_frame(0x2, &audio_payload(AUDIO_MAGIC, *rate, samples))),
        Msg::Video(VideoFrame {
            seq,
            captured_ms,
            width,
            height,
            image,
        }) => {
            let mut payload = Vec::with_capacity(28 + image.len());
            payload.extend_from_slice(VIDEO_MAGIC);
            payload.extend_from_slice(&seq.to_le_bytes());
            payload.extend_from_slice(&captured_ms.to_le_bytes());
            payload.extend_from_slice(&width.to_le_bytes());
            payload.extend_from_slice(&height.to_le_bytes());
            payload.extend_from_slice(image);
            Ok(encode_frame(0x2, &payload))
        }
        Msg::Text(text) => Ok(encode_frame(0x1, text.as_bytes())),
        Msg::Interrupt => Ok(encode_frame(0x1, br#"{"type":"interrupt"}"#)),
    }
}

/// Client frames are always masked (RFC 6455 §5.3).
fn encode_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80 | opcode];
    let len = payload.len();
    let mask = random_bytes(4);
    if len < 126 {
        out.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// Buffered frame reader. Bytes read from the socket stay in the buffer until
/// a complete frame is consumed, so a slow sender spanning several read
/// timeouts never loses data — `Ok(None)` simply means "nothing complete yet".
struct FrameReader {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl FrameReader {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }
    /// Pull bytes until `buf` holds at least `n`; `Ok(false)` = still short
    /// after the read timeout, `Err` = connection is gone.
    fn need(&mut self, n: usize) -> Result<bool, String> {
        while self.buf.len() < n {
            let mut chunk = [0u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err("对端关闭".into()),
                Ok(bytes) => self.buf.extend_from_slice(&chunk[..bytes]),
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    return Ok(false);
                }
                Err(e) => return Err(format!("读取失败: {e}")),
            }
        }
        Ok(true)
    }
    /// `Ok(Some((opcode, fin, payload)))` for one complete frame.
    fn next(&mut self) -> Result<Option<(u8, bool, Vec<u8>)>, String> {
        if !self.need(2)? {
            return Ok(None);
        }
        let opcode = self.buf[0] & 0x0F;
        let fin = self.buf[0] & 0x80 != 0;
        let masked = self.buf[1] & 0x80 != 0;
        let len7 = (self.buf[1] & 0x7F) as usize;
        let head = match len7 {
            126 => 4,
            127 => 10,
            _ => 2,
        };
        if !self.need(head)? {
            return Ok(None);
        }
        let len = match len7 {
            126 => u16::from_be_bytes(self.buf[2..4].try_into().unwrap()) as usize,
            127 => u64::from_be_bytes(self.buf[2..10].try_into().unwrap()) as usize,
            n => n,
        };
        if len > MAX_FRAME {
            return Err(format!("帧过大: {len}"));
        }
        let total = head + len + if masked { 4 } else { 0 };
        if !self.need(total)? {
            return Ok(None);
        }
        let payload_start = head + if masked { 4 } else { 0 };
        let mut payload: Vec<u8> = self.buf[payload_start..total].to_vec();
        if masked {
            let key = &self.buf[head..head + 4];
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= key[i % 4];
            }
        }
        self.buf.drain(..total);
        Ok(Some((opcode, fin, payload)))
    }
}

/// The one place the wire protocol is interpreted. Unknown types are ignored
/// so the gateway can evolve without breaking this client.
pub fn decode_event(json: &str) -> Option<ServerEvent> {
    let v: Value = serde_json::from_str(json).ok()?;
    match v.get("type")?.as_str()? {
        "partial" | "final" => {
            let text = v.get("text")?.as_str()?.to_owned();
            Some(ServerEvent::Speech {
                text,
                done: v["type"] == "final",
            })
        }
        "reply_chunk" => Some(ServerEvent::Reply {
            text: v.get("text")?.as_str()?.to_owned(),
            done: false,
        }),
        "reply_done" => Some(ServerEvent::Reply {
            text: String::new(),
            done: true,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn client_frames_carry_mask_header() {
        let frame = encode_frame(0x1, b"hi");
        assert_eq!(frame[0], 0x81, "FIN + text opcode");
        assert_eq!(frame[1] & 0x80, 0x80, "client frames must be masked");
        assert_eq!((frame[1] & 0x7F) as usize, 2);
        let key = &frame[2..6];
        assert_eq!(&frame[6..8], &[b'h' ^ key[0], b'i' ^ key[1]]);
    }

    #[test]
    fn large_payload_uses_extended_length() {
        let payload = vec![7u8; 300];
        let frame = encode_frame(0x2, &payload);
        assert_eq!(frame[1] & 0x7F, 126);
        assert_eq!(u16::from_be_bytes(frame[2..4].try_into().unwrap()), 300);
    }

    #[test]
    fn url_parsing_covers_gateway_shapes() {
        let (addr, path) = parse_url("ws://127.0.0.1:8777/realtime").unwrap();
        assert_eq!(addr.to_string(), "127.0.0.1:8777");
        assert_eq!(path, "/realtime");
        let (addr, path) = parse_url("ws://localhost:9000").unwrap();
        assert_eq!(path, "/");
        assert!(addr.port() == 9000);
        assert!(parse_url("wss://example.com").is_err());
        assert!(parse_url("http://example.com").is_err());
    }

    #[test]
    fn protocol_decode_maps_gateway_events() {
        let speech = decode_event(r#"{"type":"final","text":"打开访达"}"#).unwrap();
        assert!(matches!(speech, ServerEvent::Speech { done: true, .. }));
        let partial = decode_event(r#"{"type":"partial","text":"打开访"}"#).unwrap();
        assert!(matches!(partial, ServerEvent::Speech { done: false, .. }));
        let chunk = decode_event(r#"{"type":"reply_chunk","text":"好的"}"#).unwrap();
        assert!(matches!(chunk, ServerEvent::Reply { done: false, .. }));
        let done = decode_event(r#"{"type":"reply_done"}"#).unwrap();
        assert!(matches!(done, ServerEvent::Reply { done: true, .. }));
        assert!(decode_event(r#"{"type":"unknown"}"#).is_none());
        assert!(decode_event("不是 JSON").is_none());
    }

    #[test]
    fn interrupt_message_encodes_protocol_json() {
        let frame = encode_msg(&Msg::Interrupt).unwrap();
        // Opcode 1, masked, payload is the interrupt JSON (20 bytes).
        assert_eq!(frame[0], 0x81);
        let key: [u8; 4] = frame[2..6].try_into().unwrap();
        let masked = &frame[6..];
        let json: Vec<u8> = masked
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ key[i % 4])
            .collect();
        assert_eq!(masked.len(), 20);
        assert_eq!(
            String::from_utf8(json).unwrap(),
            r#"{"type":"interrupt"}"#
        );
    }

    #[test]
    fn audio_frames_use_versioned_magic_and_round_trip() {
        let frame = encode_msg(&Msg::Audio {
            samples: vec![0.25, -0.5],
            rate: 48000,
        })
        .unwrap();
        assert_eq!(frame[0], 0x82, "FIN + binary opcode");
        let len = (frame[1] & 0x7F) as usize;
        let key: [u8; 4] = frame[2..6].try_into().unwrap();
        let payload: Vec<u8> = frame[6..6 + len]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ key[i % 4])
            .collect();
        assert_eq!(&payload[..4], AUDIO_MAGIC);
        assert_eq!(u32::from_le_bytes(payload[4..8].try_into().unwrap()), 48000);
        // Reply audio decode is exercised independently of the client magic.
        let mut reply = payload.clone();
        reply[..4].copy_from_slice(REPLY_AUDIO_MAGIC);
        let (rate, samples) = decode_audio(&reply).unwrap();
        assert_eq!(rate, 48000);
        assert_eq!(samples, vec![0.25, -0.5]);
        assert!(decode_audio(b"WAU1").is_none());
    }

    #[test]
    fn video_frames_carry_header_timestamp_and_payload() {
        let frame = encode_msg(&Msg::Video(VideoFrame {
            seq: 7,
            captured_ms: 1234,
            width: 1728,
            height: 1117,
            image: vec![0xFF, 0xD8, 0xFF, 0xD9],
        }))
        .unwrap();
        assert_eq!(frame[0], 0x82);
        let len = (frame[1] & 0x7F) as usize;
        let key: [u8; 4] = frame[2..6].try_into().unwrap();
        let payload: Vec<u8> = frame[6..6 + len]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ key[i % 4])
            .collect();
        assert_eq!(&payload[..4], VIDEO_MAGIC);
        assert_eq!(u64::from_le_bytes(payload[4..12].try_into().unwrap()), 7);
        assert_eq!(u64::from_le_bytes(payload[12..20].try_into().unwrap()), 1234);
        assert_eq!(u32::from_le_bytes(payload[20..24].try_into().unwrap()), 1728);
        assert_eq!(u32::from_le_bytes(payload[24..28].try_into().unwrap()), 1117);
        assert_eq!(&payload[28..], &[0xFF, 0xD8, 0xFF, 0xD9]);
    }
}
