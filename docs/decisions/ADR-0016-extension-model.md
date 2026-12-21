# ADR-0016 扩展机制：CLI 即插件 API + 事件流 + 声明式配置，暂不内嵌脚本运行时

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（竞品调研后采纳，见 [research/2026-12-06](../research/2026-12-06-competitive-research.md)）

## 背景

竞品的扩展机制差异很大（均已确认）：Rex 用 Lua 5.1（action、事件脚本、命令面板提问）；herdr TUI 的插件是「manifest + 任意语言的命令，API 就是整套 CLI」；herdr-app 用 QuickJS mod 绘制整套 UI；cmux 有 `cmux.json`、notification hooks、automation 规则、解释执行的自定义侧栏；Warp 有参数化 Workflows。内嵌脚本运行时意味着沙箱、API 稳定性、三平台打包和安全审查的长期成本。

## 决定

v1 的扩展面只有三样：

1. **CLI 即 API**：`berth` 的全部命令（`--json`、自描述 schema、带 `seq` 的事件流，[10](../10-agent-cli.md)）就是插件和 agent 的接口；外部程序订阅 `berth events` 并调用 `berth` 命令即可实现自动化。
2. **声明式配置**：`berth.toml`（仓库级，可提交）与用户级配置，包括 worktree 生命周期脚本、默认 tab、布局模板（`[layouts]`，`berth layout export/apply`）、参数化快捷命令（`[[commands]]`，`{{arg}}` 参数，枚举选项可由命令动态生成；2026-12-21 已落地，动态选项没有做）、通知规则。仓库里提交的命令首次执行前要用户审批（[04](../04-git-engine.md) 第 2 节）。
3. **用户命令钩子**：通知、worktree 事件可以配置一个外部命令，stdin 收到 JSON（参考 cmux notification hooks、herdr 插件事件）。

不内嵌 Lua、QuickJS 等脚本运行时；是否引入、引入哪种，留给以后的 ADR。

## 理由

- 最小的长期维护面；与「agent 也用同一套 CLI」一致；
- 声明式配置覆盖布局、命令模板、生命周期这些最常见的定制需求。

## 后果（含代价）

- 自定义 UI（cmux 自定义侧栏、herdr-app mod）做不到；
- 事件驱动的自动化需要用户自己写一个常驻程序。

## 考虑过的备选

- 内嵌 Lua（Rex）：配置能力强，但要设计沙箱与 API 版本。
- QuickJS mod（herdr-app）：可定制 UI，但与 `berth-ui-model` + 薄视图的结构（[06](../06-shell-nsh.md)）冲突。

相关：[04](../04-git-engine.md)、[10](../10-agent-cli.md)
