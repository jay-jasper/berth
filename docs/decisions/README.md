# 架构决定记录（ADR）

每条 ADR 记录一个已经做出的决定及其理由。状态取值：已采纳 / 待验证（决定已做，但依赖 spike 结果）/ 已取代。

| 编号 | 决定 | 状态 |
|---|---|---|
| [ADR-0001](ADR-0001-no-web-stack.md) | 不用 Web 栈 | 已采纳 |
| [ADR-0002](ADR-0002-own-kernel-no-libghostty.md) | 不用 libghostty，终端内核自研 | 已采纳 |
| [ADR-0003](ADR-0003-nsh-as-shell.md) | nsh 做外壳 | 待验证（三平台细节待 P0 spike） |
| [ADR-0004](ADR-0004-wgpu-canvas.md) | 画布用 wgpu 自研 | 待验证（surface 交接方式待 spike） |
| [ADR-0005](ADR-0005-three-platforms-equal.md) | macOS、Linux、Windows 三平台同等 | 已采纳 |
| [ADR-0006](ADR-0006-project-name-berth.md) | 项目名 Berth | 已采纳 |
| [ADR-0007](ADR-0007-baseline-shadow-repo.md) | Last-Turn baseline 存影子仓库并用 ref 钉住 | 已采纳 |
| [ADR-0008](ADR-0008-state-layers.md) | daemon 状态分三层，去掉 WAL 补丁日志 | 已采纳 |
| [ADR-0009](ADR-0009-pty-holder-process.md) | 每个 pane 一个 PTY 持有进程 `berth-pty` | 已采纳 |
| [ADR-0010](ADR-0010-protocol-encoding-prost.md) | 协议载荷用 prost | 已采纳 |
| [ADR-0011](ADR-0011-agent-signal-trust.md) | agent 信号按可信度分级，回合边界默认只认 hook | 已采纳 |
| [ADR-0012](ADR-0012-passthrough-attach-value-first.md) | passthrough `berth attach`，路线图价值先行 | 已采纳 |
| [ADR-0013](ADR-0013-attention-inbox-feed.md) | 注意力管理：收件箱、Feed 与统一通知管线 | 已采纳 |
| [ADR-0014](ADR-0014-native-resume-signed-approval.md) | 原生 resume：hook 上报 session id，签名的命令前缀批准 | 已采纳 |
| [ADR-0015](ADR-0015-command-blocks-row-marks.md) | 命令块基于 OSC 133 行标记，不为每条命令建网格 | 已采纳 |
| [ADR-0016](ADR-0016-extension-model.md) | 扩展机制：CLI 即插件 API + 事件流 + 声明式配置 | 已采纳 |

新增 ADR 用下一个编号，不改旧编号；被取代时在旧 ADR 顶部标「已取代，见 ADR-XXXX」。模板：

```text
# ADR-NNNN 标题
- 状态：
- 日期：
- 背景：
- 决定：
- 理由：
- 后果（含代价）：
- 考虑过的备选：
- 相关文档：
```
