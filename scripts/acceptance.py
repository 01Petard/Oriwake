#!/usr/bin/env python3
"""Unified acceptance entry: one command, one JSON result, every scenario.

Each scenario is one complete task judged on the same five things:
  verdict      pass / fail / error
  outcome      the app's own terminal state (completed, partial, waiting_user,
               needs_review, taken_over, failed)
  cost         wall time, model round trips, desktop tool calls
  artifact     what the user actually received, read back from disk
  evidence     the verified line that proves it, or the reason it failed

Scenarios that run through the agent also emit a task record from the app
itself (WALI_ACCEPTANCE_LOG), so the outcome here is the product's own
decision rather than the runner's guess.
"""

import argparse
import json
import signal
import threading
import time
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parent.parent
BUNDLE = ROOT / "dist/WaLi-Skydive.app"
APP = BUNDLE / "Contents/MacOS/wali-skydive"
# The app reads this once per LaunchServices start (see launch_request.rs).
REQUEST = Path("/tmp/wali-skydive-request.json")

CALCULATOR_GOAL = (
    "打开计算器，在计算器里计算 888*199+4 并读取主显示区结果。"
    "只用辅助功能和键盘，不要调用截图或看屏，不打开其它应用。"
)

SCENARIOS = [
    {
        "id": "calculator",
        "title": "计算器读回主显示区",
        "mode": "task",
        "args": ["--run", "{report}", CALCULATOR_GOAL],
        "expect": "计算器显示结果：888*199+4 = 176716",
        "timeout": 110,
    },
    {
        "id": "browser-read",
        "title": "Chrome 读屏与滚动",
        "mode": "fixture",
        "fixture": "read",
        "args": ["--check-screen-read", "{url}"],
        "expect": "WALI LIVE BETA",
        "timeout": 110,
    },
    {
        "id": "chrome-focus",
        "title": "Chrome 焦点变化后重定位",
        "mode": "fixture",
        "fixture": "focus",
        "args": ["--check-focus-observation", "{url}"],
        "expect": "Chrome stable fresh observation",
        "timeout": 110,
    },
    {
        "id": "browser-excel",
        "title": "浏览器内容写入 Excel",
        "mode": "fixture",
        "fixture": "excel",
        "args": ["--check-browser-excel", "{url}"],
        "expect": "WALI EXCEL 42",
        "timeout": 110,
    },
    {
        "id": "window-binding",
        "title": "多窗口目标绑定（切换文档/同名窗口/恢复）",
        "mode": "command",
        "args": ["--check-window-binding", "{fixture_app}"],
        "expect": "窗口绑定验证通过",
        "timeout": 120,
    },
    {
        "id": "office-window-binding",
        "title": "真实 Excel 双工作簿窗口绑定（切换/重绑/恢复）",
        "mode": "command",
        "args": ["--check-office-window-binding"],
        "expect": "Office 窗口绑定验证通过",
        "timeout": 120,
    },
    {
        "id": "ppt-open",
        "title": "PowerPoint 定向启动",
        "mode": "command",
        "args": ["--check-open-powerpoint"],
        "expect": None,
        "timeout": 80,
    },
    {
        "id": "excel-edit",
        "title": "已有 Excel 美化表头并保留公式",
        "mode": "command",
        "args": ["--check-excel-edit"],
        "expect": "美化工作表 明细 表头",
        "artifact_prefix": "WALI_EDITED_FILE ",
        "timeout": 80,
    },
    {
        "id": "ppt-saved",
        "title": "生成 PPT 保存后重开核验",
        "mode": "command",
        "args": ["--check-presentation"],
        "expect": "重开核验",
        "artifact_prefix": "WALI_DECK_FILE ",
        "timeout": 80,
    },
    {
        "id": "word-document",
        "title": "生成 Word 文档保存后重开核验",
        "mode": "command",
        "args": ["--check-word-document"],
        "expect": "Word 文档创建并重开核验通过",
        "artifact_prefix": "WALI_WORD_FILE ",
        "artifact_kind": "word",
        "timeout": 80,
    },
    {
        "id": "vision-standard",
        "title": "通用视觉：标准控件目标",
        "mode": "command",
        "args": ["--check-vision-targets", "{vision_fixture}", "standard"],
        "expect": "标准控件目标验证通过",
        "timeout": 100,
    },
    {
        "id": "vision-canvas",
        "title": "通用视觉：自绘画布 OCR 目标（含遮挡）",
        "mode": "command",
        "args": ["--check-vision-targets", "{vision_fixture}", "canvas"],
        "expect": "通用视觉与目标重定位验证通过",
        "timeout": 100,
    },
    {
        "id": "vision-dynamic",
        "title": "通用视觉：动态目标移动/遮挡/窗口移动后重定位",
        "mode": "command",
        "args": ["--check-vision-targets", "{vision_fixture}", "dynamic"],
        "expect": "动态目标验证通过",
        "timeout": 120,
    },
    {
        "id": "browser-sources",
        "title": "浏览器来源追踪（多标签/登录态/冲突/重定位/下载同名）",
        "mode": "fixture",
        "fixture": "sources",
        "args": ["--check-browser-sources", "{url}"],
        "expect": "浏览器来源追踪验证通过",
        "timeout": 120,
    },
    {
        "id": "realtime-voice",
        "title": "实时语音连续会话与连续视觉（真实麦克风/原生音频/打断/意图闸门）",
        "mode": "command",
        "args": ["--check-realtime-voice", "{gateway}"],
        "expect": "实时语音与连续视觉验证通过",
        "timeout": 90,
    },
    {
        "id": "guidance",
        "title": "中文交互控制（只指引不点击/清除标注/接续执行/打断朗读/停止任务/重新开始/独立控制）",
        "mode": "command",
        "args": ["--check-guidance", "{vision_fixture}"],
        "expect": "交互控制与引导验证通过",
        "timeout": 100,
    },
    {
        "id": "reading-flow",
        "title": "连续朗读（断句清理 / 首音延迟 / 并行预取合成 / 无间断播放）",
        "mode": "command",
        "args": ["--check-reading-flow"],
        "expect": "连续朗读验证通过",
        "timeout": 120,
    },
    {
        "id": "chinese-adaptation",
        "title": "中国应用与模型适配矩阵（中文控件/拼音输入/弹窗/文件回读/网络波动，按模型×应用版本×系统版本记录）",
        "mode": "command",
        "args": ["--check-chinese-adaptation", "{ime_fixture}", "{report}"],
        "expect": "中国应用与模型适配矩阵验收通过",
        "timeout": 160,
    },
    {
        "id": "dataflow",
        "title": "数据流与留存清单、安装生命周期与脱敏诊断（首次安装/权限不足/升级/回滚/删除历史/诊断导出/同一合同）",
        "mode": "command",
        "args": ["--check-dataflow", "{dataflow_dir}"],
        "expect": "数据流与留存清单验收通过",
        "timeout": 60,
    },
    {
        "id": "excel-cells",
        "title": "已有 Excel 单元格/公式/数字格式编辑",
        "mode": "command",
        "args": ["--check-excel-cells"],
        "expect": "已编辑工作表 汇总 的 5 个单元格",
        "artifact_prefix": "WALI_EDITED_FILE ",
        "artifact_kind": "cells",
        "timeout": 80,
    },
]

