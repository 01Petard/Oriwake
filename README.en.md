<div align="center">

<img src="resources/logo/AppIcon.png" width="140" alt="WaLi-Skydive Logo"/>

# WaLi-Skydive

**Say it. Your Mac does it.**

![platform](https://img.shields.io/badge/macOS%2015%2B-Apple%20Silicon-black)
![rust](https://img.shields.io/badge/Rust-1.95%20%2F%202024%20edition-orange)
![license](https://img.shields.io/badge/license-MIT-green)
![version](https://img.shields.io/badge/version-0.8.0-blue)

**Language: [简体中文](README.md) · [English](README.en.md) · [日本語](README.ja.md)**

</div>

WaLi-Skydive is a native macOS AI desktop agent: a floating island lives in the corner of your screen, you describe what you want with a sentence or a voice command, and it observes windows, clicks controls, reads web pages and generates Office documents — verifying every step before moving on. Bring any model you already have: an API key from OpenAI, DeepSeek, Zhipu GLM or any OpenAI-compatible gateway. Voice, history and diagnostics stay on your machine by default.

> A single Rust process (AppKit UI + agent runtime), by [Xiaofuge](https://bugstack.cn). Released under the [MIT License](LICENSE). Currently an experimental, locally-signed, not-yet-notarized build.

## Quickstart

| Item | Requirement |
|---|---|
| OS | macOS 15 or later (Apple speech recognition requires macOS 26+) |
| Hardware | Apple Silicon |
| Build | Rust 1.95, Xcode Command Line Tools |
| Permissions | Accessibility, Microphone, Screen Recording (grant on demand via the in-app "Computer Permissions" panel) |

```sh
git clone git@github.com:fuzhengwei/wali-skydive.git
cd wali-skydive

./scripts/build.sh            # first run downloads speech assets (SHA-256 verified, cached)
./scripts/build.sh --offline  # offline build once the cache is warm

codesign --verify --strict --deep dist/WaLi-Skydive.app   # install check
open dist/WaLi-Skydive.app
```

First launch: set an API key under **Settings → Content Model** (see [Configuring a model](#configuring-a-model)), grant the system permissions listed in the "Computer Permissions" panel, and start chatting.

> The build script prefers the Developer ID / Apple Development certificate in your keychain for stable signing, so system authorizations survive rebuilds.

## One-minute demo

1. Expand the floating island → New conversation → tap "Try a desktop task"; the panel fills in "Check Auto-save, then click Preview, then wait for Preview to finish".
2. Tap "Send" and watch the overlay: the checkbox and preview complete one by one, each verified automatically.
3. Press "Stop" mid-run and confirm no further clicks happen.

The demo only drives built-in controls and needs **no** API key, Accessibility or Screen Recording — a safe preview before you grant anything.

## How it works

1. Your request goes to the model together with the current window context.
2. The model decides to answer, ask a clarifying question, or call a tool (open an app, search the browser, write Excel, click a control…).
3. Every action passes the safety rails first (window binding, confirmation gate, takeover protection) before the executor submits it to macOS.
4. Results are read back from the screen, verified, and returned to the model as observations. The loop runs until the task ends with exactly one outcome.

## Features

- **Chat while it works.** Keep asking questions, adding details or correcting yourself mid-task; independent questions run as read-only parallel chats, new tasks queue up automatically. Replies stream in via SSE with timing, model and token usage shown at the bottom.
- **Safe desktop execution.** Tasks bind to a specific window — switching documents or an ambiguous same-named window blocks actions before they reach the desktop. Hard-to-undo actions (delete, overwrite, send, publish) are intercepted; replying "confirm" releases exactly one identical call.
- **Take over any time.** Moving the mouse or touching the keyboard while the agent works stops it immediately. "Pause" keeps a progress snapshot; "Resume" re-observes before planning.
- **Office artifacts.** Create Excel charts, edit workbooks (cells/formats/formulas), generate PowerPoint and Word documents — always saved as a copy, re-opened and verified after writing; originals are never overwritten. Artifacts are registered, so "open that file from earlier" points at the real file.
- **Browser & research.** Open search pages, read page text (accessibility text first, window OCR fallback), cross-check multiple tabs; conflicting numbers are flagged "needs human verification", and results turn into a spreadsheet on request.
- **Verified at every step.** Keystrokes with an expected result wait for that condition; control identity, text matching and window state are checked item by item. If it can't prove completion, it doesn't claim it.

## Example commands

| You say | WaLi does |
|---|---|
| "Open Excel and make a nice chart" | Creates a workbook with sample data and a chart, re-reads to verify, then opens it |
| "Excel line chart, Mon 12, Tue 18, Wed 15" | Generates the line chart with your categories and values |
| "Search X on Baidu, then save notes to Desktop" | Browser search → read pages → write a desktop file; done only after the save receipt |
| "Open Calculator, compute 888*199+4" | Drives Calculator, enters the expression, reads back the display |
| "Circle the View button right of Order B" | Local OCR locates it and draws a screen annotation — no click |
| "Just point at the Preview button" | Annotates without clicking; say "you click it" to continue |
| "Stop" / "Pause" / "Resume" | Cancel and clear the queue / snapshot progress / re-observe and continue |

## Voice

Pick an engine under **Settings → Voice**:

| Engine | Notes |
|---|---|
| **Local dictation** (default) | Vosk live preview + Apple full-sentence re-recognition (macOS 26+) / SenseVoice fallback; audio never leaves the machine |
| **Doubao duplex** (optional) | Seeduplex `1.2.6.1` full-duplex — listens and speaks at once, barge-in anytime; key stored in the local keychain, enabled via the [Volcengine console](https://console.volcengine.com/speech/new/experience/asr?projectName=default), 1M free tokens for new users, then ~¥0.5/min |

**Sentence-level TTS**: clause cleanup + two parallel TTS workers + streaming playback, first audio in ~2 s; just start talking to interrupt. "Stop the task" and "stop reading" always work instantly, no wake word.

## Safety

- A button-click receipt only means the system accepted the action, not that the business step completed; every task ends with exactly one outcome (completed / partially completed / awaiting input / unverified / taken over / failed).
- Two identical scroll/keypress submissions with unchanged content stop the retry loop; the screen-watching budget accrues per task and is never refunded on success.
- Launching apps, opening URLs and saving files go through validated paths — no arbitrary command execution. File deletion is not supported yet, pending a second-confirm + undo mechanism.
- Do not use it for payments, messaging, deletions or other sensitive operations; touching the mouse or keyboard while the agent works stops it.

## What leaves your computer

| Data | Where it goes by default | Control |
|---|---|---|
| Microphone audio | Local recognition engines | Not captured unless the mic is on; local dictation never uploads |
| Screen frames / OCR | Sent to the model you chose only after you explicitly enable screen awareness | Off by default |
| Conversation history | Local plaintext SQLite | "Temporary chats" never touch disk |
| Model API key | Local keychain | Never written to config files |
| Doubao voice key | Local keychain (`cn.xiaofuge.ai` / `doubao-voice`) | Separate from the main model key |
| Diagnostic export | Excludes keys, message bodies, screenshots and audio by construction | One-click redacted export |

The full 8-entry data-flow inventory is available in-app or via `--show-data-flows`; history lives under `~/Library/Application Support/WaLi-Skydive/`, and `WALI_DATA_DIR` can point anywhere.

## Configuring a model

**Settings → Content Model** supports OpenAI, DeepSeek, Zhipu GLM, a local-gateway preset, or a custom endpoint:

| Field | Local gateway example |
|---|---|
| API Host | `http://127.0.0.1:8777/v1` |
| API Key | Gateway key, stored in the system keychain |
| Model | `deepseek-flash` |

A bare host, a versioned path or a full Chat Completions URL all work; plaintext HTTP is restricted to loopback. "Fetch models" lists and searches the model list; "Test connection" sends one "Hello!" (may cost tokens). Reasoning effort is saved per provider and model.

## How we test

```sh
cargo fmt --check && cargo test --locked && cargo clippy --locked --all-targets -- -D warnings  # ~500 unit tests
dist/WaLi-Skydive.app/Contents/MacOS/wali-skydive --smoke            # packaged self-check
dist/WaLi-Skydive.app/Contents/MacOS/wali-skydive --check-ui-loop    # Calculator & Chrome focus
dist/WaLi-Skydive.app/Contents/MacOS/wali-skydive --check-doubao <API Key>  # Doubao voice loop
python3 scripts/acceptance.py    # unified acceptance: 20 fixed scenarios → acceptance-report.json
```

The remaining specialized checks (window binding, visual targets, browser sources, Chinese adaptation, data-flow lifecycle, streaming TTS…) and the full command list live in [docs/](docs/).

## Repository layout

| Path | What is there |
|---|---|
| `src/` | Single Rust process: agent loop, executor, safety rails, vision channel, voice channel, AppKit floating-island UI |
| `docs/` | 23 design, experience and release documents |
| `scripts/` | `build.sh` packaging, `acceptance.py` acceptance, and helpers |
| `resources/` | Icons, Info.plist and other assets |

## Documentation

| Doc | Contents |
|---|---|
| [docs/23-agent-runtime.md](docs/23-agent-runtime.md) | Agent runtime: modules and verification boundaries |
| [docs/22-skydive-performance-plan.md](docs/22-skydive-performance-plan.md) | Execution-speed optimization: analysis and plans |
| [docs/21-skydive-experience.md](docs/21-skydive-experience.md) | Experience improvements, phased plans, acceptance criteria |
| [docs/17-release-0.8.md](docs/17-release-0.8.md) | 0.8 release notes |
| [docs/](docs/) | Full index |

## License

Released under the [MIT License](LICENSE): free to use, copy, modify, merge and redistribute, provided the copyright and license notices are kept. The software is provided "as is", without warranty of any kind.

## Disclaimer

This is an experimental, locally-signed, not-yet-notarized build; it has not been proven to match the official Skydive performance, and real-model, third-party accessibility, microphone and SCStream performance still need on-device acceptance testing. Do not use it for payments, messaging, deletions or other sensitive operations; you assume all risk, and commercial use requires your own compliance review.
