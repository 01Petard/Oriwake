# Wali Skydive · 连续视频与低延迟决策

设计评审稿。首个需要证实的命题是，用户给出一次指令后，新的界面变化能持续驱动下一步正确操作，无须再次发问、截图或等待上一轮模型回复。首轮只验证 macOS，应用与控制逻辑使用 Rust。

## 1. 公开证据与边界

| 核查对象 | 事实与决策 |
|---|---|
| [Skydive 官方说明](https://openai.com/index/meet-skydive/) | 整个桌面以实时视频持续输入，执行动作时仍观察，语音直接输入音频 token。官方同时优化推理基础设施和客户端连接软件。没有披露编码、传输协议、模型有效观察频率、绝对毫秒值。不能把 WebRTC、H.264、Rust 或 AX 说成其内部实现。 |
| [系统卡第十章](https://deploymentsafety.openai.com/gpt-6-1-terra/capabilities-assessment) | 同一模型可在不同运行框架下工作。两级安全检查同步介入。延迟预算要计入动作授权，提速不能跳过核验。 |
| [OpenAI 更新日志](https://developers.openai.com/api/docs/changelog) 与 [GPT-Live-1.2](https://developers.openai.com/api/docs/models/gpt-live-1.2) | 2026-12-18 公布视频输入。[WebRTC](https://developers.openai.com/api/docs/guides/voice-webrtc?api=live) 可在同一会话承载音视频。官方场景为摄像头，桌面小字、持续静默操作和视频轨兼容性必须单测。 |
| [委派机制的视觉上下文部分](https://developers.openai.com/api/docs/guides/live-delegation) | Live 可根据视觉事件主动发起委派。两种委派均不把实时视频轨交给后端。Responses 每次委派至多收到 8 张采样图，可能增加延迟。客户端委派不自动提供画面，事件本身也不包含完整任务文本。不能把委派当作逐次点击的实时视觉接口。 |
| [Gemini Robotics 流式接口](https://ai.google.dev/gemini-api/docs/robotics-streaming) | 其特定预览端点的输入是至多 1 FPS 的 JPEG，画面本身不触发新一轮推理。排除此端点，结论不外推到所有 Gemini 模型。 |

**硬约束**　不调用单次截图接口，不把视频转换成 JPEG、PNG、Base64 或图片请求，不按动作取图，不回退为定时传图。视频编解码器内部的帧与帧间压缩属于媒体管线。录屏采集 FPS、实际发送 FPS、模型能注意到的变化频率、正确动作频率分别测量。

## 2. 推荐实现

```text
                    同一单调时钟 · 会话代次
SCStream → CVPixelBuffer ┬→ 本地连续视觉处理 ─┐
                         └→ 可选 WebRTC 轨    │
AX 通知与窗口变化 → 控件索引 ─────────────────┤
语音流或文字 → 意图与允许范围 ────────────────┤
                                             ↓
                  目标匹配 → 本地复核 → 单一执行器 → 系统
                     ↑                       │
                     └── 持续观察结果变化 ────┘
人工输入与停止 ───────────→ 立即关闭执行许可
```

**先验证本地闭环。** 例如用户要求「等弹窗出现就点取消」。模型只需明确目标窗口、按钮含义、超时和允许的操作。Rust 持续跟踪窗口与控件变化，命中时复核角色、状态、焦点和任务代次，执行一次并观察弹窗消失。每次界面变化无需再去云端往返。目标不唯一或意图变化则暂停。该路径只覆盖已经理解的动作，不能据此宣称具备通用视觉能力。

**独立验证纯视觉路径。** 对无 AX 的画布，持续消费 GPU 像素缓冲，先验证移动目标跟踪与位置更新，再测试未知图标、文字和跨应用指代。可用 Metal 做色彩转换、缩放、局部跟踪，Core ML 作为本地模型候选。要求视觉状态跨帧保持，界面切换重置跟踪。未选定能可靠理解任意桌面的模型。无法确定目标就暂停，不能用固定坐标冒充识别。

**模型可切换。** [DeepSeek 与 GLM](07-models.md) 两套配置均不使用 GPT-Live，后者仅作独立语音对照。Rust 根据用户意图与本地状态作决策，禁止从模型口播猜测点击坐标。若本地无法解决陌生界面，另测能持续消费视频、保留时序状态并异步输出结构化动作的推理端。它可能需要自建，成本、语言和部署需另行评审。若找不到达标后端，报告视觉能力缺口，不替换成图片 API。

## 3. 媒体路径

1. [SCStreamOutput](https://developer.apple.com/documentation/screencapturekit/scstreamoutput) 交付带时间戳的 CMSampleBuffer。按显示器记录一套坐标变换，先选单屏。过滤本应用浮层，避免反复识别自己的指示标记。
2. [minimumFrameInterval](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/minimumframeinterval) 先比较 1/60 和 1/30，这是更新上限。静止时无新画面属于正常情况。[queueDepth](https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/queuedepth) 从系统默认值开始。应用侧只留最新待处理缓冲和必要的在途引用，及时归还系统缓冲。保留状态变更事件，避免短暂弹窗丢失。
3. 优先复用 IOSurface 支持的缓冲，验证 Metal 纹理共享与实际拷贝次数。4K BGRA 60 Hz 每多一次全量复制约增加 1.99 GB/s 数据量。采集回调不等 GPU、不等网络、不写文件。处理过载时在编码前替换旧输入，不能随意丢已编码的参考帧。
4. 本地识别绕过编码。外发只在用户允许的活动会话内进行。WebRTC 首选协商出的原生编码器；若支持 H.264 硬编，测 [VideoToolbox 低延迟模式](https://developer.apple.com/documentation/videotoolbox/kvtvideoencoderspecification_enablelowlatencyratecontrol)，消除 B 帧重排与前瞻。避免先编码再让 WebRTC 解码重编码。不同编解码协商结果分别报告。
5. 连接可提前协商，未授权前不发送媒体。音频、视频、控制独立调度。用会话代次、观察时刻、目标窗口和动作 ID 抵御乱序与过期。服务不回传观察编号时必须本地重新判断。断流时检查连接可用性，不能把静止屏幕直接判为断流。
6. 默认不存媒体，明确外发范围。静音停止音轨，停止任务撤销许可、停止采集、关闭媒体发送并忽略迟到结果。无法承诺撤回已发送的数据。正式部署前核对供应商留存条款。

## 4. 决策顺序

先用 [性能实验](06-latency.md) 分离采集、识别、委派和执行成本。先过无网络本地基线，再过纯视觉和语音实验，最后对照官方产品。若视频轨可用却不能对无声变化及时作出正确动作，只能认定具备视频对话能力。未通过纯视觉关卡前不投入完整 UI 和插件体系。
