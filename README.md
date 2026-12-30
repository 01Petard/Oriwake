<div align="center">
  <img src="resources/logo/AppIcon.png" width="112" height="112" alt="Oriwake 图标">
  <h1>Oriwake</h1>
  <p><strong>随时改口，接着做。</strong></p>
  <p>用一句话交代 Mac 上的任务。看它做到哪儿，想换个主意就直接说。</p>
  <p>
    <img src="https://img.shields.io/badge/macOS-15%2B-18181B?logo=apple&logoColor=white" alt="macOS 15 及以上">
    <img src="https://img.shields.io/badge/Rust-2024-EB6849?logo=rust&logoColor=white" alt="Rust 2024">
    <img src="https://img.shields.io/badge/UI-AppKit-4C52EA" alt="原生 AppKit 界面">
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-19806B" alt="MIT 许可"></a>
  </p>
  <p>
    <a href="#你可以用它做什么">功能</a> ·
    <a href="#开始使用">开始使用</a> ·
    <a href="#语音与隐私">语音与隐私</a> ·
    <a href="#本地运行">本地运行</a> ·
    <a href="#常见问题">常见问题</a>
  </p>
  <p>
    <a href="docs/usage.md">使用指南</a> ·
    <a href="docs/execution.md">任务调度与交接</a> ·
    <a href="docs/architecture.md">工程结构</a> ·
    <a href="docs/development.md">构建与验收</a>
  </p>
</div>

<p align="center">
  <img src="docs/images/mini.png" width="418" alt="Oriwake 悬浮条">
</p>

<p align="center">
  <img src="docs/images/chat.png" width="47%" alt="Oriwake 欢迎页">
  &nbsp;
  <img src="docs/images/running.png" width="47%" alt="任务面板中的计划、实际步骤和等待状态">
</p>

## 快速开始

需要 macOS 15 或更高版本。首次体验可以完全离线操作练习文稿。真实多步任务需要支持工具调用的内容模型。

