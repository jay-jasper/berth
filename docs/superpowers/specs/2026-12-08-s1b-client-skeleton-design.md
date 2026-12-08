# S1b：客户端骨架 设计

- 状态：已批准（2026-12-08）
- 依据：[总体规格](2026-12-06-berth-plan-and-p0a-spike-design.md) 第 1 部分 S1b 一行；[S1 规格](2026-12-07-s1-daemon-core-design.md) 第 2 节非目标；[docs/08](../../08-protocol-transport.md) 第 3.4 节；[spike-report](../../spike-report.md) 验收第 8、10 项与「S1 冻结的接口」
- 范围：第 1 部分的子项目 S1b。S2（agent 状态、收件箱）、S3（worktree、审查）、S4（term-core 兼容）各自另写规格

## 1. 意图

S1 让 daemon 持有所有 pane，命令行与 `berth attach` 已经能日常用。S1b 让 Berth 自己的窗口也连上这个 daemon，成为「控制台」：看到所有 pane、看任何一个 pane 的画面并能输入、在窗口里新建和关闭 pane、daemon 重启后自动恢复。

为什么现在做：S2 的状态环、收件箱、Feed，S3 的审查窗口，都长在 Berth 窗口里（侧栏、面板挂载点、弹层、多窗口）。S1b 是这些界面的地基。窗口取代 attach 成为主力终端是 P2 的事（依赖 S4 的终端兼容），S1b 不追求这一点（负责人确认，2026-12-08）。

## 2. 目标、非目标、反目标

**目标（S1b 结束那天用户能做的事）**

1. 打开 Berth 窗口：侧栏列出 daemon 里的所有 pane；在命令行 `berth pane new` / `close` 后侧栏随即变化。
2. 点侧栏里的 pane，右侧画布显示它的画面，可以打字、粘贴、用输入法，看到输出。画面来自 daemon 推送的屏幕增量（第 4 节做法 C）。
3. 在窗口里新建 pane（nsh 弹层对话框）、关闭 pane。
4. 侧栏每个 pane 有状态点：运行中、已退出（附退出码）、有未看的新输出。
5. 杀掉 daemon：窗口显示「已断开」并自动重连；daemon 回来后侧栏与画面恢复。窗口启动时 daemon 没在运行就自动拉起（与 CLI 相同的拉起方式）。
6. 第二个窗口（Cmd+N）也能挂终端，显示另一个（或同一个）pane。
7. 按键延迟 p99：macOS release 构建、经 daemon、在 pane 里跑 `cat`，按键到帧提交 p99 ≤ 8 ms（spike-report 第 8 项，S1 必修第 5 条）。
8. 验证并记录：nsh 弹层盖在终端画布上方（macOS 真机）；副窗口挂组件。

**非目标**

- 窗口内往上翻历史（不传滚动历史，`FetchRows` 留到 P2）；要看历史用 attach 或 `berth pane capture`。
- 分屏、布局持久化：S1b 每个窗口只显示一个 pane（P0a 的两栏 spike 随之退役）。
- 鼠标上报、选区与复制（P2）；docs/08 的样式 / 链接字典、`SemanticMarks`、`Mode`、`Title`、`Bell` 这几种 `DeltaOp`（以后增量加）。
- 真实 agent 状态（思考中、等批准，S2）；worktree 分组（S3）；通知（S2）。
- Windows / Linux 的真机交互验证（虚拟机检查按负责人决定推迟）：这两个平台 S1b 只要求构建与 CI 冒烟通过。

**反目标（做到了也算失败）**

- 窗口占着 pane 的尺寸不放，让正在 attach 的用户终端错位：attach 期间尺寸归 attach 端（S1 已有的规则）。
- 窗口卡顿拖慢 daemon、进而拖慢其他客户端：慢客户端只会被跳帧，不会让 daemon 积压（第 5.3 节）。
- 窗口在 daemon 不在时直接退出或白屏无提示。

## 3. 约束

- 协议向后兼容：只加字段与帧种类，不改已有含义；`term-proto` 的 schema 快照与黄金字节测试照常把关（新增要过 `BERTH_UPDATE_SCHEMA=1`）。
- 线上格式照 docs/08 第 3.4 节；S1b 只实现子集，未实现的部分在客户端按「未知 DeltaOp → 请求快照」处理。
- 宽度由 daemon 决定：客户端不切字素、不查宽度表（docs/08）。
- 三平台都能构建，CI 冒烟（`--smoke`）保持绿色；CI 只手动触发。
- `berth-shell` 的分发方式保持（快捷键表只交给画布的第一道分发）；`with_canvas` 改为消息式（spike-report「S1 冻结的接口」）。

## 4. 方案

### 4.1 考虑过的做法（屏幕内容怎么到窗口）

