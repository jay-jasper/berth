# ADR-0013 注意力管理：收件箱、Feed 与统一通知管线

- 状态：已采纳（Feed 依赖各 agent 的 hook 能否阻塞，待 P0 信号调研）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（竞品调研后采纳，见 [research/2026-12-06](../research/2026-12-06-competitive-research.md)）

## 背景

并行跑多个 agent 时，最大的成本是「哪个 agent 在等我、我该先处理哪个」。竞品的共同做法（均已确认）：

- cmux：pane 蓝环、侧栏未读、跳到最新未读；Feed 把权限请求、计划审批、提问做成侧栏卡片和系统通知上的按钮，hook 最多挂起 120 秒，超时让 agent 回退到自己的提示；
- Rex：Activity 侧栏按优先级分组，按状态分别配置提示方式；
- Warp：通知收件箱；herdr 2：用 turn 计数 + seen 标记让多个客户端共享「已读」。

Berth 初稿只有状态环，没有已读、收件箱和直接回应 agent 的入口。

## 决定

1. **未读与已读**：`PaneStatus` 增加 `turn`（根状态每离开一次 `working` 加一）和 `seen_turn`；`turn > seen_turn` 或有待处理的 Feed 请求即为未读。用户聚焦并操作该 pane、或显式「标为已读」时更新 `seen_turn`；可「标为未读」。两者属于易失状态（[ADR-0008](ADR-0008-state-layers.md)），所有客户端共享。
2. **收件箱**：daemon 维护一个有上限的注意力事件列表（Feed 请求、回合完成、出错、通知），侧栏与收件箱面板按「待你处理 > 出错 > 完成」排序；快捷键跳到最新未读。
3. **Feed**：agent 的阻塞式 hook（`berth hook permission|plan|question --wait`）把请求交给 daemon，客户端显示卡片与带按钮的系统通知；第一个回答生效；超时（默认 120 s）返回「无决定」，agent 回退到自己 TUI 里的提示——Feed 永远是建议性的，不会卡死 agent。只接受来自该 pane 进程树的 hook（[ADR-0011](ADR-0011-agent-signal-trust.md)）。
4. **统一通知管线**：OSC 9/777/99、OSC 7501 状态转换、hook、`berth notify` 进同一条总线；已接 hook 的 agent 抑制其重复的原始 OSC 通知；来自终端输出和远端的文本按不可信处理（剥控制字符、限长、按 pane 限速）；按状态配置提示方式，聚焦时不弹系统通知。
5. 细节见 [16](../16-attention.md)。

## 理由

- 把「等人」的 agent 主动推到用户面前，并允许不切换 pane 就回应，是多 agent 场景的核心效率点；
- 已读状态放在 daemon，多客户端（桌面、远端、将来的手机）一致。

## 后果（含代价）

- 需要为每个 agent 写 Feed 适配（hook 输入输出格式不同）；不支持阻塞 hook 的 agent 只能显示通知，不能在 Feed 里回应（[13](../13-risks.md) R19）。
- 权限决定是安全敏感操作：卡片必须显示来源 agent、pane 和请求内容摘要；决定记入本地日志（0600，内容经脱敏）。

## 考虑过的备选

- 只做系统通知：不能回应，用户仍要切回终端。
- Feed 做成强制阻塞（没有超时）：Berth 不在线时 agent 会卡住，不可接受。

相关：[02](../02-protocols.md)、[09](../09-ui-blocks.md)、[10](../10-agent-cli.md)、[15](../15-agent-signals.md)
