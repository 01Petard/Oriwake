#!/usr/bin/env python3
# [INPUT]: 应用包、浏览器和已配置模型。
# [OUTPUT]: 核对网页读取与基于同一来源的追问。
# [POS]: 通过已打包的 Oriwake 验证原生操作。
# [PROTOCOL]: Update this header on change, then check AGENTS.md
"""Exercise a real model's browser read and its conversational follow-up."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def main():
    app = Path(__file__).resolve().parent.parent / "dist/Oriwake.app/Contents/MacOS/oriwake"
    seen = []
    page = (
        '<!doctype html><html lang="zh"><head><meta charset="utf-8"><title>WALI BROWSER FIXTURE</title></head>'
        '<body style="font:bold 42px Arial;color:black;background:white;margin:64px">'
        '<h1>WALI BROWSER FIXTURE</h1><p>IDENTIFICATION CODE BLUE 42</p>'
        '<p>IDENTIFICATION CODE BLUE 42</p><p>IDENTIFICATION CODE BLUE 42</p></body></html>'
    ).encode()

    class Fixture(BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)

        def log_message(self, *_args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}/"
    tasks = [
        f"请用浏览器打开 {url}，读取网页正文并告诉我页面识别码。只操作浏览器，不搜索其他网站。",
        "刚才打开的网页识别码是什么？只回复识别码。",
    ]
    try:
        with tempfile.TemporaryDirectory(prefix="wali-browser-dialogue-") as directory:
            report = Path(directory) / "report.txt"
            performance = Path(directory) / "performance.jsonl"
            result = subprocess.run(
                [str(app), "--run", str(report), *tasks],
                env=dict(os.environ, WALI_PERF_LOG=str(performance)),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                timeout=145,
                check=False,
            )
            if result.returncode:
                raise RuntimeError(f"Browser dialogue exited {result.returncode}: {result.stderr[-500:]}")
            status = report.read_text()
            records = [json.loads(line) for line in performance.read_text().splitlines()]
            first = status.split("== 任务 " + tasks[0], 1)[-1].split("== 任务 " + tasks[1], 1)[0]
            second = status.split("== 任务 " + tasks[1], 1)[-1].split("== 应用日志", 1)[0]
            replies = [[line.strip() for line in block.splitlines() if line.startswith("   回复:")] for block in [first, second]]
            print("Task status:", [line.strip() for line in status.splitlines() if line.startswith("   用时") or line.startswith("   超时")])
            print("Replies:", [r[-1] if r else "missing" for r in replies])
            print("Browser requests:", seen)
            agent_requests = [r for r in records if r["kind"] == "agent_model" and r["phase"] == "request"]
            conversation_requests = [r for r in records if r["kind"] == "conversation_model" and r["phase"] == "request"]
            conversation_tasks = [r for r in records if r["kind"] == "conversation_task" and r["phase"] == "begin"]
            agent_tasks = [r for r in records if r["kind"] == "agent_task" and r["phase"] == "begin"]
            print("Model turns:", len(agent_requests))
            print("Screen reads:", sum(r["kind"] == "screen_read" and r["phase"] == "observed" for r in records))
            print("AX reads:", sum(r["kind"] == "window_ocr" and r["phase"] == "ax_content" for r in records))
            print("Model durations:", [r["elapsed_ms"] for r in records if r["kind"] == "agent_model" and r["phase"] == "response"])
            print("Model tokens:", [(r["metrics"].get("prompt_tokens"), r["metrics"].get("completion_tokens")) for r in records if r["kind"] == "agent_model" and r["phase"] == "response"])
            print("Agent task context:", [
                (r["metrics"].get("tools"), r["metrics"].get("schema_bytes"),
                 r["metrics"].get("system_bytes"), r["metrics"].get("message_bytes"))
                for r in agent_requests
            ])
            print("Conversation context:", [r["metrics"] for r in conversation_tasks])
            print("Conversation requests:", [r["metrics"] for r in conversation_requests])
            print("Conversation timing:", [(r["phase"], r["elapsed_ms"]) for r in records if r["kind"] == "conversation_task" and r["phase"] in {"first_delta", "complete"}])
            desktop_tools = [
                r for r in records
                if r["kind"] == "desktop_tool" and r["phase"] == "complete"
            ]
            print("Desktop tools:", [
                (r["metrics"].get("tool"), r["elapsed_ms"], r["metrics"].get("dispatched"),
                 r["metrics"].get("pending"), r["metrics"].get("blocked"))
                for r in desktop_tools
            ])
            log = status.split("== 应用日志", 1)[-1]
            actions = []
            for line in log.splitlines():
                if line in {"智能体 · 调用", "智能体 · 结果", "已停止"}:
                    actions.append(line)
                elif actions and actions[-1] in {"智能体 · 调用", "智能体 · 结果", "已停止"}:
                    actions[-1] += " " + line[:180]
            print("Tool sequence:", [entry for entry in actions if entry.startswith("智能体 · 调用") or entry.startswith("智能体 · 结果") or entry.startswith("已停止")])
            assert seen and replies[0] and replies[1], "Browser or reply missing"
            assert all("BLUE 42" in r[-1] for r in replies), "Verified browser code was not carried into the follow-up"
            assert any(r["kind"] == "screen_read" and r["phase"] == "observed" for r in records), "No visible page read was recorded"
            assert any(r["kind"] == "conversation_task" and r["phase"] == "complete" and r["metrics"].get("ok") for r in records), "Historical follow-up did not use the read-only conversation lane"
            assert conversation_requests, "The follow-up did not issue a conversation model request"
            follow_up = conversation_requests[-1]["metrics"]
            assert follow_up.get("history_messages", 0) >= 2, "Follow-up did not include the completed task as real history messages"
            assert follow_up.get("history_bytes", 0) > 0, "Follow-up history payload was empty"
            assert len(agent_tasks) == 1, f"Historical follow-up started {len(agent_tasks)} desktop agent tasks instead of reusing one"
            assert agent_requests, "The browser task did not issue a model request"
            assert all(r["metrics"].get("tools", 999) <= 20 for r in agent_requests), "A read-only browser task used the full desktop tool catalog"
            assert all(r["metrics"].get("schema_bytes", 10_000) < 10_000 for r in agent_requests), "Browser task sent the full tool schema"
            assert "176,716" not in log and "176,717" not in log, "Previous Calculator pixels leaked into the browser observation"
            assert desktop_tools, "Desktop tool telemetry was not recorded"
            for record in desktop_tools:
                telemetry = record["metrics"]
                assert isinstance(telemetry.get("tool"), str) and telemetry["tool"] != "other", "Desktop tool category was missing"
                assert isinstance(telemetry.get("dispatched"), bool), "Desktop tool dispatch state was missing"
                assert isinstance(telemetry.get("pending"), bool), "Desktop tool pending state was missing"
                assert isinstance(telemetry.get("blocked"), bool), "Desktop tool blocking state was missing"
                assert not ({"args", "query", "url", "text", "raw_name"} & telemetry.keys()), "Desktop tool telemetry leaked call content"
                assert url not in json.dumps(telemetry), "Desktop tool telemetry leaked the fixture URL"
    finally:
        server.shutdown()
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
