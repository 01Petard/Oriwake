# 紧凑条改版：Skydive 风格的小胶囊

## 样式

- 尺寸由 430×66 收到 300×40，圆角改为全胶囊（半径 20）。
- 配色取自应用图标与 Skydive 的 stratos 深蓝：竖向渐变 `#192342 → #0F162C → #090D1B`，左侧叠一层青色→天蓝的轮廓光，0.7pt 半透明描边。
- 声波缩为 5 根 2.4pt 圆角竖条，青色→天蓝→紫罗兰渐变；麦克风开启时整体提亮，并随音量按新几何跳动。
- 右侧三个控件收为 24/26pt 命中区：滑杆（设置）、上箭头（展开）、30pt 圆形麦克风按钮（听写中变为亮蓝底白图标，显示停止时切换为珊瑚红的停止键）。
- 输入框 11.5pt 单行（152pt 宽），占位文字「输入消息，或点击麦克风」；下方 9.5pt 小字显示模型名，任务或听写进行中变为青色并显示进度。

## 位置与拖动

- 首次启动默认显示紧凑条，位置在可见屏幕顶部居中、菜单栏下方 6pt（`dock_point`）。
- 整个胶囊底板是拖动手柄（`WaliGripView` 的 `mouseDown/mouseDragged/mouseUp`），按住空白处拖动会实时限制在当前屏幕可见区域内；松手 0.45 秒后把位置写入 `islandX/islandY`，下次启动恢复（越界时自动夹回屏幕内）。
- 在空白处双击回到顶部居中（`dock_island`）。
- 位于顶部锚线的紧凑条展开对话时向下生长并保持居中，收起后回到原位（`target` 中的锚线判断）；拖到其他位置后仍保持底边不动、左右居中夹紧。

## 代码位置

- `src/native/island.rs`：常量与几何、`mini_plate`、`wave_mini`/`paint_wave`、拖动与定位函数、`track_position`/`dock_island`、单元测试 `docked_bar_opens_downward_and_returns`、`drag_stays_on_screen`。
- `src/native/ui.rs`：紧凑条控件布局、默认进入紧凑条（`useIsland` 未设置时视为 true）。
- `src/native/mod.rs`：`tick` 中调用 `track_position`。