ROWS = "".join(
    f'<p style="height:96px">WALI FIXTURE ALPHA ROW {index:03}</p>'
    for index in range(1, 100)
)

# Fixture pages declare zh-CN: Chrome would otherwise pop its own "translate
# this page?" window in front of the page, which is not the window under test.
READ_PAGE = (
    '<html lang="zh-CN"><head><meta charset="utf-8"><title>WALI FIXTURE ALPHA</title></head>'
    '<body style="font:bold 34px Arial;margin:40px;color:black;background:white">'
    '<h1>WALI FIXTURE ALPHA</h1><p id="live">WALI LIVE ALPHA</p>' + ROWS +
    '<script>const poll=setInterval(async()=>{'
    'const r=await fetch("/phase");'
    'if(await r.text()==="beta"){document.getElementById("live").textContent="WALI LIVE BETA";'
    'clearInterval(poll)}},120);</script></body></html>'
).encode("utf-8")

FOCUS_PAGE = b"""<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>WaLi focus fixture</title>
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

EXCEL_PAGE = b"""<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>Browser delivery fixture</title>
<body style="font:bold 48px Arial;color:black;background:white;margin:60px">
<p>WALI EXCEL 42</p><p>WALI EXCEL 42</p></html>"""


def source_page(title, lines):
    body = "".join(f"<p>{line}</p>" for line in lines)
    return (
        f'<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>{title}</title>'
        f'<body style="font:bold 30px Arial;color:black;background:white;margin:50px">'
        f"{body}</body></html>"
    ).encode("utf-8")


def make_fixture(kind):
    state = {"phase": False, "requested": 0, "events": [], "tabs": [], "session": os.urandom(6).hex()}

    class Handler(BaseHTTPRequestHandler):
        def body(self, payload, status=200, ctype="text/html; charset=utf-8"):
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(payload)

        def do_GET(self):
            url = urlparse(self.path)
            query = parse_qs(url.query)
            if url.path == "/phase":
                payload = b"beta" if state["phase"] else b"alpha"
                return self.body(payload, ctype="text/plain")
            if url.path == "/advance":
                state["phase"] = True
                return self.body(b"", 204)
            if url.path == "/focus-request":
                return self.body(str(state["requested"]).encode(), ctype="text/plain")
            if url.path == "/focus":
                state["requested"] = max(state["requested"], int(query["step"][0]))
                status = 204 if len(state["events"]) >= state["requested"] else 409
                return self.body(b"", status)
            if url.path == "/focus-event":
                state["events"].append((int(query["step"][0]), query["id"][0]))
                return self.body(b"", 204)
            if url.path == "/tab":
                state["tabs"].append(int(query["step"][0]))
                return self.body(b"", 204)
            if kind == "sources":
                mutated = state["phase"]
                if url.path in ("/", "/search"):
                    page = source_page("WALI 搜索索引", ["WALI 搜索索引", "来源甲 / 来源乙"])
                elif url.path == "/source-a":
                    page = source_page(
                        "WALI 来源甲",
                        ["来源甲专属标记", "版本：3.3" if mutated else "版本：3.2", "价格：199 元"],
                    )
                elif url.path == "/source-b":
                    page = source_page(
                        "WALI 来源乙",
                        ["来源乙专属标记", "版本：3.2", "价格：219 元"],
                    )
                elif url.path == "/mutate":
                    state["phase"] = True
                    return self.body(b"", 204)
                elif url.path == "/member":
                    cookie = self.headers.get("Cookie", "")
                    if f"session={state['session']}" in cookie:
                        page = source_page("WALI 会员资料", ["会员专属内容", "会员价：219 元"])
                    else:
                        page = source_page("WALI 登录", ["请先登录后查看会员内容"])
                elif url.path == "/login":
                    self.send_response(302)
                    self.send_header("Set-Cookie", f"session={state['session']}; Path=/")
                    self.send_header("Location", "/member")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                else:
                    return self.body(b"not found", 404, "text/plain")
                return self.body(page)
            page = {"read": READ_PAGE, "focus": FOCUS_PAGE, "excel": EXCEL_PAGE}[kind]
            return self.body(page)

        def log_message(self, *_args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"http://127.0.0.1:{server.server_port}/", state


def build_window_fixture():
    """Compile the three-window AppKit fixture, caching it by source mtime.

    The fixture owns the target window, a second document window and an
    optional same-titled duplicate. WaLi reads them through the same AX path
    used in production, while the fixture counts key events actually
    delivered, so a refused action is proven undelivered.
    """
    source = ROOT / "scripts/window_fixture.swift"
    root = Path(tempfile.gettempdir()) / "wali-window-fixture-app"
    bundle = root / "WaliWindowFixture.app"
    binary = bundle / "Contents/MacOS/WaliWindowFixture"
    fresh = binary.exists() and binary.stat().st_mtime >= source.stat().st_mtime
    if not fresh:
        shutil.rmtree(root, ignore_errors=True)
        (bundle / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
        (bundle / "Contents/Info.plist").write_text(
            """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>cn.xiaofuge.waliwindowfixture</string>
  <key>CFBundleName</key><string>WaliWindowFixture</string>
  <key>CFBundleExecutable</key><string>WaliWindowFixture</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"""
        )
        subprocess.run(
            ["swiftc", "-O", "-o", str(binary), str(source), "-framework", "AppKit"],
            check=True,
            timeout=240,
            capture_output=True,
            text=True,
        )
        subprocess.run(
            ["codesign", "--force", "--sign", "-", str(bundle)],
            check=True,
            timeout=60,
            capture_output=True,
            text=True,
        )
    if not binary.exists():
        raise RuntimeError("窗口夹具未生成；需要 Xcode 命令行工具中的 swiftc")
    return bundle



def build_ime_fixture():
    """Compile the Chinese Pinyin/modal fixture app (AppKit + Carbon)."""
    source = ROOT / "scripts/ime_fixture.swift"
    root = Path(tempfile.gettempdir()) / "wali-ime-fixture-app"
    bundle = root / "WaliImeFixture.app"
    binary = bundle / "Contents/MacOS/WaliImeFixture"
    fresh = binary.exists() and binary.stat().st_mtime >= source.stat().st_mtime
    if not fresh:
        shutil.rmtree(root, ignore_errors=True)
        (bundle / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
        (bundle / "Contents/Info.plist").write_text(
            """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>cn.xiaofuge.waliimefixture</string>
  <key>CFBundleName</key><string>WaliImeFixture</string>
  <key>CFBundleExecutable</key><string>WaliImeFixture</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"""
        )
        subprocess.run(
            [
                "swiftc", "-O", "-o", str(binary), str(source),
                "-framework", "AppKit", "-framework", "Carbon",
            ],
            check=True,
            timeout=240,
            capture_output=True,
            text=True,
        )
        subprocess.run(
            ["codesign", "--force", "--sign", "-", str(bundle)],
            check=True,
            timeout=60,
            capture_output=True,
            text=True,
        )
    if not binary.exists():
        raise RuntimeError("中文输入夹具未生成；需要 Xcode 命令行工具中的 swiftc")
    return bundle

def build_vision_fixture():
    """Compile the three-mode AppKit visual fixture (standard/canvas/dynamic)."""
    source = ROOT / "scripts/vision_fixture.swift"
    root = Path(tempfile.gettempdir()) / "wali-vision-fixture-app"
    bundle = root / "WaliVisionFixture.app"
    binary = bundle / "Contents/MacOS/WaliVisionFixture"
    fresh = binary.exists() and binary.stat().st_mtime >= source.stat().st_mtime
    if not fresh:
        shutil.rmtree(root, ignore_errors=True)
        (bundle / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
        (bundle / "Contents/Info.plist").write_text(
            """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>cn.xiaofuge.walivisionfixture</string>
  <key>CFBundleName</key><string>WaliVisionFixture</string>
  <key>CFBundleExecutable</key><string>WaliVisionFixture</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"""
        )
        subprocess.run(
            ["swiftc", "-O", "-o", str(binary), str(source), "-framework", "AppKit"],
            check=True,
            timeout=240,
            capture_output=True,
            text=True,
        )
        subprocess.run(
            ["codesign", "--force", "--sign", "-", str(bundle)],
            check=True,
            timeout=60,
            capture_output=True,
            text=True,
        )
    if not binary.exists():
        raise RuntimeError("视觉夹具未生成；需要 Xcode 命令行工具中的 swiftc")
    return bundle


def read_jsonl(path):
    if not path.exists():
        return []
    rows = []
    for line in path.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return rows


def cost(records):
    model = sum(r["kind"] == "agent_model" and r["phase"] == "request" for r in records)
    desktop = sum(r["kind"] == "desktop_tool" and r["phase"] == "begin" for r in records)
    return {"model_requests": model, "desktop_tool_calls": desktop}


def verify_workbook_content(path):
    """Independent read-back of a saved workbook, using only zipfile here."""
    try:
        with zipfile.ZipFile(path) as workbook:
            shared = workbook.read("xl/sharedStrings.xml").decode()
            sheet = workbook.read("xl/worksheets/sheet1.xml").decode()
            return "WALI EXCEL 42" in shared and 'r="A2"' in sheet and 'r="B2"' in sheet
    except (KeyError, zipfile.BadZipFile):
        return False


def verify_edited_workbook(path):
    """Check the beautified workbook the same way a user's Excel would."""
    try:
        with zipfile.ZipFile(path) as book:
            names = book.namelist()
            styles = book.read("xl/styles.xml").decode()
            workbook = book.read("xl/workbook.xml").decode()
            first = book.read("xl/worksheets/sheet1.xml").decode()
            second = book.read("xl/worksheets/sheet2.xml").decode()
    except (KeyError, zipfile.BadZipFile):
        return False, "工作簿无法读取"
    for open_tag, close_tag, item in (
        ("<fonts ", "</fonts>", "<font>"),
        ("<fills ", "</fills>", "<fill>"),
        ("<cellXfs ", "</cellXfs>", "<xf "),
    ):
        if open_tag not in styles or close_tag not in styles:
            return False, f"样式表缺少 {open_tag}"
        segment = styles[styles.index(open_tag):styles.index(close_tag)]
        declared = int(segment[segment.index('count="') + 7:].split('"')[0])
        if declared != segment.count(item):
            return False, f"{open_tag} 声明 {declared} 项但实际 {segment.count(item)} 项"
    if "明细" not in workbook or "汇总" not in workbook:
        return False, "工作表名称缺失"
    if "<f>" not in second:
        return False, "目标工作表公式丢失"
    if 's="' not in second.split("<row ", 2)[1]:
        return False, "表头未套用新样式"
    if "<f>" not in first:
        return False, "其他工作表的公式被破坏"
    return True, f"{len(names)} 个条目 · 公式保留 · 表头已套样式"


