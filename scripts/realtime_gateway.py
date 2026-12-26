#!/usr/bin/env python3
"""Local realtime voice + continuous-vision gateway used by the native check.

Speaks the websocket protocol of `src/realtime/ws.rs` (protocol v2):
  client -> server
    binary "WAU1" + u32 LE rate + f32 LE mono samples          (microphone)
    binary "WVF1" + u64 seq + u64 captured_ms + u32 width
           + u32 height + encoded frame bytes                  (screen video)
    text   {"type":"text","text":...} / {"type":"interrupt"}
  server -> client
    text   {"type":"partial"|"final","text":...}
    text   {"type":"reply_chunk","text":...} / {"type":"reply_done"}
    binary "WAR1" + u32 LE rate + f32 LE mono samples          (reply audio)

It is a deterministic model stand-in: it records what actually arrived
(audio continuity, video continuity, interrupts), streams a synthetic spoken
reply with audio, and stops that reply when an interrupt frame arrives. It
prints `READY <port>` once listening and keeps writing a JSON stats file.
"""
import argparse
import base64
import hashlib
import json
import math
import os
import select
import socket
import struct
import sys
import threading
import time

GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def now_ms(start):
    return int((time.monotonic() - start) * 1000)


def unmask(payload, key):
    return bytes(b ^ key[i % 4] for i, b in enumerate(payload))


def read_exact(conn, n):
    data = bytearray()
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            raise ConnectionError("closed")
        data.extend(chunk)
    return bytes(data)


def read_frame(conn):
    head = read_exact(conn, 2)
    opcode = head[0] & 0x0F
    fin = bool(head[0] & 0x80)
    masked = bool(head[1] & 0x80)
    length = head[1] & 0x7F
    if length == 126:
        length = struct.unpack(">H", read_exact(conn, 2))[0]
    elif length == 127:
        length = struct.unpack(">Q", read_exact(conn, 8))[0]
    key = read_exact(conn, 4) if masked else b""
    payload = read_exact(conn, length) if length else b""
    if masked:
        payload = unmask(payload, key)
    return opcode, fin, payload


def encode_server_frame(opcode, payload):
    out = bytearray([0x80 | opcode])
    n = len(payload)
    if n < 126:
        out.append(n)
    elif n <= 0xFFFF:
        out.append(126)
        out.extend(struct.pack(">H", n))
    else:
        out.append(127)
        out.extend(struct.pack(">Q", n))
    out.extend(payload)
    return bytes(out)


def reply_audio_chunk(rate=16000, seconds=0.18, freq=220.0):
    frames = int(rate * seconds)
    out = bytearray(b"WAR1" + struct.pack("<I", rate))
    for i in range(frames):
        # A soft harmonic tone: audible playback, deterministic waveform.
        value = 0.055 * math.sin(2 * math.pi * freq * i / rate)
        out.extend(struct.pack("<f", value))
    return bytes(out)


class Gateway:
    def __init__(self, stats_path):
        self.stats_path = stats_path
        self.lock = threading.Lock()
        self.start = time.monotonic()
        self.stats = {
            "connected": False,
            "connections": 0,
            "audio_chunks": 0,
            "audio_samples": 0,
            "audio_first_ms": None,
            "audio_last_ms": None,
            "audio_max_gap_ms": 0,
            "audio_peak": 0.0,
            "video_frames": 0,
            "video_first_ms": None,
            "video_last_ms": None,
            "video_max_gap_ms": 0,
            "video_seq_ok": True,
            "video_payload_ok": True,
            "video_sizes": [],
            "texts": [],
            "reply_audio_sent": 0,
            "reply_text_sent": 0,
            "reply_done": False,
            "interrupt_count": 0,
            "interrupt_recv_ms": None,
            "audio_after_interrupt": 0,
        }
        self.flush()

    def flush(self):
        with self.lock:
            data = json.dumps(self.stats)
        tmp = self.stats_path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as handle:
            handle.write(data)
        os.replace(tmp, self.stats_path)


