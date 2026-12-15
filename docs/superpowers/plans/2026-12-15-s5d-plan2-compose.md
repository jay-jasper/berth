# S5d 计划 2：Compose 框 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一个多行输入框给 agent 写长提示：草稿、历史、`@` 文件补全，安全地发送。

**Spec:** `docs/superpowers/specs/2026-12-15-s5d-agent-input-design.md` 5.2。

## 定下的细节

- **核实过的一条**（2026-12-15，公开资料）：agent 正在干活时发过去的文字，Claude Code 排队，Codex CLI 插进当前这一轮（第三方资料；官方文档只写明
  `Tab` 是排队）。都不会丢、不会打断，所以照发，不等空闲。
- 发送是一个请求（`PromptRequest` → `PromptReply` / `Error`），不是命令：窗口要把拒绝的原因写在框里。检查与写入在 daemon 的同一步里做完。
- 文件名单是 agent 的当前目录底下的（`git ls-files -co --exclude-standard`，在那个目录里跑）：插入的相对路径正好能用。最多 5 万个、4 MiB。
  每次打开框取一次，打第一个 `@` 时才取。
- 插入 `@路径 `，带上 `@`：两家都用它引用文件。路径里有空格时写成 `@"路径"`。
- 匹配：文件名开头 > 文件名里有 > 路径里有 > 字母依次出现；同级短的在前。列 8 个。
- 键：`mod+回车` 发送；有候选时上下选、回车或 Tab 插入、Esc 只收起候选；没有候选时 Esc 关掉。输入法正在拼字时这些键都归输入法。
- 历史：框里是空的、或正停在某条历史上时，上下键翻。
- 要从外面改框里的字（翻历史、插入路径、切 pane）时换一个新的输入框（换 key），不去改正在用的那个。
- 多行框关掉系统的自动更正：不然引号、连字符会被换掉。
- 发送成功后关掉框，键盘回到终端。

## Review Focus

1. 绝不发给 shell、绝不替用户回答；检查与写入之间没有空隙；换 pane、关 pane、断线时不发错地方。
2. 草稿与历史：切 pane、收起、别的弹层盖上来、发送失败、发送途中又改了字。
3. 输入法与候选键；每打一个字的开销（五万个文件）。
4. 取文件名单只读用户的仓库；不在仓库里、仓库很大、git 卡住时。

### Task 1: 协议、daemon、`berth-git`
### Task 2: 模型 `compose.rs`
### Task 3: 外壳的多行输入项与键；接到窗口上
### Task 4: 测试、文档、终审
