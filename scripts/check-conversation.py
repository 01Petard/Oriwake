#!/usr/bin/env python3
# [INPUT]: 应用包和已配置模型。
# [OUTPUT]: 核对同一进程的多轮对话与继续回答。
# [POS]: 通过已打包的 Oriwake 验证原生操作。
# [PROTOCOL]: Update this header on change, then check AGENTS.md
"""Exercise model-backed dialogue turns and a bare continuation in one process."""
import json
import os
from pathlib import Path
import subprocess
import tempfile


def main():
    app = Path(__file__).resolve().parent.parent / "dist/Oriwake.app/Contents/MacOS/oriwake"
    tasks = [
        "测试代号 WALI-7 是什么？请只回复已记住。",
        "刚才的测试代号是什么？请只回复代号。",
        "继续",
    ]
    with tempfile.TemporaryDirectory(prefix="wali-dialogue-check-") as directory:
        report = Path(directory) / "report.txt"
        performance = Path(directory) / "performance.jsonl"
        result = subprocess.run(
            [str(app), "--run", str(report), *tasks],
            env=dict(os.environ, WALI_PERF_LOG=str(performance)),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            timeout=130,
            check=False,
        )
        if result.returncode:
            raise RuntimeError(f"Dialogue check exited {result.returncode}: {result.stderr[-600:]}")
        status = report.read_text()
        records = [json.loads(line) for line in performance.read_text().splitlines()]
        completions = [r for r in records if r["kind"] == "agent_task" and r["phase"] == "complete"]
        first = [r for r in records if r["kind"] == "agent_model" and r["phase"] == "first_delta"]
        print("Task status:", [line.strip() for line in status.splitlines() if line.startswith("   用时") or line.startswith("   超时")])
        print("Conversation completed:", [(r["metrics"]["ok"], r["elapsed_ms"]) for r in completions])
        print("First response:", [r["elapsed_ms"] for r in first])
        assert len(completions) == 3 and all(r["metrics"]["ok"] for r in completions), "Three model-driven turns did not finish"
        for index, task in enumerate(tasks[1:], start=1):
            block = status.split("== 任务 " + task, 1)[-1].split("== 任务 ", 1)[0].split("== 应用日志", 1)[0]
            replies = [line.strip() for line in block.splitlines() if line.startswith("   回复:")]
            print(f"Reply {index + 1}:", replies[-1] if replies else "missing")
            assert replies, f"Turn {index + 1} did not report an answer"
            if index == 1:
                assert "WALI-7" in replies[-1], "Follow-up did not preserve the test code"
            else:
                assert "当前没有需要继续的任务" not in replies[-1], "Bare continuation was treated as an empty task"
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