def verify_deck(path):
    """Reopen a saved deck and check page count and real slide text."""
    try:
        with zipfile.ZipFile(path) as deck:
            presentation = deck.read("ppt/presentation.xml").decode()
            slide = deck.read("ppt/slides/slide1.xml").decode()
    except (KeyError, zipfile.BadZipFile):
        return False, "演示文稿无法读取"
    pages = presentation.count("<p:sldId ")
    if pages != 2:
        return False, f"页数读回为 {pages}"
    if "用英语打招呼" not in slide or "Hello!" not in slide:
        return False, "首页标题或正文缺失"
    return True, f"{pages} 页 · 标题与正文读回一致"


def verify_edited_cells(path):
    """Independently read back an edit_excel copy with zipfile only."""
    try:
        with zipfile.ZipFile(path) as book:
            styles = book.read("xl/styles.xml").decode()
            workbook = book.read("xl/workbook.xml").decode()
            first = book.read("xl/worksheets/sheet1.xml").decode()
            second = book.read("xl/worksheets/sheet2.xml").decode()
    except (KeyError, zipfile.BadZipFile):
        return False, "工作簿无法读取"
    for open_tag, close_tag, item in (
        ("<fonts ", "</fonts>", "<font>"),
        ("<fills ", "</fills>", "<fill>"),
        ("<cellXfs ", "</cellXfs>", "<xf "),
    ):
        if open_tag not in styles or close_tag not in styles:
            return False, f"样式表缺少 {open_tag}"
        segment = styles[styles.index(open_tag):styles.index(close_tag)]
        declared = int(segment[segment.index('count="') + 7:].split('"')[0])
        if declared != segment.count(item):
            return False, f"{open_tag} 声明 {declared} 项但实际 {segment.count(item)} 项"
    if "汇总" not in workbook or "明细" not in workbook:
        return False, "工作表名称缺失"
    if "<f>B2+B3</f>" not in first or "<f>SUM(B2:B3)</f>" not in first:
        return False, "新增或原有公式缺失"
    if "含 &lt;特殊字符&gt; &amp; 说明" not in first:
        return False, "文本转义后读回不符"
    if "<v>12.5</v>" not in first or 't="b"' not in first:
        return False, "数值或布尔值读回不符"
    if 'formatCode="0.00"' not in styles or 'formatCode="0.00%"' not in styles:
        return False, "数字格式未写入样式表"
    if "<f>A2*2</f>" not in second:
        return False, "其他工作表公式被破坏"
    return True, "单元格值/公式/数字格式读回一致 · 其他工作表未改动"


