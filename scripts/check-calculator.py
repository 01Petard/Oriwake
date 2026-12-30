#!/usr/bin/env python3
# [INPUT]: 应用包和系统计算器。
# [OUTPUT]: 核对显示值与连续运算。
# [POS]: 通过已打包的 Oriwake 验证原生操作。
# [PROTOCOL]: Update this header on change, then check AGENTS.md
"""Verify a calculator task and its contextual follow-up through the packaged app."""
import json
import os
from pathlib import Path
import subprocess
import tempfile


def main():
    app = Path(__file__).resolve().parent.parent / "dist/Oriwake.app/Contents/MacOS/oriwake"
    goal = "打开计算器，在计算器里计算 888*199+4 并读取主显示区结果。只用辅助功能和键盘，不要调用截图或看屏，不打开其它应用。"
    followup = "继续用计算器把刚才得到的结果再加1，并读取主显示区的新结果，告诉我数值。不要截图或看屏。"
    with tempfile.TemporaryDirectory(prefix="wali-calculator-check-") as directory:
        report = Path(directory) / "report.txt"
        performance = Path(directory) / "performance.jsonl"
        result = subprocess.run(
            [str(app), "--run", str(report), goal, followup],
            env=dict(os.environ, WALI_PERF_LOG=str(performance)),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            timeout=80,
            check=False,
        )
        if result.returncode:
            raise RuntimeError(f"Calculation check exited {result.returncode}")
        status = report.read_text()
        records = [json.loads(line) for line in performance.read_text().splitlines()]
        requests = sum(r["kind"] == "agent_model" and r["phase"] == "request" for r in records)
        completed = [r for r in records if r["kind"] == "agent_task" and r["phase"] == "complete"]
        print("Task status:", [line.strip() for line in status.splitlines() if line.startswith("   用时") or line.startswith("   超时")])
        print("Model requests:", requests)
        if completed:
            print("Verified task completion:", completed[-1]["metrics"], completed[-1]["elapsed_ms"], "ms")
        for record in records:
            if record["kind"] in {"calculator_action", "calculator_input"} and record["phase"] != "end":
                print(record["kind"], record["phase"], record["elapsed_ms"], "ms")
        assert len(completed) == 2 and all(r["metrics"]["ok"] for r in completed), "Calculator did not verify both tasks"
        assert requests >= 2, "Both calculator requests must reach the execution model"
        assert "计算器显示结果：888*199+4 = 176716" in status, "Verified main display result missing"
        assert "计算器显示结果：176716+1 = 176717" in status, "Verified follow-up result missing"
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
