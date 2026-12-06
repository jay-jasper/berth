# ADR-0015 命令块基于 OSC 133 行标记实现，不为每条命令单独建网格

- 状态：已采纳（P2–P3）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（竞品调研后采纳，见 [research/2026-12-06](../research/2026-12-06-competitive-research.md)）

## 背景

Warp 的 Block 模型（已确认）：shell hook 在 precmd/preexec 时发出 DCS（内含 JSON），每条命令有独立的 command grid 和 output grid，统一放进 BlockList；在此之上提供命令跳转、复制输出、失败标红、书签、Block 内查找、正则过滤、sticky command header、把 Block 附给 agent。代价：自定义 shell 集成协议、后台进程输出混入前台 Block、与 p10k 等 prompt 框架冲突，以及网格模型的根本改变。

Berth 的 term-core 已经按 OSC 133 在 `RowMeta.semantic` 和 `Cell.semantic` 上记录提示符、输入、输出与退出码（[01](../01-term-core.md)、[02](../02-protocols.md)）。

## 决定

- 用 OSC 133 的行标记在单一网格上实现「命令块」视图：上一条/下一条命令、复制某条命令的输出、失败命令（退出码非 0）在左侧标红、书签、限定在一条命令内查找、sticky command header、正则过滤视图（不删行、可反选、可带上下文行）、把某条命令的输出作为 agent 输入（[09](../09-ui-blocks.md)）。
- 不引入自定义 DCS 协议，不改网格模型；shell integration 仍是 OSC 133 + OSC 7（各 shell 的注入脚本见 [02](../02-protocols.md) 第 1 节）。
- 没有 shell integration 的 pane（包括 agent TUI 内部）没有命令块，界面不显示相关操作。

## 理由

- 拿到 Warp Block 模型的大部分交互价值，不承担网格模型改造和私有协议的代价；
- OSC 133 是多个终端共同支持的公开约定。

## 后果（含代价）

- 命令块的边界只在主屏、只在 shell integration 生效时准确；TUI 重绘不会形成命令块（[02](../02-protocols.md) 第 1 节的规则）。
- 不做 Warp 那种 Block 级分享链接（与本地优先冲突）。

## 考虑过的备选

- 照搬 Warp 每命令一网格：交互更强，但改动 term-core 的核心结构，并要维护私有 shell 协议。

相关：[01](../01-term-core.md)、[05](../05-renderer.md)、[09](../09-ui-blocks.md)
