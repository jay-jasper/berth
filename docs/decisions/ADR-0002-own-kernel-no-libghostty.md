# ADR-0002 不用 libghostty，终端内核（term-core）自研

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人

## 背景

可选的现成内核：libghostty-vt（MIT，herdr、Rex、cmux 在用，8 B cell、SIMD，要走 Zig 构建链和 C ABI）、alacritty_terminal（Apache-2.0，Zed 在用，Cell 最多 24 B，没有原生 OSC 133/7501/7577）、vte（解析器）、termwiz / wezterm-term（协议覆盖最全，只能 git 依赖）。（均已确认，见 [14](../14-references.md)。）

## 决定

终端内核（解析器、网格、PageList、滚动、重排、模式、键盘编码、OSC 处理、宽度与字素表）全部自研，纯 Rust，无 IO。**产品依赖图里不出现**任何第三方终端或 UI 库：libghostty、alacritty_terminal、vte、wezterm-term/termwiz、cosmic-text（当终端用）、GPUI、gpui-kit。这些只作为参考实现阅读。

## 理由

- 完全可控，可以针对 agent 场景定制：语义块、状态记录、脱敏 capture、按字节限制的滚动。
- 内核和协议处理（OSC 7501/7577 的 MAC 校验、DEC 2026 在 daemon 侧暂停 delta）与 daemon 架构耦合紧，外部内核都需要在外层拦截或改造。
- 避免 Zig 构建链和 C ABI 进入三平台构建与 CI。

## 后果（含代价）

- 工作量：估算 1 名资深工程师 4–6 个月能让 vttest 主要项和 Claude Code/Codex/Neovim 日常用起来没明显问题，12–18 个月才到 Alacritty 级正确性；Ghostty 从 2022 年开工到 2024-12 发 1.0 用了约两年（已确认）。兼容性长尾是最大风险（[13](../13-risks.md) R1）。
- 缓解：P0 起建回放语料库（P1 起 `berth attach` 自用会持续产出真实语料，见 [ADR-0012](ADR-0012-passthrough-attach-value-first.md)）；用现成内核做**离线差分 oracle**（已允许：只在 `tools/oracle`，不进产品依赖图，`cargo deny` 把关，见 [13](../13-risks.md) Q4）；严格执行砍掉清单；daemon 里保留 `TermEngine` trait，方便测试替身与将来重构。
- 之前「先复用 alacritty_terminal、后替换」的建议撤回。

## 考虑过的备选

- 直接用 libghostty-vt：性能和协议最好，被项目负责人排除。
- 先用 alacritty_terminal 后替换：被排除（约束是不引入）。
- 只复用 vte 解析器（它的 `params.rs` 已处理子参数，已确认存在）：解析器只是最小的一块，网格、重排、宽度、协议处理仍要自写，而且会让依赖图里留下第三方终端库，与「不引入」的约束冲突。

相关：[01](../01-term-core.md)、[02](../02-protocols.md)、[11](../11-testing-perf.md)
