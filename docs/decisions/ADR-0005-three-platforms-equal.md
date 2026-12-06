# ADR-0005 macOS、Linux、Windows 三平台同等

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人

## 背景

最初的方案只做 macOS，Linux 与 Windows 放在「之后」。最终约束是三平台都是一等公民。

## 决定

macOS、Linux、Windows 同等对待：每个功能的设计必须写清三个平台的做法，做不到的写明替代方案；Windows、ConPTY、Linux GUI 不再放进「第一版砍掉」清单；CI 从 P0 起就是三平台矩阵。

## 理由

用户群与 agent 工具链覆盖三个平台；后补平台时，内核、协议、渲染接口都会被 macOS 假设污染，返工成本更高。

## 后果（含代价）

- 工期估算：到产品 MVP 约 8–11 个月（估算），比只做 macOS 的 6–9 个月多约 30–40%。
- 第一步改为 4–6 周的三平台 spike（[12](../12-roadmap.md)）。
- 新增的复杂度：三套 IME、三套字体后端、三套无障碍、三套进程回收、ConPTY（随包 OpenConsole）、Job Object、Named Pipe、ReFS 块克隆、Wayland/X11 碎片化（[13](../13-risks.md)）。
- 「同等」指设计与能力同等；是否同时发布见 [13](../13-risks.md) Q3。

## 考虑过的备选

- macOS 先行、其他平台后补：工期短，但后补成本高，且与约束不符。
- 仅 macOS + Linux：被排除。

相关：[00](../00-overview.md)、[03](../03-daemon.md)、[12](../12-roadmap.md)