def verify_word_doc(path):
    """Independently read back a saved .docx with zipfile only."""
    try:
        with zipfile.ZipFile(path) as doc:
            body = doc.read("word/document.xml").decode()
            styles = doc.read("word/styles.xml").decode()
            types = doc.read("[Content_Types].xml").decode()
    except (KeyError, zipfile.BadZipFile):
        return False, "Word 文档无法读取"
    if "wordprocessingml.document.main" not in types:
        return False, "内容类型缺少主文档声明"
    if '<w:pStyle w:val="Title"/>' not in body or "季度工作汇报" not in body:
        return False, "标题段落缺失"
    if "本季度完成三条验收场景" not in body or "下季度继续补齐 Word 与 Excel 编辑" not in body:
        return False, "正文段落缺失"
    if body.count("<w:p>") != 3:
        return False, f"段落数读回为 {body.count('<w:p>')}"
    if 'w:styleId="Title"' not in styles:
        return False, "样式表缺少 Title 样式"
    return True, "3 段 · 标题样式与正文读回一致"


def verify_artifact(stdout, artifact_kind=None):
    """Read back whatever file the scenario says it delivered."""
    for prefix, default_kind in (
        ("WALI_EXCEL_FILE ", "excel"),
        ("WALI_EDITED_FILE ", "edited"),
        ("WALI_DECK_FILE ", "deck"),
        ("WALI_WORD_FILE ", "word"),
    ):
        for line in stdout.splitlines():
            if not line.startswith(prefix):
                continue
            path = Path(json.loads(line[len(prefix):]))
            kind = artifact_kind or default_kind
            if kind == "excel":
                ok = path.is_file() and verify_workbook_content(path)
                detail = "工作簿含网页文本与来源链接" if ok else "工作簿内容不匹配"
            elif kind == "edited":
                ok, detail = verify_edited_workbook(path) if path.is_file() else (False, "文件不存在")
            elif kind == "cells":
                ok, detail = verify_edited_cells(path) if path.is_file() else (False, "文件不存在")
            elif kind == "word":
                ok, detail = verify_word_doc(path) if path.is_file() else (False, "文件不存在")
            else:
                ok, detail = verify_deck(path) if path.is_file() else (False, "文件不存在")
            path.unlink(missing_ok=True)
            try:
                path.parent.rmdir()
            except OSError:
                pass
            return {"path": str(path), "kind": kind, "verified": ok, "detail": detail}
    return None


