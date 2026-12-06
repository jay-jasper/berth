# ADR-0011 agent 信号按可信度分级；回合边界默认只认 hook

- 状态：已采纳（各 agent 的 hook 细节待 P0 信号调研，见 [15](../15-agent-signals.md)）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（设计评审，见 [reviews/2026-12-06](../reviews/2026-12-06-design-review.md)）

## 背景

状态环和 Last-Turn Diff 的回合边界是产品的核心差异化，但三种信号来源（OSC 7501、agent hook、启发式）在初稿里全是「待验证」，P0 一项都没覆盖。另外 OSC 7501 没有 MAC：`cat` 一个文件、SSH 远端的输出都能伪造 `working`/`done`，而初稿让它直接触发 baseline 捕获。

## 决定

| 来源 | 可信度 | 用于状态环 | 用于回合边界（触发 baseline 捕获） |
|---|---|---|---|
| hook，经 `berth hook <事件>` 上报 | 高：daemon 校验调用方 pid 属于该 pane 的进程树（以 `berth-pty` 为根，[ADR-0009](ADR-0009-pty-holder-process.md)） | 是 | 是（默认唯一来源） |
| OSC 7501 | 低：任何输出都能伪造 | 是（参考信号） | 默认否；用户可按 app 显式开启 |
| 用户在 agent pane 里按回车的时刻 | 低 | 否 | 没有 hook 时的兜底，UI 标注「精度低」 |
| 屏幕规则（进程识别 + 每个 agent 一份声明式屏幕规则，参考 herdr TUI） | 推测 | 是，标注「推测」 | 否 |

- 由 OSC 7501 引起的桌面通知标明来源 app 和「来自终端输出」，并限速。
- 屏幕规则（2026-12-06 竞品调研后补充）：每个 agent 一份声明式规则文件（语义区域 + 匹配原语 + 防抖，判 `blocked` 从严），附带 `berth agent explain` 输出命中证据；规则随版本发布，用户可本地覆盖（[15](../15-agent-signals.md) 第 5 节）。调研印证了本 ADR 的分级：cmux、Orca 都是 hook 优先，Orca 以 OSC 7501 补位，herdr TUI 以屏幕规则兜底（[research](../research/2026-12-06-competitive-research.md)）。
- hook 安装不侵入用户配置：优先启动参数或环境变量注入 → worktree 内被 git 忽略的本地配置 → 需要用户确认的全局修改；不经同意不改用户的全局配置文件。
- P0 增加「agent 信号调研」，产出 [15](../15-agent-signals.md) 的 agent × 信号矩阵。

## 理由

- baseline 捕获决定 diff 是否正确，不能由不受信的输出驱动；
- hook 调用方可以用进程树归属验证，环境变量（`BERTH_PANE_ID`）不行。

## 后果（含代价）

- 不支持 hook 的 agent，回合边界精度低，UI 要如实标注。
- 每个 agent 需要一个适配器（hook 安装、事件映射），并跟踪 agent 版本变化（[13](../13-risks.md) R16）。

## 考虑过的备选

- 只用 OSC 7501：协议干净，但不受信、且主流 agent 是否发出未知。
- 只用启发式：不可靠。

相关：[02](../02-protocols.md)、[04](../04-git-engine.md)、[10](../10-agent-cli.md)
