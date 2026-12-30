# src/conversation/
> L2 | 上级 [AGENTS.md](../AGENTS.md)

- [attention.rs](attention.rs)　判定语音是否指向助手
- [dialogue.rs](dialogue.rs)　生成朗读分句并识别回声
- [guidance.rs](guidance.rs)　切换指引、执行、标注及速度
- [history.rs](history.rs)　按模型接口存取本机对话
- [intent/](intent/AGENTS.md)　归一化命令、纠正和补充语句
- [intent.rs](intent.rs)　归一化命令、纠正和补充语句
- [mod.rs](mod.rs)　汇集对话状态与输入规则
- [session/](session/AGENTS.md)　更新任务队列与上下文快照
- [session.rs](session.rs)　保存上下文与检查点，支持队列暂停、移除和前移
- [stream.rs](stream.rs)　解析跨分块的SSE事件

[PROTOCOL]: Update this header on change, then check AGENTS.md
