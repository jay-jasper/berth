# S5d 计划 1：撤销关闭 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 界面上关掉的 pane 60 秒内能原样恢复；到期、daemon 停止、删 worktree 时一定结束。

**Spec:** `docs/superpowers/specs/2026-12-15-s5d-agent-input-design.md` 5.1。

## 定下的细节

- daemon 把记录从 `State` 挪到 `closed`（对所有客户端等于没有了），`PaneRt` 留着：输出照收、屏幕照更新。`update()` 改的是挪走的那份，恢复时就是最新的。
- `ClosePane.undo`：界面带上，CLI 加 `--undo` 才带。`Ack.undo_secs` 说能恢复多久（0 = 已经结束）。
- `UndoClose { pane }`：空 = 最近关的。应答里是 pane 的 id，窗口选中它。`berth pane undo-close [PANE]` 同。
- 等待期间进程自己退出了：照样能恢复来看输出，到期才丢。
- 到期时刻存在 `panes.closed_until_ms`（0 = 没关）。daemon 停止时先结束它们、等退出；daemon 崩溃后重启：没到期的接着等，过期的结束。
- hook 要人答的（Feed）当场交还；通知、收件箱一律不记。
- 没有 pane 的窗口也看得见提示。

## Review Focus

1. 没有漏网的进程：到期、停止、崩溃重启、恢复途中到期、删 worktree、连按、超过 20 个。
2. 关掉期间不打扰：通知、收件箱、Feed、剪贴板、焦点。
3. 恢复之后一切照常：订阅、尺寸、attach、状态、目录、worktree 归属、持久化。
4. 新旧互通：旧 daemon、旧窗口。

### Task 1: 协议、存储、配置
### Task 2: daemon
### Task 3: 窗口与 CLI
### Task 4: 测试、文档、终审
