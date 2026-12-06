# ADR-0001 不用 Web 栈

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人

## 背景

同类产品里，Orca 是 TypeScript + Electron + xterm.js（WebGL）+ React Native（已确认，见 [14](../14-references.md)）。项目要求「原生、无 Web 栈」，并且要摆脱 Web 栈在内存、启动、输入法与系统集成上的开销和不确定性。

## 决定

Berth 自己的界面和终端渲染不使用 Electron、WebView、xterm.js，也不使用任何以 Web 技术渲染界面的框架。外壳用 nsh 的原生后端，画布用自研 wgpu 渲染器。

## 理由

- 终端的 IME、选区、滚动惯性、高 DPI、无障碍需要直接控制；自绘画布本来就要做这些，嵌浏览器引擎得不到更多（[07](../07-input-ime-a11y.md)）。
- 内存预算（10 个 pane × 5 万行的滚动区 ≤ 160 MB，进程基线另定相对目标，估算）与浏览器引擎的基线开销冲突（[11](../11-testing-perf.md)）。
- 与「参考项目里最像的那个（Orca）」形成差异。

## 后果

- 预览网页**不嵌入**浏览器引擎：只通过 CDP 控制一个外部浏览器进程（[09](../09-ui-blocks.md) 第 5 节），首版不做。
- nsh 本身在 Windows、macOS 等平台带 WebView 元素（已确认），Berth **不使用**这些元素；nsh 的 TSX/QuickJS 运行时也不用，界面用纯 Rust 写。
- 失去的东西：直接复用 Web 生态的组件（语法高亮、Markdown 渲染等要自己用原生或 Rust 库做，如 tree-sitter）。

## 考虑过的备选

- Electron + xterm.js：成熟，但与目标相悖。
- Tauri / WebView 外壳 + 自研内核：仍有 Web 栈，且 IME 与无障碍问题依然存在。

若将来要嵌入网页，需要新的 ADR 取代本条。

相关：[00](../00-overview.md)、[06](../06-shell-nsh.md)、[09](../09-ui-blocks.md)
