# macOS 26 门槛与证据边界

## 可以确认什么

截图及 [OpenAI 帮助中心](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows) 均要求官方 Mac 版使用 macOS 26+。帮助中心还分别要求屏幕录制和操作授权，麦克风按需开启。授权名称不能证明内部用 AX 树进行推理，也不能推断存在第二套系统鼠标。

[官方技术说明](https://openai.com/index/meet-skydive/) 描述持续桌面视频、音频 token 和执行期间持续感知。[系统卡第十章](https://deploymentsafety.openai.com/gpt-6-1-terra/capabilities-assessment) 区分 Codex 与 Skydive 运行框架。未找到 OpenAI 说明哪一个系统 API 导致最低版本设为 26。不能把模型速度、开发语言或特定框架归因于该版本号。

## 系统能力拆分

| 能力 | 已知依据 | 工程判断 |
|---|---|---|
| 屏幕流 | 本机 MacOSX15.4.sdk 中 SCStream.h 标注 SCStream 自 12.3 可用，[Apple 文档](https://developer.apple.com/documentation/screencapturekit/scstreamoutput)描述连续缓冲回调 | 15.4.1 上可先验证持续采集与过滤，不依赖逐次截图 |
| 麦克风 | 同一头文件中 SCStreamOutputTypeMicrophone 从 15.0 可用 | 可独立管理音频和静音，不要求 26 |
| 输入与控件 | 本机 CGEvent.h 标注 CGEventPost 自 10.4 可用。[AXUIElement](https://developer.apple.com/documentation/applicationservices/axuielement) 用于查询与执行支持的控件动作 | 可试验标准控件操作与指针事件。权限、沙箱、焦点与应用支持决定实际覆盖 |
| 本地语音转写 | [Apple WWDC25 SpeechAnalyzer](https://developer.apple.com/videos/play/wwdc2025/277/) 提供增量转写 | 26 上可评估本地字幕和插话检测，先验证中文资源。没有证据表明 Skydive 依赖它 |
| 本地模型 | [macOS 26 发行说明](https://developer.apple.com/documentation/macos-release-notes/macos-26-release-notes) 介绍 Foundation Models | 可选本地文本处理，不能据此推断实时桌面视觉由 Apple 模型完成 |

## 推荐的版本策略

本机为 arm64、macOS 15.4.1，Rust 1.95.0。当前 CommandLineTools 默认 SDK 链接指向 15.4，xcrun 查询 SDKVersion 报错，已通过头文件核对声明，尚未编译验证。开发获批后先核实 Xcode 与命令行工具路径，不自动升级系统或改全局配置。

首轮以 15.4.1 作为可行性环境，26+ 作为官方体验对照环境。开发 SDK、部署下限、实测支持范围分开记录。没有 26 真机数据时只报告本机结果。在两版上用同一文稿、显示缩放和网络条件对照浮层、焦点、输入法、指针、权限与延迟。如遇 26 独有需求，先列出 API 名、可用性声明、旧版复现和替代方案，再决定提高最低版本。暂不建议为研发升级主力机。
