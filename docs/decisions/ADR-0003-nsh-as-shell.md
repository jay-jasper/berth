# ADR-0003 nsh 做外壳

- 状态：已采纳（三平台细节待 P0 spike 验证）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人

## 背景

需要跨平台的窗口、分屏容器、侧栏、设置、列表、文本输入、菜单、托盘。nsh（longbridge/nsh）是 Rust 核心的跨平台原生 UI 框架：macOS 用 AppKit，Linux 用 GTK 4.14+，Windows 用 Win32 + Direct2D（均已确认，见 [06](../06-shell-nsh.md)）。自己用 AppKit、Win32、gtk4-rs 各写一套外壳工作量约三倍（估算）。

## 决定

窗口、分屏、侧栏、设置、Review 与 Chat 面板等普通控件用 nsh；终端和 diff 正文的画布自研，作为 `NativeComponent` 挂进去。外壳只经 `ShellHost` 接口访问。

## 理由

- 三个桌面后端都有 `NativeComponent`（已确认）；macOS 和 Windows 的嵌入、键盘与 IME 机制已在源码层面确认，Linux 的 GtkWidget 嵌入已确认。
- 省掉大量普通控件工作，并给将来 iOS 伴侣端留路。

## 后果（含代价）

- nsh 建仓约 7 周、API 每周在变：锁定 git rev 并 vendor，升级单独开分支回归。
- 三平台确定性不同：Windows 有 airspace；Linux 无组合输入让路、wgpu 画面只能纹理交接（[06](../06-shell-nsh.md)）。
- 许可证字段不一致，需向上游确认（[13](../13-risks.md) Q6）。
- **前提条件**：终端与 diff 正文不走 nsh 的 Canvas、Shader、GPU view；`ShellHost` 使每个平台都能单独换成纯原生外壳；第一步是三平台 spike。
- 某个平台 spike 不通过时：fork / 上游 PR / 该平台换纯原生外壳（AppKit、Win32、gtk4-rs）。

## 考虑过的备选

- 纯原生三套外壳：确定性最高，工作量约三倍；作为每平台的后备实现保留。
- GPUI + gpui-kit：按约束不采用。
- wgpu + winit 全自绘 UI：1–3 人不建议。

相关：[06](../06-shell-nsh.md)、[12](../12-roadmap.md)
