# 构建与验收

在 macOS 15 或更新版本上安装 Xcode 命令行工具和支持 Rust 2024 的稳定工具链。以下命令从仓库根目录执行。脚本按当前 Mac 的架构构建。

## 本地构建

```sh
cargo fetch --locked
cargo fmt --check
cargo test --locked
bash scripts/build.sh --frozen
codesign --verify --deep --strict --verbose=2 dist/WaLi-Skydive.app
```

首次获取依赖需要网络。`--frozen` 要求缓存齐全且锁文件不变。发布配置使用 Thin LTO 并移除符号。打包脚本在临时目录创建应用，验证签名和文件清单后再替换旧应用。清单只允许主程序、Info.plist、图标、编译产物校验值和签名。演示文稿模板已编入程序，无需另行复制。

脚本优先选择 Developer ID Application，其次选择 Apple Development。可通过 `CODESIGN_IDENTITY` 指定证书。没有证书时，首次构建使用临时签名。若已有证书签名的应用，脚本会保留该应用并报错。明确接受重新授权时可运行 `CODESIGN_IDENTITY=- bash scripts/build.sh --frozen`。

## 分层验收

普通测试覆盖对话、任务、工具、文档和诊断逻辑。标记为 ignored 的用例需要真实服务。原生界面验证需要已登录的图形桌面。

```sh
app="$PWD/dist/WaLi-Skydive.app/Contents/MacOS/wali-skydive"
"$app" --smoke
mkdir -p dist/preview
"$app" --settings-preview "$PWD/dist/preview"
python3 scripts/acceptance.py --only dataflow --out dist/dataflow.json
```

预览使用示例会话。检查输入框、按钮状态、设置侧栏、长文本换行和权限提示。数据流场景使用临时目录验证留存清单及脱敏导出。场景定义见 [acceptance.py](../scripts/acceptance.py)，可用 `--only` 指定多个逗号分隔的场景。

省略 `--only` 会运行全部场景。部分场景会操作当前桌面、读取屏幕、访问麦克风或产生模型费用。请在专用测试账号中执行，先确认权限与服务配置。截图验收无法验证真实语音。分别用系统听写和豆包双工检查开麦、停止、打断和断网反馈。

## 分发

以下命令为 Apple 芯片构建生成本地压缩包。版本取自 [Cargo.toml](../Cargo.toml)，Intel 构建使用 intel 后缀。

```sh
ditto -c -k --keepParent dist/WaLi-Skydive.app dist/WaLi-Skydive-0.8.0-macos-arm64.zip
unzip -l dist/WaLi-Skydive-0.8.0-macos-arm64.zip
```

本地打包不执行公证。[发布工作流](../.github/workflows/release-macos.yml) 支持手动触发，也接受与 Cargo 版本一致的 v 前缀标签。两种架构分别构建。工作流使用 Developer ID 和强化运行时签名，向 Apple 提交公证，将公证票据附到应用并验证，再重新压缩发布。
