# src/harness/
> L2 | 上级 [AGENTS.md](../AGENTS.md)

- [budget.rs](budget.rs)　汇总未完成任务的可用结果
- [contracts.rs](contracts.rs)　定义Brain、Tools及验收记录器
- [delivery.rs](delivery.rs)　校验交付依据并压缩历史消息
- [evidence.rs](evidence.rs)　判定检索意图及有效写入证据
- [legacy/](legacy/AGENTS.md)　保存兼容场景的交付条件和进度
- [legacy.rs](legacy.rs)　保存兼容场景的交付条件和进度
- [mod.rs](mod.rs)　解析Turn并统一阻塞及交付结果
- [recovery.rs](recovery.rs)　执行一次受限恢复或返回阻塞原因
- [runtime/](runtime/AGENTS.md)　驱动正式任务的模型工具循环
- [runtime.rs](runtime.rs)　驱动模型工具循环，分开处理展示计划和执行证据
- [tests/](tests/AGENTS.md)　提供共享测试场景并验证运行循环
- [tools.rs](tools.rs)　声明模型工具、编辑器选择与计划参数

[PROTOCOL]: Update this header on change, then check AGENTS.md
