# ADR-0008 daemon 状态分三层，去掉 WAL 补丁日志

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（设计评审，见 [reviews/2026-12-06](../reviews/2026-12-06-design-review.md)）

## 背景

初稿规定所有对 `State` 的修改都走 `Command`，每个命令先追加到 SQLite WAL、epoch + 1，再广播 `StatePatch`。而 `SendInput`、`PasteText`、`PtyResize`、`ResizeLayout`、OSC 7501 带来的 `StatusChanged` 都在这条路径上：

- 每次按键、每帧拖动分屏手柄、每次进度更新都要写一次 SQLite，8 ms 的按键延迟预算守不住；
- 用户在 pane 里输入的密码会落盘；
- daemon 重启后进程已不存在（初稿的前提），回放旧补丁没有意义。补丁日志把「客户端追平」和「崩溃持久化」两件事混在了一起。

## 决定

daemon 的数据分三层：

| 层 | 内容 | 版本号 | 落盘 | 重连时 |
|---|---|---|---|---|
| 持久状态 | 会话、布局树结构、分屏比例（松手时提交）、worktree、设置、OSC 7577 记录 | epoch + 1 | 变化时写快照（SQLite 单表 upsert） | 内存环形缓冲回放补丁，超出范围发 `Snapshot` |
| 易失状态 | 焦点、拖动中的分屏比例、标题、cwd、`PaneStatus`、进度 | epoch + 1 | 不落盘 | 同上 |
| 数据流 | `PaneInput`、`PaneResize`、`ScreenDelta`、滚动历史 | 不占 epoch | 永不落盘 | 不回放，靠 `ScreenSnapshot` 追平 |

- 客户端追平只靠内存里的补丁环形缓冲（默认保留最近 4096 个 epoch，设计值）。
- 持久化只保存当前状态，不保存历史：SQLite 里一张状态快照表 + 一张 7577 记录表，`journal_mode=WAL` 仅作为 SQLite 自身的写入模式。
- `Hello` 带 `daemon_instance_id`；与 daemon 当前实例不一致时一律发 `Snapshot`（daemon 重启后 epoch 重新计数）。

## 理由

- 输入路径上没有磁盘 IO，也没有秘密落盘；
- 持久化范围小、结构简单，崩溃恢复只需读一份快照；
- 拖动中的分屏比例不写盘，松手时写一次，重启后布局仍在。

## 后果（含代价）

- 环形缓冲之外的旧客户端只能拿全量 `Snapshot`；`State` 本身很小（不含屏幕内容），代价可接受。
- 「哪个字段属于哪一层」要在 `term-proto` 的类型上标清楚，并有测试保证数据流消息不进入持久化路径。

## 考虑过的备选

- 保留 WAL 补丁日志，只把输入类命令移出：仍然要维护补丁截断与回放，且没有用处。
- 完全不持久化：daemon 重启会丢布局与 7577 记录，不可接受。

相关：[03](../03-daemon.md)、[08](../08-protocol-transport.md)
