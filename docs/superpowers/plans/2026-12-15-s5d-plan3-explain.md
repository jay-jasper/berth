# S5d 计划 3：状态解释 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `berth agent explain [PANE] [--json]` 说清楚一个 pane 的 agent 状态依据什么、为什么、能不能往里发文字。

**Spec:** `docs/superpowers/specs/2026-12-15-s5d-agent-input-design.md` 5.3。屏幕规则不做（决定 3）。

## 定下的细节

- 仲裁自己记着：每个来源最后一次说了什么、什么时候；现在的状态按哪条规定的、什么时候。只记，不改仲裁。
- 输出里只有事件名、状态词、程序名与时间。**不含** agent 的消息、标题、提示词、命令、工具输入。
- 「能不能发」直接用发送时的那套检查（`deliverable`），不另写一份。
- 不写 PANE 时用 `BERTH_PANE_ID`。

## Review Focus

1. 解释和仲裁的真实行为一致；记录不改变任何一次仲裁的结果。
2. 输出不泄露载荷内容；程序给的字符串（app、事件名）去掉控制字符、限长。

### Task 1: 仲裁记依据、协议、daemon
### Task 2: CLI、测试、文档、终审
