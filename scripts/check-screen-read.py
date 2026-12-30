#!/usr/bin/env python3
# [INPUT]: 应用包、Chrome 和本机测试页。
# [OUTPUT]: 核对当前页面的读取与滚动结果。
# [POS]: 通过已打包的 Oriwake 验证原生操作。
# [PROTOCOL]: Update this header on change, then check AGENTS.md
"""Run the packaged, native Chrome reading/scrolling regression on local data."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse


def main():
    focus_check = sys.argv[1:] == ["--focus"]
    excel_check = sys.argv[1:] == ["--excel"]
    ppt_check = sys.argv[1:] == ["--ppt"]
    if sys.argv[1:] and not (focus_check or excel_check or ppt_check):
        raise SystemExit("Usage: check-screen-read.py [--focus | --excel | --ppt]")
    app = Path(__file__).resolve().parent.parent / "dist/Oriwake.app/Contents/MacOS/oriwake"
    positions = []
    phase = threading.Event()
    focus_events = []
    tabs = []
    tab_seen = threading.Event()
    requested_focus = 0
    rows = "".join(
        f'<p style="height:96px">WALI FIXTURE ALPHA ROW {index:03}</p>'
        for index in range(1, 100)
    )
    fixture = (
        '<html><head><meta charset="utf-8"><title>WALI FIXTURE ALPHA</title></head>'
        '<body style="font:bold 34px Arial;margin:40px;color:black;background:white">'
        '<h1>WALI FIXTURE ALPHA</h1><p id="live">WALI LIVE ALPHA</p>' + rows
        + '<script>let timer;addEventListener("scroll",()=>{clearTimeout(timer);'
        'timer=setTimeout(()=>fetch("/telemetry?y="+scrollY),60)});'
        'let poll=setInterval(async()=>{const response=await fetch("/phase");'
        'if(await response.text()==="beta"){document.getElementById("live").textContent="WALI LIVE BETA";clearInterval(poll)}},120);'
        '</script></body></html>'
    ).encode("utf-8")
    focus_fixture = b"""<!doctype html><meta charset="utf-8"><title>Oriwake focus fixture</title>
<button id="first" autofocus>First fixture button</button>
<button id="second">Second fixture button</button>
<script>
let applied = 0;
const targets = ['first', 'second', 'first'];
document.addEventListener('keydown', event => {
    if (event.key === 'Tab') fetch('/tab?step=' + applied);
});
async function poll() {
    const response = await fetch('/focus-request');
    const step = Number(await response.text());
    if (step > applied) {
        const target = document.getElementById(targets[step - 1]);
        target.focus({preventScroll: true});
        if (document.activeElement === target) {
            applied = step;
            await fetch('/focus-event?step=' + step + '&id=' + target.id);
        }
    }
    setTimeout(poll, 40);
}
poll();
</script>"""

    class Fixture(BaseHTTPRequestHandler):
        def do_GET(self):
            nonlocal requested_focus
            url = urlparse(self.path)
            if focus_check:
                params = parse_qs(url.query)
                if url.path == "/focus":
                    step = int(params["step"][0])
                    requested_focus = max(requested_focus, step)
                    self.send_response(204 if len(focus_events) >= step else 409)
                    self.end_headers()
                    return
                if url.path == "/focus-request":
                    value = str(requested_focus).encode()
                    self.send_response(200)
                    self.send_header("Content-Length", str(len(value)))
                    self.send_header("Cache-Control", "no-store")
                    self.end_headers()
                    self.wfile.write(value)
                    return
                if url.path == "/focus-event":
                    focus_events.append((int(params["step"][0]), params["id"][0]))
                    self.send_response(204)
                    self.end_headers()
                    return
                if url.path == "/tab":
                    tabs.append(int(params["step"][0]))
                    tab_seen.set()
                    self.send_response(204)
                    self.end_headers()
                    return
            if url.path == "/advance":
                phase.set()
                self.send_response(204)
                self.end_headers()
                return
            if url.path == "/phase":
                value = b"beta" if phase.is_set() else b"alpha"
                self.send_response(200)
                self.send_header("Content-Length", str(len(value)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(value)
                return
            if url.path == "/telemetry":
                positions.append(float(parse_qs(url.query)["y"][0]))
                self.send_response(204)
                self.end_headers()
                return
            page = fixture
            if excel_check:
                page = b"""<!doctype html><meta charset="utf-8"><title>Browser delivery fixture</title>
                <body style="font:bold 48px Arial;color:black;background:white;margin:60px">
                <p>WALI EXCEL 42</p><p>WALI EXCEL 42</p></body>"""
            elif focus_check:
                page = focus_fixture
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(page)))
            self.end_headers()
            self.wfile.write(page)

        def log_message(self, *_args):
            pass

    with tempfile.TemporaryDirectory(prefix="wali-screen-check-") as directory:
        performance = Path(directory) / "performance.jsonl"
        server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            mode = "--check-focus-observation" if focus_check else "--check-screen-read"
            if excel_check:
                mode = "--check-browser-excel"
            if ppt_check:
                mode = "--check-browser-ppt"
            result = subprocess.run(
                [
                    str(app),
                    mode,
                    f"http://127.0.0.1:{server.server_port}/",
                ],
                timeout=75,
                env=dict(os.environ, WALI_PERF_LOG=str(performance)),
                check=False,
                text=True,
                stdout=subprocess.PIPE if excel_check else None,
            )
            if focus_check and result.returncode == 0:
                tab_seen.wait(2)
        finally:
            server.shutdown()
            server.server_close()
        if focus_check:
            print("Fixture focus changes:", focus_events, "Tab events:", tabs)
        else:
            print("Fixture scroll positions:", positions)
        if performance.exists():
            kinds = (
                {"desktop_observation", "desktop_tool"} if focus_check else
                {"screen_read", "window_ocr", "screen_snapshot", "ocr_warmup", "ocr_prefetch"}
            )
            for line in performance.read_text().splitlines():
                record = json.loads(line)
                if record["kind"] in kinds and record["phase"] != "end":
                    print(record["kind"], record["phase"], record["elapsed_ms"], "ms", record["metrics"])
        if excel_check:
            print(result.stdout, end="")
        if result.returncode:
            return result.returncode
        if excel_check:
            prefix = "WALI_EXCEL_FILE "
            file = Path(json.loads(next(
                line[len(prefix):] for line in result.stdout.splitlines() if line.startswith(prefix)
            )))
            assert file.parent.parent.resolve() == Path(tempfile.gettempdir()).resolve()
            assert file.parent.name.startswith("wali-doc-check-") and file.name == "桌面交付验证.xlsx"
            try:
                with zipfile.ZipFile(file) as workbook:
                    strings = workbook.read("xl/sharedStrings.xml").decode()
                    sheet = workbook.read("xl/worksheets/sheet1.xml").decode()
                assert "WALI EXCEL 42" in strings
                assert f"http://127.0.0.1:{server.server_port}/" in strings
                assert 'r="A2"' in sheet and 'r="B2"' in sheet
                print("Browser-to-Excel verified: observed text and source URL in the saved workbook")
            finally:
                file.unlink()
                file.parent.rmdir()
            return 0
        if focus_check:
            assert focus_events == [(1, "first"), (2, "second"), (3, "first")]
            assert tabs == [3], "Expected exactly one Tab, from the fresh model observation"
            return 0
        if ppt_check:
            return 0
        if not phase.is_set():
            raise AssertionError("The controlled webpage update was not exercised.")
        if len(positions) < 3 or positions[-1] <= positions[0] or positions[0] <= 0:
            raise AssertionError("The local page did not observe three meaningful scrolls.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
