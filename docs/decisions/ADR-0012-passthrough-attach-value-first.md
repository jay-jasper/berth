# ADR-0012 passthrough 模式的 `berth attach`，路线图价值先行

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（设计评审，见 [reviews/2026-12-06](../reviews/2026-12-06-design-review.md)）

## 背景

初稿把 worktree、状态、Last-Turn Diff、Review 这些差异化功能排在 P3，要在自研内核上投入 6–9 个月后才第一次验证产品价值；同时 2 人 8–11 个月覆盖全部三平台工作量的估算偏乐观（ADR-0002 自己估计 term-core 单项就要 1 名资深工程师 4–6 个月）。

## 决定

1. 提供 `berth attach <pane>`：用户在自己现有的终端（Ghostty、iTerm2、Windows Terminal 等）里运行，`berth-pty` 的原始字节**直接透传**给该终端（dtach 式）。daemon 里的 term-core 并行解析同一份字节，用于 capture、搜索和状态判断，其缺陷不影响用户看到的画面。
2. 路线图改为价值先行（[12](../12-roadmap.md)）：P1 交付「无界面闭环」（daemon、`berth-pty`、CLI、attach、worktree、hook 状态、Last-Turn Diff、Review 窗口），约第 4 个月开始自用；自研终端画布在 P2 取代 attach 成为主体验。
3. attach 长期保留为可选功能，但不是产品主体验。
4. 工期重估为 2 人约 10–13 个月到 MVP（估算；同日竞品调研纳入新功能后调整为约 11–14 个月，见 [12](../12-roadmap.md)）；首个对外版本按 P0 结果错开发布平台（[13](../13-risks.md) Q3）。

## 理由

- 产品假设（状态 + 回合 diff + 回传 agent 的闭环是否有用）提前约 4–5 个月得到验证；
- 自用过程自动产出真实回放语料，供 term-core 回归；
- 不违反约束：用户的终端是外部程序，不进产品依赖图。

## 后果（含代价）

- 同一 pane 同一时间只能有一个 attach 端；重新 attach 时抖动 PTY 尺寸触发重绘。
- 产品定位有被拉向 herdr 式「跑在现有终端里」的风险：文档与 UI 明确 attach 是过渡与可选。
- 总工期比初稿长约 2 个月；TSF、完整无障碍、dmabuf、远端自动上传移到 P4。

## 考虑过的备选

- 维持初稿顺序：差异化最晚交付，产品风险后置。
- 先用现成内核过渡：与 [ADR-0002](ADR-0002-own-kernel-no-libghostty.md) 冲突。

相关：[10](../10-agent-cli.md)、[12](../12-roadmap.md)
