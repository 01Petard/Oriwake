<div align="center">
  <img src="resources/logo/AppIcon.png" width="88" height="88" alt="WaLi-Skydive 图标">
  <h1>WaLi-Skydive</h1>
  <p><strong>说出你想做的事，看着 WaLi 在 Mac 上一步步完成。</strong></p>
  <p>一款常驻悬浮岛的 macOS 原生助手，支持文字对话、语音输入、桌面操作、网页检索和文档生成。</p>
  <p>
    <img src="https://img.shields.io/badge/macOS-15%2B-18181B?logo=apple&logoColor=white" alt="macOS 15 及以上">
    <img src="https://img.shields.io/badge/Rust-2024-B4532A?logo=rust&logoColor=white" alt="Rust 2024">
    <img src="https://img.shields.io/badge/UI-AppKit-007AFF" alt="原生 AppKit 界面">
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-218B65" alt="MIT 许可"></a>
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
    <a href="docs/architecture.md">工程结构</a> ·
    <a href="docs/development.md">构建与验收</a>
  </p>
</div>

<p align="center">
  <img src="docs/images/chat.png" width="536" alt="WaLi 对话窗口与底部输入区">
</p>

## 你可以用它做什么

| 能力 | 试着这样说 |
| --- | --- |
| 桌面操作 | 「打开计算器，算一下 128 × 36。」 |
| 屏幕定位 | 「帮我圈出当前窗口的保存按钮。」 |
| 网页检索 | 「查一下 Rust 2024 有哪些变化，附上来源。」 |
| 文档生成 | 「把刚才的调研结果整理成一份演示文稿。」 |
| 表格编辑 | 「把这份 Excel 表格的表头加粗。」 |

任务进行时，展开进度可以查看执行步骤。想补充要求就继续输入，想中止任务就清空输入框，点击红色停止按钮。

## 开始使用

### 1. 先练习一次桌面操作

展开悬浮岛，选择 **练习桌面操作**，点击发送。WaLi 会在练习文稿中勾选「自动保存」，点击「预览」，等到页面显示「预览完成」。

这一步**无需模型密钥**，也不会操作其他应用。还没有安装应用时，可先按[本地运行](#本地运行)构建。

### 2. 连接自己的模型

打开 **设置 → 模型设置**，填写 API Host、API Key 和 Model。核对面板中的请求地址，点击「测试模型连接」，成功后选择「保存并使用」。

<details>
<summary>查看模型设置界面</summary>

<p align="center">
  <img src="docs/images/settings.png" width="676" alt="模型设置面板中的服务地址、密钥、模型与语音选项">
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

系统听写不可用时，WaLi 不会自动切换到云端识别。升级后，旧版听写引擎选项不再生效，分句朗读使用 macOS 系统声音。

> [!NOTE]
> 看屏任务可能会将截图或识别文字发送给所选模型。开始前请收起无关窗口。密钥保存在 macOS 钥匙串中，历史记录与诊断文件的位置见[使用指南](docs/usage.md#隐私与本机数据)。

## 本地运行

需要 **macOS 15 或更高版本**、Xcode 命令行工具和支持 Rust 2024 的稳定工具链。在仓库根目录运行以下命令。

```sh
bash scripts/build.sh
open dist/WaLi-Skydive.app
```

首次构建需要获取 Cargo 依赖。缓存齐备后，可用 `bash scripts/build.sh --frozen` 离线打包。应用不捆绑语音模型，构建脚本也不会下载模型。

开发前可先阅读[工程结构](docs/architecture.md)，了解一次请求如何从输入框进入模型、调用工具并核验结果。测试、界面预览与签名步骤见[构建与验收](docs/development.md)。

## 常见问题

<details>
<summary>模型连接正常，为什么只能聊天，不能操作桌面？</summary>

桌面任务需要模型同时支持 Chat Completions 和工具调用。先确认当前模型支持工具调用，再到「系统设置 → 隐私与安全性」检查 WaLi 的辅助功能权限。

</details>

<details>
<summary>系统听写提示资源不可用怎么办？</summary>

在「系统设置 → 键盘」中启用中文听写，确认设备支持设备端识别，并检查麦克风和语音识别权限。资源未就绪时可以继续打字。

</details>

<details>
<summary>重新构建后，为什么又提示授权？</summary>

临时签名会随构建变化。若旧授权失效，请核对应用路径，移除失效的授权记录，再为当前应用授权并重启。经常在本机开发时，建议使用固定的签名证书。

</details>

## 鸣谢与许可

感谢原作者 [小傅哥](https://bugstack.cn)。项目采用 [MIT 许可](LICENSE)。
