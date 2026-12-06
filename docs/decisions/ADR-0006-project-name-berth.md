# ADR-0006 项目名 Berth

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人

## 背景

项目需要一个名字。

## 决定

项目名为 **Berth**。命令行为 `berth`，daemon 为 `berthd`，应用为 Berth。内部 crate 用 `berth-` 前缀（例外：纯逻辑库 `term-core`、`term-proto` 在仓库内保持这两个目录名，是否发布到 crates.io 时再统一改名，见下）。

## 理由

名字由项目负责人选定。（berth 是「泊位」：船靠岸的位置，可作 worktree 是 agent 停靠位置的比喻；这是本文档的联想，不是已记录的命名由来。）

## 后果与待核对

2026-12-06 的快速检索（不是正式的商标或名称检索）：

- crates.io 上已有名为 `berth` 的 crate（2026-02 创建，关键词 ai/cli/mcp/server-manager，下载量很低）。若将来发布到 crates.io，二进制 crate 不能叫 `berth`；`berthd`、`berth-cli`、`berth-core`、`berth-render`、`berth-git` 等当时检索未被占用（可能随时变化，待验证）。`term-core` 在 crates.io 上已被占用，因此发布时应改成 `berth-term-core`。
- GitHub 上存在同名项目 `xinghelee/Berth`（一个 macOS 上的 SSH/终端应用，描述为 Metal 渲染的终端，41 stars），名称上有交集；是否需要区分（副标题、域名、商标）由项目负责人决定（待决）。
- 未做域名、商标、各发行渠道（Homebrew、winget、各 Linux 发行版）的名称占用检索（待验证）。

相关：[README](../../README.md)
