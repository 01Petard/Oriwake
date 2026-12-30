# 工程结构

Oriwake 是一个 Rust 二进制程序。AppKit 主线程持有窗口和视图。模型请求、桌面工具和音频通道通过事件与主线程协作。先从 [main.rs](../src/main.rs) 看模块，再从 [startup.rs](../src/native/startup.rs) 看应用与验收入口。

[任务调度、长程执行与可视化](execution.md)记录状态所有者、改口顺序、长任务完成条件与恢复策略。维护任务执行或语音打断时，从这份说明和对应的验收场景开始。

## 一次请求的路径

1. [ui.rs](../src/native/ui.rs) 装配面板和操作委托。[actions.rs](../src/native/actions.rs) 接收按钮事件，[tick.rs](../src/native/tick.rs) 消费模型、语音和任务回执。
2. [requests.rs](../src/native/requests.rs) 根据会话状态分派输入。任务中的补充消息交给 [input_router.rs](../src/native/input_router.rs)。并行问答由 [conversation.rs](../src/native/conversation.rs) 接收，使用独立请求和消息块。
3. [requests.rs](../src/native/requests.rs) 将单步启动交给本机执行。[guided.rs](../src/native/guided.rs) 识别显式内置播放、壁纸和终端示例，由主线程按阶段推进。其他正式任务由 [launch.rs](../src/native/workflow/launch.rs) 启动 [runtime.rs](../src/harness/runtime.rs) 的模型循环。兼容验收走 [legacy.rs](../src/harness/legacy.rs)。
4. [contracts.rs](../src/harness/contracts.rs) 定义 Brain 和 Tools。ProfileBrain 发起模型请求。AgentBridge 实现 Tools，在 [dispatch.rs](../src/native/workflow/dispatch.rs) 检查动作条件。
5. 工具层读取窗口或执行操作，返回观察结果。[recovery.rs](../src/harness/recovery.rs) 约束阻塞后的恢复尝试，[budget.rs](../src/harness/budget.rs) 在步数用尽时保留可核实的结果。
6. [lifecycle.rs](../src/native/workflow/lifecycle.rs) 将执行结果交回界面。会话记录按顺序保存事实。恢复历史只重建上下文，不重放桌面写入。

## 修改功能时从哪里入手

| 需求 | 先看 | 约束 |
| --- | --- | --- |
| 改界面 | [native](../src/native/AGENTS.md) | 面板共享输入框。修改尺寸时同时检查展开、收起与设置切换 |
| 改任务调度 | [input_router.rs](../src/native/input_router.rs) 与 [task_menu.rs](../src/native/task_menu.rs) | 用户手选、撤销与超时必须使旧决定失效 |
| 改播放或终端示例 | [player.rs](../src/native/player.rs) 与 [terminal.rs](../src/native/terminal.rs) | 核对媒体时钟或退出码，保留独立确认和取消边界 |
| 改对话规则 | [conversation](../src/conversation/AGENTS.md) | 区分临时转写、最终文字、追加请求和用户改口 |
| 接模型服务 | [services](../src/services/AGENTS.md) | 复用 Profile 的地址校验、鉴权与取消处理 |
| 增加模型工具 | [harness](../src/harness/AGENTS.md) 和 [workflow](../src/native/workflow/AGENTS.md) | 同步声明参数、预检、读写分类、执行分支与结果核验 |
| 改窗口操作 | [controls](../src/native/controls/AGENTS.md) 和 [desktop](../src/desktop/AGENTS.md) | AX 句柄留在工作线程。写入前复核窗口和焦点 |
| 改确定性步骤 | [task](../src/task/AGENTS.md) | plan 校验步骤，execution 驱动 Desktop，Cancel 共享动作状态 |
| 改文档格式 | [documents](../src/documents/AGENTS.md) | 保存后读回。编辑已有工作簿时保留无关工作表和公式 |
| 改语音通道 | [voice](../src/native/voice/AGENTS.md) 和 [realtime](../src/realtime/AGENTS.md) | 采集、系统朗读、实时传输与桌面委派各自独立 |
| 改数据记录 | [diagnostics](../src/diagnostics/AGENTS.md) | 更新数据清单、保留规则与脱敏测试 |

## 执行边界

**操作提交与结果核验分开。** [coordinator.rs](../src/desktop/coordinator.rs) 使用会话、任务和意图版本标识执行范围。[leases.rs](../src/desktop/coordinator/leases.rs) 约束一次写入的预留、派发和完成。派发前取消可以释放位置。派发后结果不明时，先重新观察，禁止盲目重试。

**观察有时效。** 切换窗口、用户接管或意图变化都会影响原观察。控件读取默认只提供有界元数据。需要正文时才进入单独的读取流程。文字写入还会检查字段来源和未知草稿。

**语音输入有两条路径。** 系统听写把设备端识别结果送入文字入口，由会话层过滤回声和短片段。豆包通过独立的 TLS WebSocket 连接收发音频，[doubao_voice.rs](../src/native/doubao_voice.rs) 核对桌面工具委派。回环网关仅用于实时验收。
