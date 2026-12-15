# S5a 计划 3：链接与程序写剪贴板 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 按着 `Cmd`（macOS）/ `Ctrl` 点链接能打开，点之前看得到真实地址；程序用 OSC 52 写剪贴板按规则放行，用户看得到。

**Spec:** `docs/superpowers/specs/2026-12-15-s5-daily-terminal-design.md` 6.6、6.7。

## 定下的细节与出入

- **OSC 52 的频率**：规格写「距上次放行超过 1 秒」。那样在 nvim 里连着复制两次，第二次会被丢掉、剪贴板里是旧的。改成令牌桶：
  最多连着 5 次，之后每秒 1 次。
- **重放的历史不算**：daemon 重启后重放历史，里面的 OSC 52 不再触发。空内容（程序请求清空）、不是 UTF-8 的不理。
- 三档策略在窗口这一侧（计划 4 从配置读；现在是默认的 `allow`）：daemon 只管「正显示在有焦点的窗口里」与频率，只发给那个窗口的连接。
- **真实地址画在画布底行**（像浏览器那样），不放侧栏：侧栏太窄，地址会被截断。画布里画不受 Windows 的遮挡限制。
- **非 ASCII 主机名**：确认框里把非 ASCII 字符写成百分号编码，不做 punycode：目的是让人看出「这不是看上去的那个域名」，两种写法都够。
- 纯文本的网址只认 ASCII 字符，遇到中文就断开（「见https://a.com，」后面紧跟中文很常见）。
- `file:` 只在文件管理器里显示，先确认；带主机名且不是本机的拒绝。

## Review Focus

1. 程序借链接、借剪贴板能做到什么：显示的地址与打开的一致、协议绕过、控制字符、超长、URL 与本地文件混淆（Windows 的 `ShellExecute`、盘符）。
2. 放行规则：没有焦点、后台 pane、重放、频率；发给了哪些连接。
3. 识别：折行、括号与标点、OSC 8 与文本重叠、滚动与翻看中。
4. 鼠标：`Cmd` / `Ctrl` 点击与程序鼠标、选区的先后；指针形状恢复。
5. 确认弹层：几种确认共用一个位置时的先后与取消。

### Task 1: daemon：OSC 52 放行
### Task 2: 链接识别与悬停
### Task 3: 窗口：打开、指针、确认、提示
### Task 4: 测试、文档、终审