def app_pids():
    try:
        out = subprocess.run(
            ["pgrep", "-x", "wali-skydive"], capture_output=True, text=True, timeout=5
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return set()
    return {int(part) for part in out.split() if part.isdigit()}


def launch_through_services(args, env, timeout, capture):
    """Run the app the way a user does, through LaunchServices.

    A directly spawned child is attributed to the calling terminal or IDE for
    Accessibility, so the app's own grant is never consulted. `open` gives it
    its own identity; argv, log paths and stdout travel through the one-shot
    request file. Returns None when LaunchServices does not pick it up.
    """
    REQUEST.unlink(missing_ok=True)
    REQUEST.write_text(
        json.dumps({"args": args, "env": env, "stdout": str(capture)}, ensure_ascii=False)
    )
    os.chmod(REQUEST, 0o600)
    before = app_pids()
    try:
        subprocess.run(
            ["/usr/bin/open", "-n", str(BUNDLE)],
            capture_output=True,
            text=True,
            timeout=20,
            check=True,
        )
    except (OSError, subprocess.SubprocessError):
        REQUEST.unlink(missing_ok=True)
        return None
    deadline = time.monotonic() + 20
    pid = None
    while time.monotonic() < deadline and REQUEST.exists():
        fresh = app_pids() - before
        if fresh:
            pid = max(fresh)
            break
        time.sleep(0.2)
    if pid is None:
        if not REQUEST.exists():
            # Consumed but exited before a second poll: treat as finished.
            text = capture.read_text(errors="replace") if capture.exists() else ""
            return {"code": 0, "stdout": text, "stderr": "", "timed_out": False}
        REQUEST.unlink(missing_ok=True)
        return None
    while time.monotonic() < deadline + timeout:
        if pid not in app_pids():
            break
        time.sleep(0.2)
    else:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        return {"code": -1, "stdout": capture.read_text(errors="replace") if capture.exists() else "", "stderr": "", "timed_out": True}
    text = capture.read_text(errors="replace") if capture.exists() else ""
    return {"code": 1 if "panicked" in text else 0, "stdout": text, "stderr": "", "timed_out": False}


def run_one(spec, outcome_log):
    work = Path(tempfile.mkdtemp(prefix=f"wali-accept-{spec['id']}-"))
    perf = work / "performance.jsonl"
    accept = work / "acceptance.jsonl"
    report = work / "report.txt"
    dataflow_dir = (
        Path(tempfile.mkdtemp(prefix="wali-dataflow-"))
        if any("{dataflow_dir}" in item for item in spec["args"])
        else None
    )
    server = state = None
    started = time.monotonic()
    try:
        if spec["mode"] == "fixture":
            server, url, state = make_fixture(spec["fixture"])
        fixture_app = (
            str(build_window_fixture())
            if any("{fixture_app}" in item for item in spec["args"])
            else ""
        )
        vision_fixture = (
            str(build_vision_fixture())
            if any("{vision_fixture}" in item for item in spec["args"])
            else ""
        )
        ime_fixture = (
            str(build_ime_fixture())
            if any("{ime_fixture}" in item for item in spec["args"])
            else ""
        )
        args = [
            item.format(
                report=str(report),
                url=(state and url) or "",
                fixture_app=fixture_app,
                vision_fixture=vision_fixture,
                ime_fixture=ime_fixture,
                gateway=str(ROOT / "scripts/realtime_gateway.py"),
                dataflow_dir=str(dataflow_dir or ""),
            )
            for item in spec["args"]
        ]
        env = dict(
            os.environ,
            WALI_PERF_LOG=str(perf),
            WALI_ACCEPTANCE_LOG=str(accept),
        )
        extra = {"WALI_PERF_LOG": str(perf), "WALI_ACCEPTANCE_LOG": str(accept)}
        capture = work / "output.txt"
        launched = launch_through_services(args, extra, spec["timeout"], capture)
        if launched is not None:
            launcher = "launchservices"
            code, stdout, stderr = launched["code"], launched["stdout"], launched["stderr"]
            timed_out = launched["timed_out"]
        else:
            launcher = "direct"
            try:
                completed = subprocess.run(
                    [str(APP), *args],
                    env=env,
                    timeout=spec["timeout"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    check=False,
                )
                code, stdout, stderr = completed.returncode, completed.stdout, completed.stderr
                timed_out = False
            except subprocess.TimeoutExpired as expired:
                code, timed_out = -1, True
                stdout = expired.stdout or ""
                stderr = expired.stderr or ""
                if isinstance(stdout, bytes):
                    stdout = stdout.decode("utf-8", "replace")
                if isinstance(stderr, bytes):
                    stderr = stderr.decode("utf-8", "replace")
        wall = int((time.monotonic() - started) * 1000)
        combined = stdout + "\n" + stderr
        outputs = read_jsonl(perf)
        outcomes = read_jsonl(accept)
        outcome = outcomes[-1] if outcomes else None
        for record in outcomes:
            outcome_log.write(json.dumps({"scenario": spec["id"], **record}, ensure_ascii=False) + "\n")

        artifact = (
            verify_artifact(stdout, spec.get("artifact_kind"))
            if spec.get("artifact_prefix") or spec["mode"] == "fixture"
            else None
        )

        # A task run is judged by the app's own terminal state, not by exit code.
        if spec["mode"] == "task":
            passed = outcome is not None and outcome["outcome"] == "completed"
            if passed and spec["expect"] and report.exists():
                passed = spec["expect"] in report.read_text()
        else:
            passed = code == 0
            if spec.get("artifact_prefix"):
                passed = passed and bool(artifact and artifact["verified"])

        if spec["mode"] == "fixture":
            if spec["fixture"] == "excel":
                passed = passed and bool(artifact and artifact["verified"])
            elif spec["fixture"] == "focus":
                passed = passed and [(1, "first"), (2, "second"), (3, "first")] == state["events"]
                passed = passed and state["tabs"] == [3]
            elif spec["fixture"] == "read":
                passed = passed and state["phase"]

        evidence_line = None
        for line in combined.splitlines():
            if spec["expect"] and spec["expect"] in line:
                evidence_line = line.strip()[:200]
                break
        if report.exists() and spec["mode"] == "task":
            for line in report.read_text().splitlines():
                if spec["expect"] and spec["expect"] in line:
                    evidence_line = line.strip()[:200]
                    break

        if spec["mode"] == "command" and spec.get("expect") and evidence_line is None:
            passed = False
        if spec["mode"] == "command" and spec.get("expect") and evidence_line is None:
            passed = False
        verdict = "error" if timed_out else ("pass" if passed else "fail")
        failure = None
        if verdict != "pass":
            reason = None
            for line in combined.splitlines():
                if line.strip().startswith("panicked") or "assertion" in line.lower():
                    reason = line.strip()[:300]
            if timed_out:
                reason = f"超时 {spec['timeout']}s"
            elif reason is None:
                tail = [line for line in combined.splitlines() if line.strip()]
                reason = tail[-1][:300] if tail else f"退出码 {code}"
            failure = reason
        return {
            "id": spec["id"],
            "title": spec["title"],
            "mode": spec["mode"],
            "launcher": launcher,
            "verdict": verdict,
            "outcome": outcome["outcome"] if outcome else None,
            "duration_ms": outcome["duration_ms"] if outcome else wall,
            "wall_ms": wall,
            "artifact": artifact,
            "evidence": evidence_line,
            "failure": failure,
            **cost(outputs),
        }
    finally:
        if dataflow_dir is not None:
            shutil.rmtree(dataflow_dir, ignore_errors=True)
        if server is not None:
            server.shutdown()
            server.server_close()


def percentile(values, q):
    if not values:
        return None
    ordered = sorted(values)
    index = min(len(ordered) - 1, max(0, int(round(q * (len(ordered) - 1)))))
    return ordered[index]


def summarize(results):
    total = len(results)
    passed = [r for r in results if r["verdict"] == "pass"]
    durations = [r["duration_ms"] for r in passed]
    return {
        "total": total,
        "passed": len(passed),
        "pass_rate": round(len(passed) / total, 3) if total else 0.0,
        "pass_duration_ms": {
            "p50": percentile(durations, 0.5),
            "p95": percentile(durations, 0.95),
        },
        "model_requests_total": sum(r["model_requests"] for r in results),
        "desktop_tool_calls_total": sum(r["desktop_tool_calls"] for r in results),
        "outcomes": {r["id"]: r["outcome"] for r in results},
    }


def environment():
    def capture(command):
        try:
            return subprocess.run(command, text=True, capture_output=True, timeout=10).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            return ""
    return {
        "os": capture(["sw_vers", "-productVersion"]),
        "arch": capture(["uname", "-m"]),
        "commit": capture(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"]),
        "dirty": bool(capture(["git", "-C", str(ROOT), "status", "--porcelain"])),
        "app": str(APP),
        "app_mtime": int(APP.stat().st_mtime) if APP.exists() else None,
        "python": sys.version.split()[0],
    }


def main():
    parser = argparse.ArgumentParser(description="WaLi-Skydive 统一验收入口")
    parser.add_argument("--only", help="逗号分隔的场景 id")
    parser.add_argument("--repeat", type=int, default=1, help="同一版本重复次数")
    parser.add_argument("--out", default=str(ROOT / "acceptance-report.json"))
    args = parser.parse_args()

    if not APP.exists():
        raise SystemExit(f"找不到应用：{APP}，请先运行 scripts/build.sh")

    wanted = set(filter(None, (args.only or "").split(",")))
    scenarios = [s for s in SCENARIOS if not wanted or s["id"] in wanted]
    unknown = wanted - {s["id"] for s in SCENARIOS}
    if unknown:
        raise SystemExit(f"未知场景：{', '.join(sorted(unknown))}")

    outcome_log = Path(tempfile.mkdtemp(prefix="wali-accept-log-")) / "outcomes.jsonl"
    results = []
    with outcome_log.open("w") as sink:
        for attempt in range(args.repeat):
            for spec in scenarios:
                result = run_one(spec, sink)
                result["attempt"] = attempt + 1
                results.append(result)
                mark = {"pass": "PASS", "fail": "FAIL", "error": "ERR "}[result["verdict"]]
                print(
                    f"{mark} {result['id']:<14} outcome={result['outcome'] or '-':<12}"
                    f" {result['duration_ms']:>6}ms model={result['model_requests']}"
                    f" desktop={result['desktop_tool_calls']}"
                    + (f" failure={result['failure']}" if result["failure"] else "")
                )

    report = {
        "generated_at_ms": int(time.time() * 1000),
        "environment": environment(),
        "summary": summarize(results),
        "results": results,
    }
    Path(args.out).write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    summary = report["summary"]
    print(
        f"\n{summary['passed']}/{summary['total']} 通过 · "
        f"成功样本 P50 {summary['pass_duration_ms']['p50']}ms · "
        f"P95 {summary['pass_duration_ms']['p95']}ms → {args.out}"
    )
    return 0 if summary["passed"] == summary["total"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