| 做法 | 内容 | 取舍 |
|---|---|---|
| A. 完整 docs/08 | daemon 解析，推 `ScreenDelta`，样式 / 链接字典、跳号补快照、`FetchRows` 全做 | 窗口不跑终端内核，多窗口与将来远端一致；字典与取行约占 S1b 一半工期 |
| B. 转发原始字节 | 像 attach 一样转发 pane 输出，窗口每个 pane 跑一个 term-core，接入时收重绘序列 | 最快，代码大多已有；与 docs/08 相反，远端要返工；重连拿不回历史 |
| **C. docs/08 格式的最小子集（选定）** | 线上格式照 docs/08；只实现整行替换、光标、尺寸、全屏快照；样式内联在 run 里；按帧节流只发变化的行；跳号 / 未知操作 / 重连一律要快照；不传历史 | 方向与远端一致，工作量接近 B；代价是 S1b 期间窗口里不能往上翻 |

负责人选 C（2026-12-08）。

### 4.2 crate 与进程

```
berth-app（窗口进程）
  ├─ berth-ui-model（新）：纯 Rust 的界面状态与屏幕镜像，无平台依赖，单元测试
  ├─ berth-shell：nsh 外壳（侧栏薄视图、弹层、多窗口）
  ├─ berth-render：画 RenderGrid（不变）
  └─ berthd::client（S1 已有，扩展订阅）── local socket ──▶ berthd
berthd：每个 pane 的 PaneTerm（term-core）→ 屏幕编码器 → 每个订阅一路 ScreenDelta
```

- `berth-ui-model`：`AppModel`（连接状态、pane 列表镜像、每个窗口选中哪个 pane、未读集合）与 `ScreenMirror`（把 `ScreenSnapshot` / `ScreenDelta` 应用成 `term_core::RenderGrid`）。模型只吃事件、吐「要做的事」（发什么帧、重画哪个画布），不碰 IO，用单元测试覆盖。
- 拉起 daemon 的代码从 `berth-cli/src/launch.rs` 移到 `berthd`（例如 `berthd::launch`），CLI 与窗口共用。
- `berth-app` 不再直接连持有进程；`berth-session` 只剩 daemon 内部使用。P0a 的 `spike.rs` 退役，`--smoke` 改为：起一个临时目录下的 daemon、新建一个 pane、订阅、收到第一份快照并画一帧后退出。

## 5. 设计

### 5.1 协议增量（term-proto）

- 新帧：`Subscribe { pane }`、`Unsubscribe { pane }`（客户端 → daemon，数据流类，不占 epoch）。对同一 pane 重复 `Subscribe` 等于「给我一份新快照」（客户端发现跳号或未知操作时就这么做）。
- `ScreenSnapshot { pane, seq, size, rows: Vec<RowPatch>（整屏）, cursor }`，`ScreenDelta { pane, seq, size, ops }`，字段与 docs/08 一致；S1b 用到的 `DeltaOp`：`Rows(Vec<RowPatch>)`、`Cursor { x, y, shape, visible }`。`size` 变化时 daemon 发快照而不是增量。
- `Run` 的样式：docs/08 用 `style: StyleId` 引字典。S1b 加一个可选的内联 `Style`（前景、背景、粗体、反色，与现有 `RenderCell` 能画的一致），并约定「有内联样式就用内联、忽略 StyleId」；字典以后再启用，不改格式。`link` 字段保留不填。
- `RunLayout` 两种都实现（`Narrow` 与 `Clusters`）：宽字符与组合字符要靠它对齐。
- `PaneInput` 加 `Paste(String)`：daemon 按该 pane 当前的 bracketed paste 模式决定是否包裹（客户端不知道模式）。按键继续用 `KeyInput`，由 daemon 的 term-core 按当前键盘模式编码；输入法提交用 `Text`。
- 新帧 `PaneActivity { pane, out_seq }`（daemon → 所有客户端，数据流类，不占 epoch）：每个 pane 有一个单调递增的输出计数，有新输出时按 pane 节流广播（每个 pane 最多每 250 ms 一次）。窗口不订阅未显示的 pane 也能知道它有新输出（未读点的数据来源，第 5.4 节）。`Snapshot` / `PaneState` 加 `out_seq` 字段，重连后能比较断开期间有没有新输出。
- 新增的帧种类与字段进 schema 基线（第 3 节）。

### 5.2 daemon 的屏幕编码

