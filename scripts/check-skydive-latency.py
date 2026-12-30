#!/usr/bin/env python3
# [INPUT]: 本机测试页、操作模式和计时日志。
# [OUTPUT]: 统计目标变化到实际点击的时间。
# [POS]: 通过已打包的 Oriwake 验证原生操作。
# [PROTOCOL]: Update this header on change, then check AGENTS.md
"""Measure real clicks on a loopback-only fixture without exposing its answers to the agent."""
import argparse
import json
import math
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


ROOT = Path(__file__).resolve().parent.parent
APP = ROOT / "dist/Oriwake.app/Contents/MacOS/oriwake"
EVENT_TYPES = {"ready", "started", "shown", "hit", "wrong", "extra", "timeout", "hidden", "resized", "done"}


def percentile(values, q):
    if not values:
        return None
    value = sorted(values)[math.ceil(len(values) * q) - 1]
    return round(value, 1) if math.isfinite(value) else "timeout"


def summarize(events, rounds):
    hits = {e["round"]: e["elapsed_ms"] for e in events if e["type"] == "hit"}
    invalid = {e["round"] for e in events if e["type"] == "wrong"}
    all_times = [
        math.inf if index in invalid else hits.get(index, math.inf)
        for index in range(1, rounds + 1)
    ]
    return {
        "scheduled": rounds,
        "shown": sum(e["type"] == "shown" for e in events),
        "hits": len(hits),
        "wrong_clicks": sum(e["type"] == "wrong" for e in events),
        "extra_clicks": sum(e["type"] == "extra" for e in events),
        "misses": rounds - len(hits),
        "hidden_events": sum(e["type"] == "hidden" for e in events),
        "resize_events": sum(e["type"] == "resized" for e in events),
        "all_p50_ms": percentile(all_times, 0.5),
        "all_p95_ms": percentile(all_times, 0.95),
        "hit_p95_ms": percentile(list(hits.values()), 0.95),
    }


def wait_for(predicate, timeout):
    deadline = time.monotonic() + timeout
    while not predicate():
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.025)
    return True


def tracking_ready(path):
    if not path.exists():
        return False
    for line in path.read_text().splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event["kind"] == "continuous_target" and event["phase"] == "ready":
            return True
    return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", choices=("wali", "operator"), default="wali")
    parser.add_argument("--mode", choices=("ax", "canvas"), default="canvas")
    parser.add_argument("--rounds", type=int, default=10, choices=range(1, 11))
    parser.add_argument("--seed", type=int, default=47219)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--label", help="Identifies the operator or model setting in the report.")
    args = parser.parse_args()
    if args.engine == "wali" and args.mode != "canvas":
        parser.error("The automated Oriwake runner measures canvas tracking. Use operator mode for AX.")

    config = {"mode": args.mode, "rounds": args.rounds, "seed": args.seed, "deadline_ms": 3000}
    html = Path(__file__).with_name("skydive-latency.html").read_text().replace(
        "__FIXTURE_CONFIG__", json.dumps(config)
    ).encode()
    ready, armed, done = threading.Event(), threading.Event(), threading.Event()
    events = []
    token = secrets.token_hex(16)
    prompt = f"连续点击{args.rounds}次蓝色圆形。目标点击后会消失，每次在新位置出现时点一次，消失时等待。"

    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            if self.path == "/":
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(html)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(html)
            elif self.path == "/start":
                self.send_response(204 if armed.is_set() else 409)
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
            else:
                self.send_error(404)

        def do_POST(self):
            if self.path == "/arm" and self.headers.get("X-Fixture-Token") == token:
                armed.set()
            elif self.path == "/events":
                length = int(self.headers.get("Content-Length", 0))
                if not 0 < length <= 4096:
                    return self.send_error(400)
                event = json.loads(self.rfile.read(length))
                if event.get("type") not in EVENT_TYPES:
                    return self.send_error(400)
                events.append(event)
                if event["type"] == "ready":
                    ready.set()
                elif event["type"] == "done":
                    done.set()
            else:
                return self.send_error(404)
            self.send_response(204)
            self.end_headers()

    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server, tempfile.TemporaryDirectory(
        prefix="wali-latency-"
    ) as directory:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_port}"
        print("Fixture:", url, flush=True)
        print("Instruction:", prompt, flush=True)
        process = None
        error = None
        run = Path(directory) / "wali.txt"
        performance = Path(directory) / "performance.jsonl"
        process_log = Path(directory) / "process.log"
        try:
            if args.engine == "wali":
                subprocess.run(["open", "-a", "Google Chrome", url], check=True)
                if not ready.wait(15):
                    raise RuntimeError("Chrome did not load the fixture")
                with process_log.open("w") as log:
                    process = subprocess.Popen(
                        [str(APP), "--run", str(run), prompt],
                        env=dict(os.environ, WALI_PERF_LOG=str(performance)),
                        stdout=log, stderr=subprocess.STDOUT,
                    )
                    if not wait_for(lambda: tracking_ready(performance) or process.poll() is not None, 55):
                        raise RuntimeError("Oriwake did not start continuous observation")
                    if not tracking_ready(performance):
                        raise RuntimeError("Oriwake exited before starting continuous observation")
                    armed.set()
                    if not done.wait(45):
                        raise RuntimeError("Fixture did not finish")
                    if process.wait(timeout=12):
                        raise RuntimeError("Oriwake exited with an error")
            else:
                print(f"Arm after submitting the instruction: curl -fsS -X POST "
                      f"-H 'X-Fixture-Token: {token}' {url}/arm", flush=True)
                if not done.wait(180):
                    raise RuntimeError("Operator or fixture did not complete the run")
        except (RuntimeError, OSError, subprocess.SubprocessError) as failure:
            error = str(failure)
        finally:
            if process is not None and process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
            server.shutdown()
        result = {
            "engine": args.engine,
            "label": args.label,
            "config": config,
            "error": error,
            "summary": summarize(events, args.rounds),
            "events": events,
        }
        if args.engine == "wali":
            result["wali_report"] = run.read_text() if run.exists() else None
            if error and process_log.exists():
                result["wali_startup_log"] = process_log.read_text()[-4000:]
            spans = (
                [json.loads(line) for line in performance.read_text().splitlines()]
                if performance.exists() else []
            )
            result["wali_spans"] = spans
            dispatches = [
                span["metrics"]["action_id"] for span in spans
                if span["kind"] == "continuous_target" and span["phase"] == "dispatched"
            ]
            verified = [
                span["metrics"]["action_id"] for span in spans
                if span["kind"] == "continuous_target" and span["phase"] == "verified"
            ]
            result["wali_verified_actions"] = len(verified)
            if error is None and (dispatches != verified or len(set(verified)) != args.rounds
                                  or len(verified) != args.rounds):
                error = "Oriwake did not verify a separate action receipt for every target"
                result["error"] = error
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
        print(json.dumps(result["summary"], ensure_ascii=False))
        if error:
            print(error)
        if args.engine == "wali":
            return int(bool(error) or result["summary"]["misses"] != 0
                       or result["summary"]["wrong_clicks"] != 0 or result["summary"]["extra_clicks"] != 0)
        return int(bool(error))


if __name__ == "__main__":
    raise SystemExit(main())
