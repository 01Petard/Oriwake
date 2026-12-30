# src/native/
> L2 | 上级 [AGENTS.md](../AGENTS.md)

- [actions.rs](actions.rs)　分发按钮动作及批量任务
- [archive.rs](archive.rs)　恢复历史和未完成任务提示，禁止自动重放
- [catalog.rs](catalog.rs)　渲染模型搜索及分页选择
- [controls/](controls/AGENTS.md)　维护Ax、控件引用及扫描预算
- [controls.rs](controls.rs)　维护Ax、控件引用及扫描预算
- [conversation.rs](conversation.rs)　展示任务执行期间的并行问答
- [doubao_voice.rs](doubao_voice.rs)　预览增量听写，核对最终转写后委派桌面任务
- [events.rs](events.rs)　唤醒主线程并投递界面事件
- [guided.rs](guided.rs)　驱动壁纸下载、显式内置播放与终端任务阶段，核对回执并共享调度控制
- [input_router.rs](input_router.rs)　后台分流追加输入，只在提交更正时拦住旧动作
- [island/](island/AGENTS.md)　构造悬浮岛及共用原生控件
- [island.rs](island.rs)　按显示器和面板类型保存位置，限制恢复范围
- [launch_request.rs](launch_request.rs)　读取并过滤命令参数与环境项
- [mod.rs](mod.rs)　定义App状态、事件和原生框架绑定
- [navigation/](navigation/AGENTS.md)　解析本机应用和可用编辑器，判断切换条件
- [navigation.rs](navigation.rs)　解析本机应用并判断切换条件
- [permissions.rs](permissions.rs)　展示权限状态并接续待办操作
- [player.js](player.js)　仅对指定站点和视频读写播放状态
- [player.rs](player.rs)　对哔哩哔哩与 YouTube 分站选片、定位并核对播放时钟
- [practice.rs](practice.rs)　模拟定位、点击及状态回读
- [requests.rs](requests.rs)　分派本机启动、专用任务、模型任务与追加输入
- [settings/](settings/AGENTS.md)　同步表单、语音模式和模型选项
- [settings.rs](settings.rs)　同步四页设置、语音模式和模型选项
- [startup.rs](startup.rs)　启动主循环或指定验收场景
- [task_menu.rs](task_menu.rs)　菜单栏与窗口共用任务控制和队列操作
- [terminal.rs](terminal.rs)　独立终端会话、目录计数或编译运行回执
- [tick.rs](tick.rs)　核对任务身份并刷新语音、阶段和队列状态
- [tracking.rs](tracking.rs)　定位并跟踪蓝色圆形目标
- [transcript/](transcript/AGENTS.md)　维护会话视图及活动状态
- [transcript.rs](transcript.rs)　展示计划、执行步骤和结果，分开统计实际动作
- [ui.rs](ui.rs)　装配主面板、悬浮条听写预览和 App 实例
- [video/](video/AGENTS.md)　控制采集流生命周期及帧归属
- [video.rs](video.rs)　控制采集流生命周期及帧归属
- [vision_bench.rs](vision_bench.rs)　测量视觉处理开销
- [voice/](voice/AGENTS.md)　连接系统听写、豆包采音与播报
- [voice.rs](voice.rs)　连接系统听写、豆包采音与播报
- [wallpaper.rs](wallpaper.rs)　从公开分类页选择并核验 4K 壁纸，保存到下载目录
- [workflow/](workflow/AGENTS.md)　维护Job、ProfileBrain和AgentBridge

[PROTOCOL]: Update this header on change, then check AGENTS.md
