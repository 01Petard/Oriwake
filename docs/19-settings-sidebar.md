# 设置页左侧目录：模型设置 / 授权设置

## 布局

- 设置面（`Surface::Config`）由 536×556 扩为 676×556（`CONFIG_W = 676`，`CONFIG = 556`）。
- 左侧 140pt 侧栏：窗口底色 `wash()`，左上下圆角 25，右侧 0.5pt 分隔线；顶部为返回按钮（tag 18）与「设置」标题。
- 目录两项：`模型设置`（`cpu`，tag 40）、`授权设置`（`lock.shield`，tag 41）。选中项为白底描边圆角卡片 + 加粗文字，未选项悬停有浅灰高亮。
- 右侧两个页面组均放在 `x=140` 的 536×556 区域内，切换只做显示/隐藏：
  - 模型设置：原有全部内容（API Host / API Key / Model、拉取模型、语音对话、测试连接 / 使用）坐标不变，整体右移。
  - 授权设置：标题 + 「一键授权」主按钮（tag 37）、状态提示行、四个权限卡片（辅助功能 / 录屏与系统录音 / 麦克风 / 文件与文件夹）、重启提示卡（tag 38）、底部说明。
- 每次打开设置或返回时重置到「模型设置」；`--settings-preview` 额外导出 `auth.png`。

## 授权状态复用

- `permissions::Access` 抽出 `Snapshot`（按钮标题/色调、待重启项、提示文案、桌面访问状态）。
- `Access::probe()` 带 800ms 节流，聊天里的权限浮层与设置页共用；`Access::refresh()` 应用 Snapshot 到浮层，`Settings::apply_access()` 应用到设置页。
- 设置页处于授权页时 `tick` 每 800ms 拉取一次快照；点击去开启 / 一键授权 / 重启应用仍复用 `App::access_action` 的 31–38 号动作。

## 代码位置

- `src/native/settings.rs`：侧栏与授权页构建、`show_tab`/`apply_access`、`configure` 40/41 分支。
- `src/native/permissions.rs`：`Snapshot`、`probe`、`snapshot`、`recheck`、`tone_color`。
- `src/native/island.rs`：`CONFIG_W`、预览导出 `auth.png`。
- `src/native/mod.rs`：`handle` 放行 40/41；`tick` 在设置授权页刷新快照。
