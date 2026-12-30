# src/native/workflow/
> L2 | 上级 [AGENTS.md](../AGENTS.md)

- [activity.rs](activity.rs)　摘要显示当前任务步骤
- [adaptation_check/](adaptation_check/AGENTS.md)　运行应用适配验收
- [adaptation_check.rs](adaptation_check.rs)　运行应用适配验收
- [bridge.rs](bridge.rs)　保存观察基线并协调资源打开
- [browser_check.rs](browser_check.rs)　验证浏览器来源、冲突与导出
- [dispatch.rs](dispatch.rs)　检查执行条件并提交工具回执
- [execute.rs](execute.rs)　执行文件、资源及桌面写操作
- [guidance.rs](guidance.rs)　切换指引模式并验证标注行为
- [launch.rs](launch.rs)　启动任务线程及屏幕采集
- [lifecycle.rs](lifecycle.rs)　展示结果并协调接管与恢复
- [mod.rs](mod.rs)　维护Job、ProfileBrain和AgentBridge
- [preflight.rs](preflight.rs)　校验动作条件并区分读写权限
- [presentation_checks.rs](presentation_checks.rs)　验证语音接续和任务展示
- [privacy.rs](privacy.rs)　展示清单、确认清除并验证留存
- [readback.rs](readback.rs)　滚动读回并约束文件独占操作
- [realtime_check.rs](realtime_check.rs)　验证音频及连续视觉通道
- [reliability_tests/](reliability_tests/AGENTS.md)　验证派发前检查及观察保护
- [reliability_tests.rs](reliability_tests.rs)　验证派发前检查及观察保护
- [tools.rs](tools.rs)　路由读取工具及受保护动作
- [ui_check.rs](ui_check.rs)　验证模型工具桥和界面回执
- [vision_check.rs](vision_check.rs)　验证目标移动和遮挡后的点击
- [window_check.rs](window_check.rs)　验证窗口切换和写入绑定

[PROTOCOL]: Update this header on change, then check AGENTS.md