1. 从 [GitHub Releases](https://github.com/01Petard/Oriwake/releases) 选择对应架构的安装包。请先查看发布页的签名说明。也可以按[本地运行](#本地运行)自行构建。
2. Apple 芯片选择 `arm64`，Intel Mac 选择 `intel`。解压后将 `Oriwake.app` 拖入「应用程序」。
3. 启动后先试[桌面练习](#开始使用)，再配置模型和所需权限。升级前请退出旧版本。

## 说到一半，换个主意

> **你**　打开油管随便播放一个视频，跳到 1 分 30 秒。<br>
> **你**　等等，改到两分十秒。<br>
> **你**　做完再打开计算器。

第二句话改的是当前视频，第三句话才会排队。在「任务」里可以看目标版本、暂停、移除下一项，也能在助手拿不准时直接选「改当前」「排下一项」或「只提问」。

网页优先使用 Mac 上的默认浏览器。说「打开哔哩哔哩，随便播放一个视频」时，助手会尝试在浏览器里选片并核对播放进度。只有明确说「用内置播放器」才会打开独立窗口。播放受权限、网络和登录状态影响，详见[支持范围](docs/usage.md#长任务示例)。

## 你可以用它做什么

| 能力 | 试着这样说 |
| --- | --- |
| 本机应用 | 「打开百度」「打开 IDEA」。单步启动无需配置模型，应用须已安装。 |
| 开发工具 | 「用 IntelliJ IDEA 打开这个项目。」请提供本机项目目录的完整路径。 |
| 壁纸下载 | 「打开一个壁纸网站，下载一张花花草草的壁纸到本地。」在下载目录查看 4K 原图。 |
| 终端查询 | 「打开终端，输入指令看一下家目录下有哪些文件。」在终端看名称，在对话中看条目数。 |
| 终端编译 | 「在终端写个 Hello World 并编译运行。」先看源码和命令，点确认后执行 |
| 桌面操作 | 「打开计算器，算一下 128 × 36。」 |
| 屏幕定位 | 「帮我圈出当前窗口的保存按钮。」 |
| 网页检索 | 「查一下 Rust 2024 有哪些变化，附上来源。」 |
| 文档生成 | 「把刚才的调研结果整理成一份演示文稿。」 |
| 表格编辑 | 「把这份 Excel 表格的表头加粗。」 |

首次启动会打开欢迎页。以后从菜单栏的帆船图标或 **⌃ ⇧ 空格** 唤出面板。窗口默认不置顶。点关闭只隐藏窗口，任务继续执行。红色方块可取消当前任务并暂停队列。

## 开始使用

### 1. 先练习一次桌面操作

打开任务面板，选择 **练习桌面操作**，点击发送。Oriwake 会在练习文稿中勾选「自动保存」，点击「预览」，等到页面显示「预览完成」。

这一步**无需模型密钥**，也不会操作其他应用。还没有安装应用时，可先按[本地运行](#本地运行)构建。

### 2. 连接自己的模型

打开 **设置 → 模型**，填写接口地址、API Key 和模型 ID。核对面板中的请求地址，点击「测试连接」，成功后选择「保存并使用」。

<details>
<summary>查看模型设置界面</summary>

<p align="center">
  <img src="docs/images/settings.png" width="676" alt="模型设置面板中的服务地址、密钥与模型选项">
</p>

</details>

### 3. 试试真实窗口

先发送「打开计算器」，再试「圈出数字 7」。macOS 提示授权时，按需开启**辅助功能**或**录屏与系统录音**。前者用于识别和操作控件，后者用于读取屏幕画面。

## 语音与隐私

| 输入方式 | 使用条件 | 数据去向 |
| --- | --- | --- |
| 键盘输入 | 普通问答需要配置内容模型 | 请求和必要上下文发送给所选模型 |
| 系统听写 | 麦克风、语音识别权限及设备端中文听写支持 | 音频在 Mac 上识别，转写文字按普通请求发送 |
| 豆包双工 | 麦克风、网络及独立的实时语音密钥 | 开麦后音频发送至豆包，桌面操作在本机执行 |

在「设置 → 语音」中选择输入方式。开麦后可以叫它「小奥」或「奥里」。系统听写不可用时，Oriwake 不会自动切换到云端识别。升级后，旧版听写引擎选项不再生效，分句朗读使用 macOS 系统声音。

> [!NOTE]
> 看屏任务可能会将截图或识别文字发送给所选模型。开始前请收起无关窗口。密钥保存在 macOS 钥匙串中，历史记录与诊断文件的位置见[使用指南](docs/usage.md#隐私与本机数据)。

## 本地运行

需要 **macOS 15 或更高版本**、Xcode 命令行工具和支持 Rust 2024 的稳定工具链。在仓库根目录运行以下命令。

```sh
bash scripts/build.sh
open dist/Oriwake.app
```

首次构建需要获取 Cargo 依赖。缓存齐备后，可用 `bash scripts/build.sh --frozen` 离线打包。应用不捆绑语音模型，构建脚本也不会下载模型。

开发前可先阅读[工程结构](docs/architecture.md)，了解一次请求如何从输入框进入模型、调用工具并核验结果。测试、界面预览与签名步骤见[构建与验收](docs/development.md)。

## 常见问题

<details>
<summary>模型连接正常，为什么只能聊天，不能操作桌面？</summary>

桌面任务需要模型同时支持 Chat Completions 和工具调用。先确认当前模型支持工具调用，再到「系统设置 → 隐私与安全性」检查 Oriwake 的辅助功能权限。

</details>

<details>
<summary>系统听写提示资源不可用怎么办？</summary>

在「系统设置 → 键盘」中启用中文听写，确认设备支持设备端识别，并检查麦克风和语音识别权限。资源未就绪时可以继续打字。

</details>

<details>
<summary>重新构建后，为什么又提示授权？</summary>

临时签名会随构建变化。若旧授权失效，请核对应用路径，移除失效的授权记录，再为当前应用授权并重启。经常在本机开发时，建议使用固定的签名证书。

</details>

## 参与开发

提交改动前请运行[本地检查](docs/development.md#本地构建)。报告问题时请附上 macOS 版本、芯片类型、复现步骤及预期结果。截图和日志请先遮盖账号、密钥、私人对话和文件路径。涉及凭据或隐私的问题请参阅[安全说明](SECURITY.md)。

## 鸣谢与许可

感谢原作者 [小傅哥](https://bugstack.cn)。项目采用 [MIT 许可](LICENSE)。

<p align="center"><sub>哦咦，醒醒！ ⛵</sub></p>
