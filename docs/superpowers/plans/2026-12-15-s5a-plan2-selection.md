# S5a 计划 2：选区、复制、粘贴确认 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 鼠标选字（可以跨进历史）、复制；往不支持括号粘贴的程序粘多行时先确认；Linux 的主选区。

**Spec:** `docs/superpowers/specs/2026-12-15-s5-daily-terminal-design.md` 6.4、6.5。

## 定下的细节

- **选区的端点是格子之间的缝**（离鼠标最近的那条），不是格子：拖过半格才算选中它，选一个字也能做到。
- **归谁在按下时定**：按着 Shift、程序没要鼠标、或者正在翻看 → 窗口；否则归程序。拖动与松开跟着那次按下。
- **宽字符**：有一半落在范围里就整个算。窗口画高亮与 daemon 拼文本用同一个函数（`term_core::selection::snap`）。
- **拼文本**（`Terminal::selection_text`）：自动折行的两行直接接上；真的换行处去掉行尾空白再加换行，但范围停在行中间时用户选到的空格留着；
  折行处因为放不下宽字符空出来的那一格不要。矩形：每行去行尾空白，一行一个换行。最多 8 MiB。
- **折行标记**：擦到行尾就清（xterm 同），否则改写过的行会和下一行粘在一起。屏幕帧的 `RowPatch.wrapped` 开始如实填。
- **内容变了就取消**：一帧里，选中的那些格子（还在屏幕上的）变了、`epoch` 变了、进出备用屏，选区取消。
- 复制是异步的：`TextFetch` → `TextData`。daemon 按顺序答，窗口按顺序对上（每个请求正好一条答复）。
- 粘贴确认复用侧栏的表单弹层（`set_form`）。旧 daemon 不报括号粘贴开没开，不问。

## Global Constraints

- 没有选区时每帧不多做事。协议只加不改。本机不开窗口、不碰系统剪贴板。

## Review Focus

1. 高亮的和复制出来的一致：宽字符、折行、矩形、跨历史与屏幕、行尾空白。
2. 选区什么时候取消：刷新、滚动、改尺寸、备用屏、换 pane、断线。
3. 鼠标归属：按下到松开之间状态变了；拖出画布的自动滚动停不停得下来。
4. `TextFetch` 的代价与上限；答复与请求对不对得上（断线、拒绝、换 pane）。
5. 粘贴确认：确认时 pane 变了、弹层与别的表单冲突、取消后的焦点。

### Task 1: 内核：折行标记、`selection_text`
### Task 2: 协议与 daemon：`TextFetch` / `TextData`、`wrapped`
### Task 3: 界面模型：选区、复制、粘贴确认
### Task 4: 渲染与窗口接线（三个宿主写剪贴板、Linux 主选区、自动滚动）
### Task 5: 测试、文档、终审
