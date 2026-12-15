# S5c 计划 1：命令标记、失败红条、当前目录 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 Berth 里开的 zsh / bash 自己报告命令边界；失败的命令左边有红条；新 pane 落在当前 pane 的目录。

**Spec:** `docs/superpowers/specs/2026-12-15-s5c-command-blocks-design.md` 5.1、5.2、5.3 第一条、5.4 第一条、5.5。

## 定下的细节

- **编号跟着行走**：`A` 给光标所在的行记上命令编号（`RowMeta::command`），滚动、进历史、淘汰都跟着行。退出码、文字、输出的起止在按编号的表里。
- **起止是点不是行**（绝对行号 + 列）：bash 的提示符可能接在没换行的输出后面。
- **清屏**：shell 在画提示符时会自己擦屏（zsh 画之前发 `ESC[J`，Ctrl+L 发 `ESC[H ESC[2J`）。擦掉的行去掉编号；这时还开着的提示符如果哪一行都不在了，
  就记到光标所在的行。
- 同一行连着两个 `A`（用户另装了集成）是同一条；没有开着的命令时的 `D` 不算。没有 `C` 的 `D`（旧 bash）照样记退出码，没有输出范围。
- **进了历史才结束的命令**：窗口缓存着那一行，旧的样子里还没有退出码。增量里带上刚结束的命令（编号、退出码），窗口按编号盖上。
- 退出码 0、130（Ctrl+C）、141（SIGPIPE）不算失败。
- 命令文字：每条最多 4 KiB，全部合计最多 1 MiB（旧的先丢文字），表最多 10000 条。
- 目录：`NewPane.near` 给出「挨着哪个 pane」，daemon 用那个 pane 的当前目录，没有时用 `cwd`。
- 开关 `[shell] integration`；daemon 用环境变量 `BERTH_SHELL_INTEGRATION=1` 告诉集成脚本。

## Global Constraints

- 不动用户的文件；集成的每一段出错时 shell 照常可用，`$?` 不变。
- 协议只加不改；没有标记时每帧不多做事。

## Review Focus

1. 集成脚本：`$?`、`set -u`、`set -e`、用户的 `precmd` / `PROMPT_COMMAND`（字符串与数组）/ `PS0` / `DEBUG` trap、`promptvars` 关掉、多行命令、
   非 ASCII、控制字符、很长的命令、`HISTCONTROL`。
2. 内核：乱序与伪造的标记、备用屏、清屏、局部滚动、取回行、淘汰；内存上限。
3. 增量：已进历史的命令结束时的通知、落后之后的快照、两个窗口。
4. 目录：程序给的路径不可信；主机名判断；路径不在了。

### Task 1: 内核
### Task 2: 协议、daemon（增量、目录、配置）
### Task 3: zsh / bash 集成
### Task 4: 窗口：红条、新 pane 的目录
### Task 5: 测试、文档、终审