- 每个订阅记住「上次发出去的每一行」（`RowPatch` 或其摘要）与光标；有输出后在节流点取当前屏幕，逐行比较，只把变了的行放进 `Rows`。
- 节流：前沿触发。距上次发送超过 16 ms 就立即发（按键回显不额外等待）；否则排到「上次发送 + 16 ms」再发，期间的输出合并。上限 60 次每秒（docs/08 的远端自适应帧率留到 S6）。
- DEC 2026 同步输出期间不发，结束或 150 ms 超时后发（docs/08）。
- `Subscribe` 时先发一份快照（`seq` 从 0 起），之后的增量 `seq` 连续。
- 尺寸（负责人决定，2026-12-08：点开就改）：窗口选中一个 pane、或画布尺寸变化时，立即发 `PaneResize` 把 pane 改成画布大小（像 tmux 那样；正在运行的程序会按新尺寸重排一次）。在窗口里新建的 pane 直接按画布尺寸创建。
  - 有 attach 端时尺寸归 attach 端（S1 规则），窗口发的 `PaneResize` 被忽略，画面按 pane 的实际尺寸画，多出的部分留空、不足的部分裁掉。
  - 一个应用进程用一条连接；多个窗口显示同一个 pane 时由应用在本地决定：只有当前有焦点的窗口发 `PaneResize`，焦点切到另一个窗口时它发一次。daemon 侧不需要按窗口区分，也不用 `ClaimSizeOwner`；docs/08 的「1 秒后才切换归属」不在 S1b 范围（只有一个应用进程时不会来回抢）。

### 5.3 背压

每个连接一条发送队列（S1 的 `CONN_QUEUE`），同一连接上的状态补丁、`PaneActivity`、各个订阅的屏幕帧与 attach 输出共用它。规则：

- 状态补丁与 `PaneActivity` 优先：屏幕帧只在队列剩余容量多于四分之一时才发，剩下的四分之一留给状态，侧栏不会因为画面刷屏而丢掉新建 / 关闭。
- 屏幕帧发不出去时，该连接上**所有**订阅一起进入「落后」状态，停发增量；队列消化到一半后，每个订阅各补发一份最新快照（`seq` 继续递增，客户端照常应用）。按订阅分队列不值得：一个窗口进程里的订阅本来就一起慢。
- 状态补丁仍发不出去（连屏幕帧都已停发，说明客户端完全卡死）时按 S1 的规则断开该连接。

慢窗口只会跳帧，daemon 内存有上限，其他客户端不受影响。

### 5.4 窗口与交互（macOS 为准，nsh）

```
┌──────────────┬──────────────────────────────────────────┐
│ Berth        │                                          │
│ ● p-3f2a  zsh│   （选中 pane 的画布）                    │
│ ○ p-91c0 claude ●│                                      │
│ ✕ p-07bd vim 0│                                         │
│ [+ 新建]     │                                          │
│ 已连接       │                                          │
└──────────────┴──────────────────────────────────────────┘
```

- 侧栏：每行一个 pane（id 简写 + 命令名 + 状态点）。状态点：运行中（实心）、已退出（✕ + 退出码）、有未看输出（另一个点：按窗口计，记下本窗口「看过」的每个 pane 的 `out_seq`；`PaneActivity` 或重连后的快照里 `out_seq` 更大、且该 pane 不是本窗口当前显示的 pane 时置位，切过去即清除。断开期间有新输出的 pane 重连后也亮）。底部一行连接状态：已连接 / 已断开，重连中。
- 选中：点侧栏条目切换本窗口画布显示的 pane（先 `Unsubscribe` 旧的、`Subscribe` 新的）。窗口启动时默认选第一个 pane；没有 pane 时画布显示空状态和「新建」按钮。
- 新建：侧栏「+」或 Cmd+T 打开 nsh 弹层（命令输入框，默认为用户的登录 shell；确定后发 `PaneNew`，新 pane 自动选中）。这个弹层同时是「弹层盖在画布上方」的验证（目标 8）。
- 关闭：侧栏条目的关闭按钮或 Cmd+Shift+W，结束该 pane 的进程（与 `berth pane close` 相同）。已退出的 pane 也可关闭（从列表移除）。
- 多窗口：Cmd+N 开新窗口（同样的侧栏 + 画布）；各窗口独立选择 pane；关最后一个窗口退出应用（daemon 与 pane 继续运行）。
- 断开：画布上盖一层「daemon 已断开，正在重连」；重连退避 100 ms 起翻倍、上限 2 s；连上后 `Hello` 带 `(instance, last_epoch)`，按 S1 的补丁回放或全量快照恢复，并对每个窗口当前的 pane 重新 `Subscribe`。daemon 是新实例时，原来选中的 pane 若还在就继续显示，否则选第一个。

### 5.5 按键延迟

