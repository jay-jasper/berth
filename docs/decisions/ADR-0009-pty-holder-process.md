# ADR-0009 每个 pane 一个 PTY 持有进程 `berth-pty`

- 状态：已采纳（Windows 上 ConPTY 句柄由持有进程长期持有的细节待 P0 验证）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（设计评审，见 [reviews/2026-12-06](../reviews/2026-12-06-design-review.md)）

## 背景

初稿里 PTY 主端由 daemon 直接持有，并写明「daemon 重启不保留运行中的进程」。后果：

- daemon 崩溃时所有 pane 的子进程收到 SIGHUP（Unix）或随 ConPTY 关闭而退出，全部 agent 一起死掉；`catch_unwind` 拦不住 abort、栈溢出和内存耗尽，而解析不受信字节的恰恰是一个新写的解析器；
- 每次升级都要重启 daemon，也会杀掉全部 agent。这与「客户端、daemon 的变化都不影响 agent」的核心承诺矛盾。

## 决定

每个 pane 起一个极小的持有进程 `berth-pty`：

- 它创建并持有 PTY（Unix：openpty；Windows：ConPTY 与随包的 OpenConsole）、启动 pane 的根进程、持有该 pane 的进程回收锚点（Linux：自己设 `PR_SET_CHILD_SUBREAPER`，可选子 cgroup；macOS：轮询锚点；Windows：Job Object）；
- 通过本机 UDS / Named Pipe 与 daemon 通信，只传原始字节、resize、信号与退出状态，**不包含解析器**；
- 保留一个原始输出字节的环形缓冲（默认 4 MiB，设计值），供 daemon 重启后重建屏幕；
- daemon 退出时持有进程继续运行；新 daemon 启动后扫描持有进程目录并重新连上。

daemon 重启后的屏幕恢复分两步：

1. **P2**：空屏 + 抖动一次 PTY 尺寸触发程序重绘；滚动历史在恢复点标出「此处有缺口」。
2. **P3**：daemon 定期把 term-core 状态序列化成检查点，加上持有进程里「检查点之后的字节」重放，精确恢复屏幕与滚动历史；字节缓冲溢出时退回第 1 步。

## 理由

- daemon 崩溃、升级、被杀都不影响 agent；
- 升级只需重启 daemon，不需要跨进程移交文件描述符（Windows 上 `HPCON` 能否移交本身不确定）；
- 进程回收按 pane 隔离，比 daemon 做全局 subreaper 更干净。

## 后果（含代价）

- 每个 pane 多一个进程（估算 1–2 MB 常驻内存）；输出多一跳本机 IPC（估算 < 0.1 ms）。
- `berth-pty` 与 daemon 之间的协议必须长期稳定、单独版本化；持有进程代码要保持极小（无解析器、无异步运行时依赖为目标）。
- 持有进程自己的升级：老 pane 继续用老版本直到结束，新 pane 用新版本。
- 「daemon 重启不保留进程」的旧说法作废：只有持有进程退出或机器重启才会丢进程，后者由 OSC 7577 恢复。

## 考虑过的备选

- 热升级时用 `SCM_RIGHTS` 移交文件描述符：只覆盖计划内升级，不防崩溃；Windows 不确定可行。
- 全局一个持有进程：进程数少，但又成了一个较小的单点。

参考思路：dtach、shpool（每会话一个持有进程，见 [14](../14-references.md)）。

相关：[03](../03-daemon.md)、[12](../12-roadmap.md)