class Connection:
    def __init__(self, conn, gateway):
        self.conn = conn
        self.gateway = gateway
        self.replying = False
        self.next_audio_at = 0.0
        self.reply_chunks = 0
        self.interrupted = False

    def send(self, opcode, payload):
        self.conn.sendall(encode_server_frame(opcode, payload))

    def send_json(self, obj):
        self.send(0x1, json.dumps(obj, ensure_ascii=False).encode("utf-8"))

    def on_text(self, payload):
        try:
            msg = json.loads(payload.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError):
            return True
        kind = msg.get("type")
        if kind == "text":
            text = str(msg.get("text", ""))
            with self.gateway.lock:
                self.gateway.stats["texts"].append(text)
            self.gateway.flush()
            # Stream a short textual + spoken reply with native audio chunks.
            self.send_json({"type": "reply_chunk", "text": "正在处理：" + text[:24]})
            with self.gateway.lock:
                self.gateway.stats["reply_text_sent"] += 1
            self.replying = True
            self.reply_chunks = 0
            self.next_audio_at = time.monotonic()
            self.gateway.flush()
        elif kind == "interrupt":
            self.interrupted = True
            self.replying = False
            with self.gateway.lock:
                st = self.gateway.stats
                st["interrupt_count"] += 1
                if st["interrupt_recv_ms"] is None:
                    st["interrupt_recv_ms"] = now_ms(self.gateway.start)
            self.gateway.flush()
        elif kind in ("bye", "close"):
            return False
        return True

    def on_binary(self, payload):
        st = self.gateway.stats
        stamp = now_ms(self.gateway.start)
        if payload.startswith(b"WAU1") and len(payload) >= 8:
            rate = struct.unpack("<I", payload[4:8])[0]
            body = payload[8:]
            if rate == 0 or len(body) % 4:
                return
            samples = struct.unpack("<%df" % (len(body) // 4), body)
            with self.gateway.lock:
                st["audio_chunks"] += 1
                st["audio_samples"] += len(samples)
                if st["audio_first_ms"] is None:
                    st["audio_first_ms"] = stamp
                elif st["audio_last_ms"] is not None:
                    gap = stamp - st["audio_last_ms"]
                    if gap > st["audio_max_gap_ms"]:
                        st["audio_max_gap_ms"] = gap
                st["audio_last_ms"] = stamp
                if samples:
                    peak = max(abs(min(samples)), abs(max(samples)))
                    if peak > st["audio_peak"]:
                        st["audio_peak"] = peak
        elif payload.startswith(b"WVF1") and len(payload) >= 28:
            seq, captured_ms, width, height = struct.unpack("<QQII", payload[4:28])
            image = payload[28:]
            jpeg = image[:2] == b"\xff\xd8"
            png = image[:8] == b"\x89PNG\r\n\x1a\n"
            with self.gateway.lock:
                st["video_frames"] += 1
                if st["video_first_ms"] is None:
                    st["video_first_ms"] = stamp
                elif st["video_last_ms"] is not None:
                    gap = stamp - st["video_last_ms"]
                    if gap > st["video_max_gap_ms"]:
                        st["video_max_gap_ms"] = gap
                st["video_last_ms"] = stamp
                if seq != st["video_frames"]:
                    st["video_seq_ok"] = False
                if not (jpeg or png) or width == 0 or height == 0 or len(image) < 32:
                    st["video_payload_ok"] = False
                if len(st["video_sizes"]) < 64:
                    st["video_sizes"].append(len(image))

    def tick(self):
        """Send the next reply-audio chunk if due; called from the serve loop."""
        if not self.replying:
            return
        now = time.monotonic()
        if now < self.next_audio_at:
            return
        if self.reply_chunks >= 42:  # about 7.5 s of spoken reply
            self.replying = False
            self.send_json({"type": "reply_done"})
            with self.gateway.lock:
                self.gateway.stats["reply_done"] = True
            self.gateway.flush()
            return
        chunk = reply_audio_chunk()
        self.send(0x2, chunk)
        self.reply_chunks += 1
        self.next_audio_at = now + 0.11
        with self.gateway.lock:
            st = self.gateway.stats
            st["reply_audio_sent"] += 1
            if st["interrupt_recv_ms"] is not None:
                st["audio_after_interrupt"] += 1
        self.gateway.flush()

    def serve(self):
        try:
            while True:
                ready, _, _ = select.select([self.conn], [], [], 0.03)
                if ready:
                    opcode, fin, payload = read_frame(self.conn)
                    if opcode == 0x2:
                        self.on_binary(payload)
                    elif opcode == 0x1:
                        if not self.on_text(payload):
                            break
                    elif opcode == 0x8:
                        break
                    elif opcode == 0x9:
                        self.send(0xA, payload)
                self.tick()
        except (ConnectionError, OSError):
            pass
        finally:
            with self.gateway.lock:
                self.gateway.stats["connected"] = False
            self.gateway.flush()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--stats", required=True)
    parser.add_argument("--port", type=int, default=0)
    args = parser.parse_args()
    gateway = Gateway(args.stats)
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind(("127.0.0.1", args.port))
    server.listen(4)
    port = server.getsockname()[1]
    print(f"READY {port}", flush=True)
    while True:
        conn, _ = server.accept()
        data = b""
        try:
            conn.settimeout(5)
            while b"\r\n\r\n" not in data:
                chunk = conn.recv(4096)
                if not chunk:
                    raise ConnectionError("closed during handshake")
                data += chunk
            key = ""
            for line in data.decode("latin1").split("\r\n"):
                if line.lower().startswith("sec-websocket-key:"):
                    key = line.split(":", 1)[1].strip()
            accept = base64.b64encode(hashlib.sha1((key + GUID).encode()).digest()).decode()
            conn.sendall(
                (
                    "HTTP/1.1 101 Switching Protocols\r\n"
                    "Upgrade: websocket\r\n"
                    "Connection: Upgrade\r\n"
                    f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
                ).encode()
            )
            with gateway.lock:
                gateway.stats["connected"] = True
                gateway.stats["connections"] += 1
            gateway.flush()
            conn.settimeout(None)
        except Exception as error:  # noqa: BLE001 - handshake failure closes this client
            with gateway.lock:
                gateway.stats["connected"] = False
                gateway.stats["handshake_error"] = str(error)
            gateway.flush()
            conn.close()
            continue
        connection = Connection(conn, gateway)
        threading.Thread(target=connection.serve, daemon=True).start()


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(0)