spike-report 第 8 项的分段数据表明尾部在「读线程把事件交给主线程」的排队（`dispatch_async` 到主队列）。S1b 的做法：macOS 上改用高优先级的 `CFRunLoopSource`（读线程 signal + `CFRunLoopWakeUp`）唤醒主线程处理连接事件；处理增量后若画布需要重画则当场取画布、提交，不再推迟一轮。保留 spike 的分段计时（按键 → 收到增量 → 取到画布 → 提交），在 S1b 的验收里用同样的口径复测（release、经 daemon、pane 里跑 `cat`、≥150 个样本）。达不到时记录分段数据并在 spike-report 写明差距，不阻塞 S1b 其余部分（负责人决定前按此处理）。

### 5.6 berth-shell 的改动

- `open_window`、`show_popup`（弹层：一个输入框 + 确定 / 取消）真正实现（macOS；Windows / Linux 至少能编译并在冒烟里不崩，弹层在 Windows 上被子 HWND 挡住是已知限制，记录即可）。
- `with_canvas` 改为消息式：调用方投递「对某个画布做什么」的消息，宿主在不借用注册表时执行，避免闭包里回调宿主的借用冲突。
- 侧栏是 nsh 的列表视图，只读 `AppModel` 渲染；点击、按钮转成模型事件。

## 6. 测试与验收

**自动化（CI，三平台）**

- `berth-ui-model`：模型的事件 → 结果（快照与补丁镜像、选中与未读、断开与重连后的重新订阅）；`ScreenMirror` 应用快照、增量、跳号检测、`Clusters` 布局（宽字符、组合字符）后的 `RenderGrid` 与 term-core 直接解析同样字节的结果一致。
- daemon：订阅后收到快照；输出后只收到变化的行；节流（一串输出合并成少量增量，空闲后第一个回显立即发出）；慢订阅跳帧后收到快照；attach 期间窗口的 `PaneResize` 被忽略；`Paste` 按 bracketed paste 模式包裹。
- 端到端（berthd 测试）：起 daemon 与 pane，客户端订阅并镜像，往 pane 写一段含颜色与中文的输出，镜像结果与 daemon 侧的屏幕一致；杀掉重启 daemon 后重新订阅能恢复。
- 协议：schema 基线与黄金字节更新；旧客户端（S1 的 CLI）不受新帧影响。
- `--smoke` 三平台通过（第 4.2 节的新流程）。

**手动验收（macOS 真机，负责人）**

1. 侧栏列出 pane，命令行新建 / 关闭后侧栏跟着变。
2. 选中 pane 后能在画布里打字、粘贴多行、用拼音输入法，运行 Claude Code 一轮对话。
3. 窗口里新建（弹层盖在画布上方）、关闭 pane。
4. 状态点：退出码、未读点。
5. 杀掉 daemon 后显示断开、自动重连并恢复画面。
6. Cmd+N 第二个窗口挂另一个 pane。
7. 同一个 pane 同时被 attach：attach 端的尺寸不被窗口抢走。
8. 按键延迟复测（第 5.5 节），结果写进 spike-report。

## 7. 已做的决定（负责人可推翻）

- 每个窗口只显示一个 pane；P0a 的两栏 spike 退役。
- 未读点按窗口计，数据来自 `PaneActivity` 与 `out_seq`（不订阅未显示的 pane）。
- 背压：状态优先、同一连接上的订阅一起落后（第 5.3 节）。
- 一个应用进程一条 daemon 连接；多窗口的尺寸由应用按焦点决定。
- 新建 pane 的默认命令是用户的登录 shell；Cmd+T 新建、Cmd+Shift+W 关闭 pane、Cmd+N 新窗口。
- 拉起 daemon 的代码移进 `berthd`，CLI 与窗口共用。
- 节流用前沿触发、16 ms、上限 60 次每秒。
- 按键延迟达不到 8 ms 不阻塞 S1b 其余部分，记录差距。

## 8. 留给实现方（不影响用户可见的结果）

- 每个订阅「上次发出的行」存全文还是摘要；逐行比较的具体做法。
- `ScreenMirror` 生成 `RenderGrid` 需要的 term-core 公开构造函数的形态。
- 侧栏在 nsh 里的具体控件与样式；状态点的颜色。
- 弹层与多窗口在 Windows / Linux 上的最小实现方式（能编译、冒烟不崩即可）。
- 计划怎么拆（建议：协议与 daemon 编码；ui-model 与镜像；窗口接入与侧栏；弹层 / 多窗口 / 延迟）。

## 9. 交付物

- 代码：`term-proto` 增量、`berthd` 屏幕编码与订阅、`berthd::launch`、新 crate `berth-ui-model`、`berth-shell` 弹层与多窗口与消息式 API、`berth-app` 改连 daemon。
- 文档：docs/08 第 3.4 节标注 S1b 实现的子集与内联样式约定；spike-report 写 S1b 验收（含延迟复测、弹层层级、副窗口）；docs/06 更新弹层与副窗口的结论。
