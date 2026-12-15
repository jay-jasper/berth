# S5c 计划 2：跳转与复制输出 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一个键跳到上一条 / 下一条命令；一个键复制一条命令的输出，再按一次复制命令本身。

**Spec:** `docs/superpowers/specs/2026-12-15-s5c-command-blocks-design.md` 5.3 第二条、5.4 第二、三、五条，5.5 第二条的悬停提示（计划 1 漏了）。

## 定下的细节

- 只跳到**跑过的**命令：现在这个空提示符、空回车留下的提示符跳过。
- 「当前这条」= 上一次跳到的。它还在画面上时从它往上、往下找；滚走了就从画面边上找。回到底部（打字、`Cmd+End`）或行号作废时清掉。
- 提示符放到画面第一行；离底部不足一屏时画面停在底部，靠左边的竖条指出是哪条。
- 复制前再问一次 daemon：命令可能刚跑完，行号可能变了。没有当前这条时问「最近跑完的」。
- 输出的起止点核对过才给：起点在提示符之后、终点不超过下一条的提示符；对不上当作没有输出范围。
- 还在跑的命令：输出到屏幕光标为止。
- 输出末尾的一个换行不复制。「再按一次」= 还选着那一段输出时再按。
- 一次只有一个 `CommandFetch` 在路上，没答之前再按不算。旧 daemon 不答：按了没有反应。

## Review Focus

1. 行号：请求在路上时有新输出、取回行、清屏、换 pane、断线；备用屏。
2. 复制出来的与选中的一致；剪贴板不被空的或别的命令的内容盖掉。
3. 十万行历史里找一条，占用 daemon 状态线程的时间。
4. 快捷键在三个平台上不和已有的冲突。

### Task 1: 内核与协议：`CommandFetch` / `CommandInfo`
### Task 2: 窗口：跳转、当前条、复制、提示
### Task 3: 侧栏悬停显示目录
### Task 4: 测试、文档、终审
