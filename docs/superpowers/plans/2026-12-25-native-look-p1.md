# 原生风格 第一步：平台数值表、系统主题、减少动态效果

**Spec:** docs/superpowers/specs/2026-12-25-native-look-design.md（§1、§2）

## Global Constraints
- 平台差异只在 `berth_theme::metrics::Metrics` 一张表与少数开关里；界面代码不按平台分支写数值。
- 默认主题不变；「系统」主题是可选的一项。
- 不在本机开窗口；外观由 CI smoke 截图与用户验收。

## Task 1：数值表
- Create `crates/berth-theme/src/metrics.rs`：`pub struct Metrics`（正文 / 小字 / 说明字号；按钮高、圆角、左右内边距；输入框高、圆角、
  聚焦样式；开关宽高；分段控件高、圆角、选中样式；侧栏行高、圆角、选中样式；图标线宽与大小；标题区高），
  `pub fn for_os(os: Os) -> Metrics`，数值照 spec §1 的表。
- `Density::row_height` 改成以 `Metrics.sidebar_row` 为标准档（紧凑 −4、宽松 +4）。
- Test：三个平台的表齐全、在合理范围（字号 9–16、控件高 18–40）；macOS 按钮 22、Windows 32、GNOME 34。

## Task 2：自己画的控件取表
- `berth-shell` 的 `look()` 带上 `Metrics`；`text_button`、`icon_button`、`small`、表单控件（输入框、开关、分段、下拉、按钮）、
  侧栏行、标签条、标题区高度、Chat / Feed 卡片里写死的字号与尺寸都换成取表。
- 侧栏选中样式：macOS 强调色底白字（失焦灰底）、Windows 左边强调色条、GNOME 浅灰底。
- 图标线宽取表。
- Windows 字体改 Segoe UI Variable（取不到 nsh 自己退回）。

## Task 3：「系统」主题
- `berth-theme` 加内置主题 `system`：种子颜色由调用方给（强调色、深浅），`resolve` 时用系统值替换。
- 外观页主题列表第一项「系统」。
- `berth-shell` 读 nsh 的 `accent_color()`、`dark()`，变了就重新算主题并重画。
- Test：给不同的强调色与深浅，`system` 主题算出的 accent、背景随之变；别的主题不受影响。

## Task 4：减少动态效果
- 动效 = 外观页的「动效」开关 且 系统没开「减少动态效果」（nsh `reduce_motion()`）。
- Test：`motion_on(form, reduce)` 的四种组合。

## Review Focus
- 平台没给强调色（Linux 没有门户）时「系统」主题退回默认强调色，不崩。
- 用户在 `[appearance]` 里自己写的字号、圆角仍然优先于平台表。
- 改了系统深浅 / 强调色但用户没选「系统」主题：什么都不变。
- 侧栏选中样式在窗口失焦时的颜色（macOS 灰底）不和「未读」小点撞色。
- 字号整体变了以后侧栏截断宽度的计算（按列数）不溢出。
