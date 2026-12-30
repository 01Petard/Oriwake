# Oriwake 1.0.0

macOS 15+ 原生桌面助手。Rust 2024 + objc2/AppKit + WebKit + Tokio + reqwest/rustls + SQLite。

## 工程入口

- [src/](src/AGENTS.md) 从 main.rs 启动原生主循环。业务按对话、桌面、诊断、文档、智能体、原生界面、实时语音、外部服务和任务分区。
- [scripts/](scripts/AGENTS.md) 构建应用并驱动原生验收。
- [resources/](resources/AGENTS.md) 提供应用元数据、图标与文稿模板。
- [.github/](.github/AGENTS.md) 定义双架构签名和公证流程。
- [docs/](docs/AGENTS.md) 说明使用、执行边界和验收步骤。
- [Cargo.toml](Cargo.toml) 声明依赖与发布优化。[Cargo.lock](Cargo.lock) 固定解析结果。[rustfmt.toml](rustfmt.toml) 约束排版。

## 执行边界

[任务执行与交接](docs/execution.md) 是调度与恢复入口。AppKit 主线程持有 Job、分流器和队列。模型循环和专用播放、终端、壁纸下载流程共享取消与终态。计划只作展示。已提交但未核验的操作不得自动重发。

## 修改约定

先读所在目录的 AGENTS.md 和文件头。职责或依赖变动时同步文件头。增删文件时更新目录索引。调整模块边界时更新本页和工程结构说明。

AppKit 视图留在主线程。桌面写入前复核目标，提交后核验结果。听写使用系统设备端识别，豆包由用户单独启用。打包脚本禁止下载模型。新增随包文件须同步构建清单。

执行 `cargo fmt --check` 和 `cargo test --locked`。原生界面和签名改动按[构建与验收](docs/development.md)验证。

[SECURITY.md](SECURITY.md) 说明漏洞报告、运行数据与发布前检查。
