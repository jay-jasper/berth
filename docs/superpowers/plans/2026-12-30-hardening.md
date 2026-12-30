# 服务端加固与遗留清理 计划

> 来源：2026-12-30 服务端审计（16 条）+ 各计划台账里的 deferred minors + 输入框遗留。用户要求全部做（2026-12-30）。
> 每条：先写会失败的测试，再改；一条一提交；全部做完一次 opus 审查。

## A. 服务端（审计，按风险排序）

1. P0 持有进程缓冲溢出 / 无检查点重连时的输出缺口：daemon 检测 `offset > next_offset`，重置终端、插一行提示、让程序重画。
2. P0 Feed 回答：`Detached` 调用方和批准仓库命令一样拒绝（可用 `BERTH_APPROVE_WITHOUT_TTY` 放开）；macOS `env_var` 读 `KERN_PROCARGS2`。
3. P1 检查点生成与写盘移出 actor 线程。
4. P1 屏幕推送每次 flush 只编码一次、只编码 dirty 行，订阅者共用。
5. P1 连接发送队列按字节限流（屏幕帧也计数，8 MiB 判落后）。
6. P2 入站粘贴上限、`PaneIo` 按字节限流、握手 10 秒超时、`INPUT_OVERFLOW` 处理；SQLite `synchronous=NORMAL`、`set_dir` 合并。
7. P2 历史全局内存预算。
8. P1 版本不符时自动重启旧 daemon；收件箱 / seen / pending_sends 优雅停止时落盘、启动读回。
9. P1 `berth events`（NDJSON + seq + events_lost）、`berth schema`、统一 JSON 外壳 `berth.v1`。
10. P1 `berth pane prompt --text/--stdin --wait --timeout`；Blocked 时拒绝。
11. P1 N12 屏幕规则兜底层（先 Codex、Gemini 的「等批准」）。
12. P2 CI 失败日志一键交给 agent。
13. P1 `Request::Stats` + doctor 展示 + 慢消息告警 + 日志运行时轮换。
14. P2 `daemon.rs` 拆分（只搬代码）+ 高风险路径测试。
15. P2 Windows：孤儿持有进程扫描、旧持有进程程序清理、调用方判断（无机器，只做能编译、CI 能测的部分）。

## B. 客户端遗留（台账 minors）

- 终端区：copy_on_select 时点 ↻/↓ 重复复制；批准键跟随 DECCKM；卡片画法竖线；end<=top 小点。
- 命令面板：每次刷新读盘；英文风格名；pane 行目录不一致；两个测试名。
- 设计基础：落地页挡右键 / 拖文件；关窗口清 CONFIRMING / LANDINGS；Windows 徽标键名。
- 设置 / 欢迎页：Esc；「重启后生效」小标签；操作块宽、键帽；英文单复数；欢迎页挡拖动区。
- 风格第二轮：非胶囊风格行圆角；玻璃预览；两处对比度；纸面行高、紧凑字号。
- 输入框：单行高度偏高；↩ 后焦点；远程提示平台写法。

## 进度

见 `.superpowers/sdd/2026-12-30-hardening/progress.md`。
