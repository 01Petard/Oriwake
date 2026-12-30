# 构建与验收

在 macOS 15 或更新版本上安装 Xcode 命令行工具和支持 Rust 2024 的稳定工具链。以下命令从仓库根目录执行。脚本按当前 Mac 的架构构建。

## 本地构建

```sh
cargo fetch --locked
cargo fmt --check
cargo test --locked
bash scripts/build.sh --frozen
codesign --verify --deep --strict --verbose=2 dist/Oriwake.app
```

首次获取依赖需要网络。`--frozen` 要求缓存齐全且锁文件不变。发布配置使用 Thin LTO 并移除符号。打包脚本在临时目录创建应用，验证签名和文件清单后再替换旧应用。清单只允许主程序、Info.plist、图标、编译产物校验值和签名。演示文稿模板已编入程序，无需另行复制。

脚本优先选择 Developer ID Application，其次选择 Apple Development。可通过 `CODESIGN_IDENTITY` 指定证书。没有证书时，首次构建使用临时签名。若已有证书签名的应用，脚本会保留该应用并报错。明确接受重新授权时可运行 `CODESIGN_IDENTITY=- bash scripts/build.sh --frozen`。

## 分层验收

先构建应用，再在同一终端中设置可执行文件路径。

```sh
app="$PWD/dist/Oriwake.app/Contents/MacOS/oriwake"
```

以下四项会操作真实应用或访问网络，按需单独运行。

单独运行 `"$app" --check-wallpaper-live` 会打开 WallpapersCraft 并保存一张 4K 花草壁纸到下载目录。

单独运行 `"$app" --check-home-live` 会在系统终端列出家目录非隐藏条目，并核对计数与退出状态。

运行 `"$app" --check-open-baidu` 会向系统默认浏览器提交百度首页，核对前台进程与应用路径。它不检查网页正文。

单独运行 `"$app" --check-bili-live` 会显式使用内置播放器访问哔哩哔哩并播放视频。仅在同一视频的播放时间递增后通过。该测试需要网络和图形会话。

普通测试覆盖对话、任务、工具、文档和诊断逻辑。标记为 ignored 的用例需要真实服务。原生界面验证需要已登录的图形桌面。

```sh
"$app" --smoke
"$app" --check-duplex
"$app" --check-task-presentation
"$app" --check-voice-continuation
"$app" --check-guided
mkdir -p dist/preview dist/preview-dark
"$app" --settings-preview "$PWD/dist/preview"
"$app" --settings-preview "$PWD/dist/preview-dark" --dark
python3 scripts/acceptance.py --only dataflow --out dist/dataflow.json
```

预览使用示例会话。检查输入框、按钮状态、设置侧栏、长文本换行和权限提示。数据流场景使用临时目录验证留存清单及脱敏导出。场景定义见 [acceptance.py](../scripts/acceptance.py)，可用 `--only` 指定多个逗号分隔的场景。

`--check-task-presentation` 验证展开、收起、三个面板独立的位置记忆和结果保留。`--check-voice-continuation` 注入合成听写事件，检查更正、附和、停止和接管。`--check-guided` 检查编译预览、排队、取消和原生 WebKit 内的模拟视频时钟。该命令不连接真实站点，也不启动真实终端。单元测试会在独立临时目录用系统编译器运行两份固定示例。

重测时将下列结果分开记录。模拟通过不能推导线上成功率。

| 验收 | 通过条件 |
| --- | --- |
| 改口与取消 | 重复 20 次。旧版本不能新增写入，迟到决定不重复提交 |
| YouTube 实站 | 独立打开 10 次，目标至少 9 次核实同一视频开始播放并定位。广告、登录和网络错误单列，禁止误报成功 |
| Terminal 实窗 | 确认后打开独立窗口。分别核对源码、两个退出码与标准输出。重复 10 次，目标至少 9 次完成 |
| 界面 | 检查深浅色、减少动态效果、全屏、跨屏拖动、隐藏后唤起、快捷键与置顶开关 |

省略 `--only` 会运行全部场景。部分场景会操作当前桌面、读取屏幕、访问麦克风或产生模型费用。请在专用测试账号中执行，先确认权限与服务配置。截图验收无法验证真实语音。分别用系统听写和豆包双工检查开麦、停止、打断和断网反馈。

## 提交前检查

1. 用 `git status --short` 检查新增文件。确保图标、示例截图、脚本和模块源码均已纳入版本控制。
2. 运行上方的格式检查、测试和构建。用 `cargo clippy --locked --all-targets` 检查新增警告。
3. 暂存后运行 `git diff --cached --check` 和 `git diff --cached --stat`。按[安全说明](../SECURITY.md)核对历史、截图与签名材料。

## 分发

以下命令为 Apple 芯片构建生成本地压缩包。版本取自 [Cargo.toml](../Cargo.toml)，Intel 构建使用 intel 后缀。

```sh
ditto -c -k --keepParent dist/Oriwake.app dist/Oriwake-1.0.0-macos-arm64.zip
unzip -l dist/Oriwake-1.0.0-macos-arm64.zip
```

更名后仍使用 `cn.xiaofuge.ai`、旧数据目录与钥匙串服务。升级前退出旧版，避免同时运行两个使用同一历史库的程序。用测试账号分别核验偏好、钥匙串、历史读取与系统权限。回退时退出新版，再打开保留的旧应用，不删除共用数据。应用文件改名和本地签名变化仍可能触发系统重新授权。

本地打包不执行公证。[发布工作流](../.github/workflows/release-macos.yml) 支持手动触发，也接受与 Cargo 版本一致的 v 前缀标签。两种架构分别构建。配置完整凭据后，工作流使用 Developer ID 和强化运行时签名，向 Apple 提交公证，将公证票据附到应用并验证，再重新压缩发布。

### GitHub Actions 配置

普通分支推送不会发布安装包。手动运行发布工作流也会创建或更新正式 Release。请仅在可信提交上运行，并先核对 Cargo 版本、Info.plist 和目标标签。

| 仓库 Secret | 用途 |
| --- | --- |
| `APPLE_CERTIFICATE` | 含私钥的 Developer ID Application 证书，导出为 P12 后做 Base64 编码 |
| `APPLE_CERTIFICATE_PASSWORD` | 解锁 P12 文件 |
| `APPLE_SIGNING_IDENTITY` | 钥匙串中的完整签名身份 |
| `APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID` | 公证账号、应用专用密码和团队 ID |

未配置上述六项凭据时，工作流使用临时签名并跳过公证。只配置部分凭据会停止发布。两个架构都通过测试和签名检查后，工作流统一发布压缩包和 SHA256SUMS.txt。发布后请核对两个附件是否齐全。仓库不需要配置内容模型或语音服务密钥来打包。
