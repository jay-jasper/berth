# P0a spike 报告

状态：P0a 定稿（2026-12-07，计划 4 Task 9）。状态只用「已确认」「不支持」「待 P0b」；还没做的检查写「未做」并注明原因，不写结论（规格 2.8）。Windows / Linux 的虚拟机检查（计划 2 Task 8）尚未进行，所以 G2 出口标准第 2 条未满足；agent 信号调研以源码分析完成（docs/15）。见文末「P0a 剩余项」。

## G1：三平台嵌入

依据：计划 2（[docs/superpowers/plans/2026-12-07-p0a-plan2-embedding-spike.md](superpowers/plans/2026-12-07-p0a-plan2-embedding-spike.md)）；nsh v0.8.1（git rev `d2a7621`）；CI 运行 [47755653853](https://github.com/jay-jasper/berth/actions/runs/47755653853)。

### 已由自动化确认

| 项 | macOS | Windows | Linux |
|---|---|---|---|
| nsh 纯 Rust 应用 + 自研画布原生组件编译、运行 | 已确认（本机 + CI macos-15） | 已确认（CI windows-2025） | 已确认（CI ubuntu-24.04，Xvfb） |
| 两栏画布都至少上屏一帧（`--smoke`） | 已确认 | 已确认 | 已确认 |
| CI 拿到的 GPU 适配器 | Metal，Apple Paravirtual device（硬件；规格 2.9「托管 runner 能否跑 Metal」→ 能） | DX12 WARP（Microsoft Basic Render Driver，软件） | GL llvmpipe（软件） |
| 离屏渲染 + 回读像素正确（`berth-render` 测试） | 已确认 | 已确认 | 已确认 |
| 依赖图不含 `deny.toml` 禁止的 crate | 已确认（`cargo deny check bans` + `cargo tree --target all`） | 同左 | 同左 |

spike 过程中的发现（已写进 docs/06 第 2.1 节）：根组件必须用 `window().id("main")` 声明主窗口，否则 nsh 的宿主窗口永不显示；原生组件在窗口显示之前就布局完毕，首帧被报成 `Occluded`，画布要自己补画；wgpu 29 在 Windows 上用窗口句柄建 surface 时必须给出 `WindowsDisplayHandle`。

### 待人工检查（计划 2 Task 4 Step 7、Task 8）

| 项 | macOS（真机） | Windows（虚拟机，x64 构建） | Linux（虚拟机，GNOME Wayland / X11） |
|---|---|---|---|
| 拖动窗口与分隔条不拉伸、不闪黑（docs/06 第 9 节第 1、2 题） | 已确认（2026-12-07，M3 Pro） | 待人工检查 | 待人工检查 |
| 点击切换焦点；点击侧栏后焦点去向 | 点击切换已确认；点击侧栏后的焦点去向未检查 | 待人工检查 | 待人工检查 |
| 按键送到画布（Esc、Tab、方向键、Ctrl+C、Option/Alt+字母） | 已确认（Tab、Option+字母在计划 4 验收中补查） | 待人工检查 | 待人工检查 |
| 外壳快捷键（交换两栏、切换焦点）经第一道分发生效 | 已确认（Cmd+K、Cmd+]） | 待人工检查 | 待人工检查 |
| 交换两栏后画布保留状态、不黑屏 | 已确认：颜色随画布互换，焦点回到原来的画布 | 待人工检查 | 待人工检查 |
| 缩放（Retina ↔ 1x 外接屏 / 分数缩放 125%） | 已确认（Retina ↔ 1x 外接屏） | 待人工检查 | 待人工检查 |
| 最小化、遮挡、切换桌面后恢复 | 最小化后恢复已确认 | 待人工检查 | 待人工检查 |
| Alt+Tab 切回后焦点（源码推断：回到 nsh 主窗口） | — | 待人工检查 | — |
| 回读耗时（`berth: readback … avg … max`） | — | — | 待 P0b（虚拟机数据只作参考） |
| 副窗口挂组件（docs/06 第 9 节第 8 题） | 未验证，S1b | 未验证，S1b | 未验证，S1b |
| airspace：nsh 弹层与子 HWND（第 3 题） | — | 未验证，S1b（P0a 没有弹层） | — |

### macOS 真机检查中的发现

- 程序没有打包成 .app，从终端启动后窗口不会自动到前台。点击窗口能让画布成为第一响应者（日志有焦点事件），但应用不一定成为活动应用，此时按键送不到画布；从程序坞把它切到前台后按键正常。打包成 .app 后再复核（计划 4）。

### G1 决策

- **macOS：嵌入能工作**（2026-12-07）。嵌入、上屏、焦点、resize、按键路由、外壳快捷键、交换两栏均已在真机确认；不需要改 nsh。未检查：Retina ↔ 1x 外接屏、点击侧栏后的焦点、Tab 与 Option+字母（计划 4 的输入法与验收清单一并检查）。
- Windows、Linux：虚拟机检查暂缓，结论待定。

待 Windows、Linux 的人工检查完成后补充：每个平台「嵌入能否工作」的结论；需要改 nsh 才能做到的项记为 fork 补丁或上游 PR，并按 docs/06 第 4.1 节判断是否启动该平台的退路。

## 文字管线（计划 3）

依据：计划 3（[docs/superpowers/plans/2026-12-07-p0a-plan3-renderer-fonts.md](superpowers/plans/2026-12-07-p0a-plan3-renderer-fonts.md)）；CI 运行 [47767641348](https://github.com/jay-jasper/berth/actions/runs/47767641348)。

| 项 | macOS | Windows | Linux |
|---|---|---|---|
| 字体后端 | CoreText（完整：发现、CJK 与彩色 emoji 回退、灰度与彩色光栅化） | DirectWrite（最小：固定清单回退，emoji 按灰度） | fontconfig + FreeType（最小：灰度；内嵌点阵改用轮廓） |
| CI 上用到的字体 | Menlo，CJK 回退苹方，emoji 回退 Apple Color Emoji | Cascadia Mono / Consolas，CJK 回退微软雅黑 | DejaVu Sans Mono，CJK 回退文泉驿正黑 |
| 渲染器像素测试（测试字体，逐像素） | 已确认（CI） | 已确认（CI，WARP） | 已确认（CI，llvmpipe） |
| 真实字体金样（CI 生成，容差 ±8 / 0.5%） | 已确认 | 已确认 | 已确认 |

macOS 真机检查（2026-12-07，M3 Pro）：

| 项 | 结论 |
|---|---|
| 文字清晰、基线对齐、表格边框首尾相接 | 已确认 |
| 打字回显、Enter 换行出提示符、Backspace 删字 | 已确认 |
| 拖动分隔条与窗口时终端行列数跟着变 | 已确认（日志记录 381 次行列数变化） |
| 1x 外接屏与 Retina 之间切换后字形清晰 | 已确认 |

已知限制：

- 终端变窄时超出宽度的字符被截掉，再变宽不会恢复：term-core 在 P0a 不做重排（docs/01 第 5 节，S4 / S6）。接上 shell 后，shell 会在尺寸变化时重画提示符，但已经输出的内容仍会被截断。
- 两栏背景同色时分隔条原本不可见，已画成一条灰线（`handle_class`）。
- 不做塑形：每格只画字素簇的第一个码点；粗体 CJK 用常规体的回退字体。
- 本机（较新的 macOS）与 CI（macOS 15）的 CoreText 抗锯齿有 0.51% 的差异，金样以 CI 为准。

## berth-pty（计划 1 Task 5–9）

CI 运行 [47774424340](https://github.com/jay-jasper/berth/actions/runs/47774424340) 三平台全绿。CI 暴露并已修复的问题：

- Linux：rustix 1.1.6 的 `getsid` 把内核线程的会话 id 0 直接转成 `Pid`，debug 构建里断言失败；会话扫描改用 `libc::getsid`。
- Windows（随包 ConPTY 1.25）：`ClosePseudoConsole` 之后 `cmd.exe` 与子进程在 30 秒内一直存活，`CTRL_CLOSE_EVENT` 没有让它们退出。`kill_tree` 改为关闭伪控制台后最多等 3 秒再结束整个 Job。S1 需要复核：是否改为主动向客户端发送关闭信号，以及 docs/03 第 5.3 节的结束流程。

## macOS 验收（G2，计划 4 Task 8）

依据：docs/12 第 2 节；计划 4（[docs/superpowers/plans/2026-12-08-p0a-plan4-ime-integration.md](superpowers/plans/2026-12-08-p0a-plan4-ime-integration.md)）；2026-12-07，M3 Pro + 1x 外接屏，第三方拼音输入法；两栏为真 shell（zsh，经 berth-pty 持有进程）。

| # | 项 | 结论 | 现象 / 备注 |
|---|---|---|---|
| 1 | Retina ↔ 1x 外接屏，字形按新倍率重建 | 已确认 | 两块屏上都清晰 |
| 2 | 点击成为第一响应者；Tab / Shift+Tab 进 shell；Cmd+] 切换焦点 | 已确认 | zsh 补全可用。退格删空后补全列表仍留在提示符下方，是 zsh 的行为（Ctrl+U、回车会清掉；用户配置下在 berth-session 测试中复现）。验收中发现并修复：经过分隔条后指针停在左右箭头（画布没有声明指针；`mouseMoved:` 发给第一响应者而不论鼠标位置） |
| 3 | Cmd 快捷键归外壳；Ctrl+C、Ctrl+R、Option+B / F、Esc 进 PTY | 已确认 | Cmd+K 交换两栏。Ctrl+R 是 zsh 自带的 `history-incremental-search-backward`，一次显示一条匹配，属正常 |
| 4 | 拼音、emoji 面板；预编辑画在光标处、候选窗跟随；组合中退格、回车、空格归输入法 | 已确认 | 第三方拼音输入法。组合中按回车只上屏字母、不执行（按键时间戳核对过）。双拼、日文假名未测（本机没装） |
| 5 | VoiceOver 读成文本区域并读出当前行 | 已确认 | |
| 6 | 空闲 0 帧；`yes` / `cat` 大文件时跟得上 | 已确认（修复后） | 验收中发现：term-core 每次换行都旋转整个 cell 数组，`yes \| head -200000` 让界面卡死十几秒。改为按行存储后同样的数据 0.6 秒（debug）。空闲时 CPU 0.0%（`ps` / `top` 采样 9 秒，release 构建）；只在有输出、输入或宿主要求时画帧 |
| 7 | 拖动窗口与分隔条不拉伸、不闪黑 | 已确认 | |
| 8 | 按键到帧提交 p99（目标 8 ms，含持有进程往返） | 未达标（差约 1 ms） | release 构建。**Berth 自身**（在 pane 里跑 `cat`，内核回显，150 个样本）：p50 1.5 ms，p99 8.7–9.1 ms；按规格 2.2 再加 1 ms 的 daemon 一跳。分段 p99：按键 → UI 线程收到输出 7.8 ms、收到 → 取到画布 2.1–4.6 ms、取到 → 提交 1.3–1.4 ms。会话层基准（`tests/round_trip.rs`，不经界面）测得持有进程往返 p50 0.23 ms、p99 0.39 ms，所以第一段的尾部几乎全是读线程把事件交给主线程（`dispatch_async` 到主队列）的排队。**用户的 zsh**（语法高亮插件）：p50 4.1–4.3 ms，p99 15–38 ms，随行长增长，多出来的是 shell 自己处理按键的时间。统计口径：按键 1 秒后才到的输出不算回显 |
| 9 | 存活：Cmd+Q 后 shell 继续运行；重开后重连并补回输出 | 已确认 | 侧栏显示 `reconnected: slot 1, 2`，`ls` 等输出按原样补回 |
| 10 | nsh 弹层盖在视图上方；第二个窗口挂终端 | 未验证，S1b | P0a 没有弹层与副窗口 |

验收中的其他发现：

- Linux 的 `post_ui` 原本用 `MainContext::invoke`，在主线程上会当场执行闭包，画帧时 post 的闭包因此在注册表被借用时运行（CI 冒烟 panic）；三个平台现在都推迟到下一轮事件循环。
- 5 次从终端启动 release 构建中有 1 次，窗口建好了却始终没被放到屏幕上（主线程空闲，`activate` 也无效），之后 4 次没有复现。打包成 .app 后复核。
- `Session::shutdown` 原本发完结束请求就断开连接，持有进程交不出退出码，会等 10 分钟才退出；改为保留连接到 `Session` 被丢弃。

## 待验证项结论（G2 第 5 条）

依据：计划 1–4 的 CI（最近一次全绿 [47793085361](https://github.com/jay-jasper/berth/actions/runs/47793085361)）、计划 1–3 的整体审查、macOS 真机检查与上节验收。docs/06 第 3 节的状态表已按此更新。

| 项（docs/06 第 3 节 / docs/12 第 2 节） | macOS | Windows | Linux |
|---|---|---|---|
| 嵌入自定义视图 | 已确认 | 已确认（CI 冒烟：子 HWND 上屏） | 已确认（CI 冒烟：GtkWidget + 回读上屏） |
| wgpu 出图；无 GPU 时软件后端 | 已确认（Metal） | 已确认（CI：DX12 WARP） | 已确认（CI：GL llvmpipe） |
| 焦点、按键第一道分发、外壳快捷键 | 已确认 | 未做（虚拟机检查暂缓） | 未做（同左） |
| 组合输入时外壳快捷键不触发 | 已确认（画布自己的第一道分发在组合中跳过） | 未做；组合中跳过快捷键的做法与 macOS 相同（`WM_IME_STARTCOMPOSITION` 到 `ENDCOMPOSITION` 之间）。文字的送达方式不同：普通打字走 `WM_CHAR`，输入法结果走 `GCS_RESULTSTR` | 未做；不依赖 nsh 的 `ShortcutController`（快捷键不注册给 nsh），画布在有预编辑时跳过 |
| 输入法 | 已确认（拼音、emoji 面板；双拼、日文未测） | 未做；IMM32 最小实现，CI 只证明编译。TSF 在 P4 | 未做；`GtkIMMulticontext` 最小实现，CI 只证明编译。XIM 不做 |
| live resize 不拉伸、不闪黑 | 已确认 | 未做 | 未做 |
| DPI / 倍率切换 | 已确认（Retina ↔ 1x） | 未做（Per-Monitor V2 待虚拟机与 P0b） | 未做（分数缩放待虚拟机） |
| 空闲 0 帧；大量输出跟得上 | 已确认（空闲 CPU 0.0%；20 万行修复后不卡） | 待 P0b | 待 P0b |
| 按键到帧提交 | 未达标（差约 1 ms）：Berth 自身 p50 1.5 ms、p99 8.7–9.1 ms（目标 8 ms） | 待 P0b | 待 P0b（回读耗时同） |
| 无障碍（读出当前行） | 已确认（VoiceOver） | 未做（P1） | 未做（P1） |
| nsh 弹层层级；副窗口挂终端 | 未验证，S1b（P0a 没有弹层与副窗口） | 同左；airspace 是已知限制 | 同左 |
| `berth-pty`：客户端退出后 shell 存活、重连补回输出 | 已确认（真机 + CI） | 已确认（CI：`survival.rs` 与 berth-session 集成测试，cmd） | 已确认（CI：bash / sh） |
| 重放历史时不重复应答终端查询 | 已确认（CI，`reconnect_replays_without_answering_again`） | 未做：该测试只在 Unix 上编译（cmd 没有可用的查询序列）；持有进程层面的重连与补发字节在 CI 上已确认（`survival.rs`） | 已确认（CI） |
| 托管 runner 能否跑 Metal（规格 2.9） | 已确认：macos-15 拿到 Apple Paravirtual device | — | — |
| Windows 持有进程脱离客户端的 Job Object（规格 2.8） | — | 未做：CI 上 `spawn_holder` 正常、会话测试通过，但没有在 Windows Terminal / VS Code 宿主下观察。S1 改由 daemon 拉起持有进程，绕开这个问题 | — |
| 关闭 pane 后 OpenConsole 是否残留（规格 2.9） | — | 未做：CI 只观察到 `cmd.exe` 在 `ClosePseudoConsole` 后不退出（已用 3 秒宽限 + `TerminateJobObject` 处理），OpenConsole 是否在 Job 里需要在虚拟机里看进程树 | — |

## S1 冻结的接口（G2 第 6 条）

「冻结」指 S1 开始时以下面的形态为准，S1 的规格只做列出的改动；其余改动要另立 ADR。

| 接口 | P0a 的实际形态 | 与设计文档的差异 | S1 打算 |
|---|---|---|---|
| `ShellHost`（berth-shell） | 窗口只有主窗口；`apply_layout`、`focus_pane`、`mount_canvas` / `unmount_canvas`、`register_shortcuts`、`set_shortcut_handler`；`NshShellHost` 另有 `with_canvas`、`redraw`；全局 `post_ui`（总是推迟到下一轮事件循环）与 `set_status` | 快捷键表只交给画布的第一道分发，不注册给 nsh（三平台一致的唯一办法）；`open_window`、`show_panel`、`show_popup`、`notify` 是占位 | 保持分发方式；S1b 实现多窗口、弹层、通知。`with_canvas` 闭包里不能再调宿主（注册表借用），S1 改成消息式 API |
| `CanvasHost` | `set_size`、`frame_sink`、`set_input_handler`、`set_ime_cursor_rect`、`set_accessible_text`、`request_focus`、`raw_shortcut_fallback`、`has_focus`、`native_view` | 新增 `native_view`、`has_focus`；`set_size` 在 nsh 下不驱动尺寸（只记录） | 保持；决定是否删 `set_size`（目前只有测试用） |
| `InputHandler` | `key(&KeyInput)`、`text(&str)`、`preedit(Option<Preedit>)`、`focus(bool)`，都返回「要重画」 | 预编辑只在客户端画，不进 term-core | 保持；S1 加鼠标与滚轮 |
| `FrameSink` | `request_redraw_callback(FnMut(&mut dyn FrameSink, FrameTiming))`、`request_redraw`、`acquire` / `present`、`presented`、`set_target_size` / `target_size`；`SharedSink` 包装 | 回调多一个 sink 参数（回调里 acquire / present）；不实现 `FrameDelivery`；不接 displayLink，按需出帧 | 保持；S5 接 displayLink / 帧节奏时再扩展 |
| `FontBackend` | `resolve`、`styled`、`metrics`、`glyph_index`、`fallback_for`、`rasterize`；`FontId` = 字体 × 像素字号；不要求 `Send` | 不塑形（每格只取第一个码点）；样式与字形索引拆成显式方法；DirectWrite 回退用固定清单，fontconfig 只出灰度 | S1 不动；S5 加塑形（rustybuzz）、`MapCharacters`、彩色与合成粗体 |
| `TermEngine`（term-core） | `feed`、`take_replies`、`resize(cols, rows)`、`snapshot() -> RenderGrid`、`snapshot_row`、`take_delta`、`size`、`encode_key` | 解析器 9 个状态、无 SIMD；`Params` 为 `u16`；不重排；`take_delta` 单消费者、只有脏行与光标；`RenderCell` 只有前景、背景、粗体、反色；网格按行存储（验收中为吞吐改过） | S1 冻结 `feed` / `take_replies` / `snapshot` 的形态；`ScreenDelta` 换成完整的 `DeltaOp`（多客户端）；S4 换 8 字节 `Cell`、重排与 UCD 宽度表（`grid` 模块是私有的，替换不破坏公开 API） |
| `PtyHolder` 与持有进程协议 v0（berth-pty） | 帧：`ClientHello` / `Hello`、`Input`、`Resize`、`Kill`、`Bye`、`Output { offset }`、`Exited`、`Error`、`Detached`；`RESUME_OLDEST` / `RESUME_LIVE`；`HolderInfo.history_end` 标出重放边界；客户端 `connect` / `connect_with_retry` / `split` / `kill_tree`；`spawn_holder` | `SpawnSpec` 用 `cols/rows`、`env` 为全量，没有 `pane_tag`；没有 `ProcessReaper`；Windows 用 `windows-sys` | 协议 v0 冻结为 S1 的基线，版本协商已就位；S1 由 daemon 拉起持有进程并加 `pane_tag`；加对端身份校验（见下节） |
| `Session`（berth-session） | `open(cfg, notify)` 先重连后启动；`pump`、`terminal`、`key`、`text`、`resize`、`exit_code`、`reconnected`、`shutdown`（保留连接到丢弃，让持有进程交付 Exited 后立即退出）；`ReplyGate`；`KeyToPresent` / `LatencyStats` | 设计文档没有这一层：P0a 由客户端直接启动持有进程 | 原样搬进 S1 的 daemon，客户端改为经 daemon 访问 |

## 已知问题与 S1 必修

S1 必修（第 1–4 条已在 S1 计划 5 完成，状态见每条末尾；第 5 条留给 S1b）：

1. **Windows Named Pipe 的 DACL**：默认权限允许其他本地用户连上读终端输出（规格 2.9）。**已完成**：daemon 与持有进程的管道都用只给当前用户 SID 的受保护 DACL（`D:P(A;;GA;;;<SID>)`），远程客户端被拒（`PIPE_REJECT_REMOTE_CLIENTS`）；Windows CI 验证所有者仍能连接。
2. **Unix socket 的对端 uid 校验**：`berth-pty` 目前只靠目录权限（计划 1 Global Constraints）。**已完成**：daemon 与持有进程 accept 之后先取对端凭据（macOS `getpeereid`、Linux `SO_PEERCRED`），uid 不同或取不到就断开。
3. **ConPTY 关闭后客户端不退出**：`ClosePseudoConsole` 之后 `cmd.exe` 存活，现在靠 3 秒宽限 + `TerminateJobObject`；S1 复核是否主动给客户端发关闭信号，并更新 docs/03 第 5.3 节。**已复核**：`kill_tree` 之后 ConPTY 宿主进程（CI 上是随包的 OpenConsole.exe）5 秒内退出（`tests/conpty_host.rs`），不需要额外处理；结论写进 docs/03 第 5.3 节。
4. **`setsid` 逃逸**：自己另立会话的后代进程 `kill_tree` 找不到（`pty_unix.rs` 里有一个 `#[ignore]` 测试记录缺口）；S1 用 cgroup / `PR_SET_CHILD_SUBREAPER`（Linux）与环境变量标签（macOS），并定 `ProcessReaper`。**已完成**（测试已转正）：`kill_tree` 找会话成员 ∪ 根进程的后代 ∪ 环境带 `BERTH_HOLDER=<tag>` 的进程，Linux 上持有进程另为 subreaper 并找它的后代。已知缺口：macOS 不给别的进程读 Apple 平台二进制（`/bin/sh`、`/usr/bin/perl` 等）的环境，这类进程另立会话且父进程已退出时找不到。daemon 与持有进程启动时去掉外层 pane 的标签。
5. **按键延迟 p99**：Berth 自身 p99 约 9 ms（目标 8 ms），尾部在读线程到主线程的调度排队（见验收第 8 项的分段数据）。S1 的做法：按键写出后在主线程上短暂等待回显再画，或换成优先级更高的主线程唤醒（CFRunLoopSource），然后用同样的分段计时复测。

已知问题（不阻塞 S1）：

- 偶发：从终端启动时窗口建好了但没放到屏幕上（5 次里 1 次）；打包成 .app 后复核。
- 终端变窄后再变宽，被截掉的内容不恢复（不重排，S4）。
- 计划 1–3 整体审查推迟的小问题：
  - GPU `request_device` 失败时直接返回，不尝试下一个后端或软件后端；
  - `focus_pane` 在 `request_focus` 期间借着注册表；
  - 回读缓冲在失败状态下 `unmap` 会打一条 wgpu 校验错误；
  - `SlotRegistry::canvases_mut` 与 `ShortcutTable::style()` 没有调用方；
  - `nsh/macos.rs` 的 `child_view` 返回 `&'static NSView`；
  - 每帧每格一次字形缓存键的 `String` 分配；
  - `sprite()` 先分配画布再判断字符；
  - 每次缩放变化都新增 face 且不释放，`set_scale` 失败时每帧重试并打日志；
  - 粗体 CJK 用常规体回退；
  - 金样容差 0.5% 可能漏掉单个缺字，金样不含粗体、反色与光标，本机尺寸不符会 panic 而像素不符只警告；
  - sRGB 测试没覆盖清屏色，没有「缺字只光栅化一次」的渲染器级测试。
- 计划 1–3 的「Windows `VK_PROCESSKEY` 送到处理器」「spike 回显丢掉 Option 组合出的字符」两条，已由计划 4 的输入法与 Option 当 Alt 解决。

## P0a 剩余项

| 项 | 状态 | 原因 |
|---|---|---|
| Windows / Linux 虚拟机检查（计划 2 Task 8；G2 第 2 条） | 未做 | 用户决定暂缓 |
| agent 信号调研、docs/15 矩阵（计划 1 Task 10；G2 第 4 条） | 已完成（改用源码分析） | 按用户决定，用 Codex 源码、Claude Code 本机二进制、cmux 源码与官方文档代替录制，hook 关键项本机实测；`berth-rec` 录制留到 S2 做抽查 |
| 录制冒烟（计划 1 Task 9 Step 10） | 未做 | 人工项 |
| 按键延迟 p99 达标 | 未达标 | 见「S1 必修」第 5 条 |

这些完成之前 P0a 不算通过 G2；S1 可以先按上面的冻结接口开工，虚拟机检查若发现必须改接口的问题，按 ADR 处理。


## S1 验收（2026-12-08，macOS 手动）

release 构建，`berth pane new` + `berth attach`，全部通过：

1. attach 里正常使用 Claude Code：打字、多行粘贴、Esc、批准权限请求。
2. 连按两次 `Ctrl+\` 脱离后再 attach：画面恢复，多行粘贴不被提前提交。
3. attach 期间 `kill -9` daemon：attach 退出并提示连接断开；`berth daemon start` 后再 attach，Claude Code 仍在。
4. vim 脱离再 attach：画面正确；脱离后用户终端的鼠标上报与备用屏已复原。
5. 换一个终端（iTerm2 / 系统终端）重复第 1、2 项。

自动化部分见 S1 计划 1–5 的测试与 CI（四个作业全绿）；S1 必修项第 1–4 条的结论见上文「已知问题与 S1 必修」，第 5 条（按键延迟 p99）留给 S1b。

## S1b 验收（待做）

S1b 计划 1–4 的代码已完成，三平台 CI（含两个窗口的冒烟）全绿。手动验收（S1b 规格第 6 节八项，含按键延迟复测）由负责人决定推后（2026-12-08）。待验证的重点：多窗口的开关与快捷键目标、新建弹层的层级与焦点、断线提示、按键延迟 p99（`post_ui` 改走高优先级 run loop source 之后）。nsh 弹层层级与副窗口挂终端两项（docs/06 第 9 节、docs/12 第 2 节）的结论也等这次验收。

## S2 / S3a / S3b / S3c 验收（待做）

S2a 计划 1–3 的代码已完成（macOS 本地验证；CI 因 GitHub 账单问题未运行）。手动验收与 S1b 验收合并做，重点：
1. Berth 的 zsh pane 里直接敲 `claude` 跑一轮：状态环在跑 → 完成；切走再回来未读点消失（S2 规格第 8 节第 1 项）。
2. `BERTH_NO_HOOKS=1 claude`：没有 hook，状态环仍靠 OSC 7501 工作（第 5 项）。
3. 切到别的应用时选中的 agent pane 一轮结束：回到 Berth 前保持未读（画布在应用失焦时是否收到 `focus(false)`）。
4. 两个窗口显示同一 pane、只有一个有焦点：只有有焦点的算看过。
5. 状态环颜色、行尾消息与底部来源行的显示。
6. 收件箱：侧栏「收件箱 (N)」入口打开列表，点一条跳到对应 pane 并标为已读；`berth inbox --follow` 能看到新条目。
7. Feed：Claude Code 请求权限时侧栏出现卡片，点「允许」agent 继续、点「拒绝」agent 收到拒绝；计划卡片「批准」；单选提问点选项；不理它 120 秒后 agent 自己的提示仍可用；正看着那个 pane 时不出卡片、agent 自己的提示立即出现。需在真实 Claude Code 上确认（文档未写明）：hook 无输出时权限提示照常出现；计划「驳回」后 Claude 留在计划模式。
8. 系统通知：`scripts/bundle-macos.sh` 打包后从 `target/Berth.app` 运行（第一次会问通知权限）；应用在后台时一轮完成、或某个没在看的 pane 等批准，收到系统通知；点通知回到那个 pane；pane 回到「在跑」时通知消失；直接 `cargo run` 的裸二进制不弹。
9. 本轮改动（S3a）：在 Berth 的 pane 里让 Claude Code 改几个文件，`berth diff` 显示这一轮的改动；再跑一轮只显示新的一轮；`berth turns` 列出两轮。
10. 两轮之间自己手改一个文件：它不出现在下一轮的 `berth diff` 里（`berth diff --since-turn 1` 里有）。
11. 仓库里放一个 `.env` 并让 agent 改它：`berth diff` 第一行标「未捕获 1 个文件」，diff 里没有它的内容；`~/Library/Application Support/…/shadow/` 下的影子仓库里搜不到那段内容。
12. 审查窗口（S3b）：让 Claude Code 改几个文件，点侧栏 pane 行的「审」：文件列表与 diff 正确；切到「未提交」「相对 main」；再点一次「审」是把已有窗口提到前面。
13. 在两行上各写一条批注、对一个文件写一条，点「发送给 agent」：agent 收到一段文字并逐条处理；批注变为「已发送」。
14. agent 在跑时点发送：显示「等 agent 空闲后发送…」，这一轮结束后自动发出；退出 agent 回到 shell 后再发送被拒（不会粘进 shell）。
15. 回滚一个改动块：文件恢复；「撤销回滚」：改动回来。先手改那几行再回滚：提示冲突、文件不变。
16. worktree（S3c）：侧栏「添加仓库…」填 Berth 自己的仓库路径；仓库标题上「+ worktree」新建 `try-s3c`：进度走完，`.env` 被带过去；仓库有 `berth.toml` 的 `setup` 时出现审批卡片，「批准并运行」后「准备」pane 跑完，默认 pane 打开。
17. 在新 worktree 的行上点「+ pane」开一个 pane，里面跑 Claude Code 改文件；让 agent 运行 `berth worktree set . --status in-review`，侧栏的状态更新；agent 运行 `berth worktree approve` 被拒。
18. 删除：有未提交改动时确认弹层列出文件并只给「强制删除」；干净时「删除（保留分支）」后目录不在、分支还在；改过 `.env` 时给「放弃本地文件并删除」。
19. 改 `berth.toml` 的 `setup` 再新建：重新出审批卡片（卡片上是新命令）；「不运行」后 worktree 可用、命令没有运行。
20. Windows / Linux 上看一眼表单弹层与侧栏三级的显示（冒烟只验证了能添加仓库、树能出现）。Windows 的 CI 冒烟里既没有打印 `smoke review reply` 也没有 `smoke worktree tree`（macOS / Linux 都有）：要在 Windows 上确认审查窗口与 worktree 的请求（窗口发起的短连接）能拿到回复，还是只是冒烟结束得太早。

## S4a 验收（待做）

S4a 计划 1–4 的自动化部分见各计划的台账与 CI。窗口这一侧的改动（鼠标、松开键、新属性的绘制）只有单元测试、像素测试与
端到端测试（daemon 一侧）覆盖，三个平台的宿主代码没有人手点过。手动验收与上面的合并做，重点：

21. nvim（`:set mouse=a`）里：点击移动光标、拖动选中、滚轮滚动；按住 Shift 点击时 nvim 收不到（留给窗口，现在什么也不做）。
    htop / lazygit 里点一下也行。触控板的惯性滚动不会一下滚出几百行。
22. 鼠标坐标：HiDPI（Retina、Windows 150% 缩放、Linux 分数缩放）下点哪格就是哪格；窗口最右一列、最下一行点得到。
23. 开了 Kitty 键盘协议的程序（`kitten show-key -m kitty`，或 fish 4 / nvim）：Shift+Enter、Ctrl+Enter、Ctrl+I 与 Tab 分得开；
    长按报重复、松开报松开。中文输入法组合时不漏出松开事件。
24. 新属性：`printf '\e[3m斜体\e[0m \e[2m淡\e[0m \e[9m删除\e[0m \e[53m上划\e[0m \e[4:3m波浪\e[0m \e[4:2m双线\e[0m \e[4:4m点\e[0m \e[4:5m虚\e[0m \e[4;58;5;196m红下划线\e[0m\n'`
    各自看得出来；斜体是着色器切出来的，中文与宽字符不能切得出格太多。
25. 光标形状：`printf '\e[5 q'`（竖线）、`\e[3 q`（下划线）、`\e[1 q`（方块）；nvim 插入模式是竖线、退出后恢复。闪烁不画（常亮）。
26. 整屏反显：`printf '\e[?5h'; sleep 1; printf '\e[?5l'` 闪一下。
27. 焦点上报：nvim 里 `:autocmd FocusLost * echo "lost"`，切到别的应用再回来；在两个 pane 之间切换也算。
28. `berth pane capture <pane> --lines 500`：拿得到滚出屏幕的内容，顺序不乱。
29. 字素簇：`printf '\e[?2027h👨\u200d👩\u200d👧| 🇨🇳| ☀\ufe0f| e\u0301|\n\e[?2027l👨\u200d👩\u200d👧| 🇨🇳| ☀\ufe0f|\n'`（bash / zsh 的 printf）：
    第一行每个簇后面的 `|` 紧跟着它（家庭、旗帜、太阳各占 2 格）；第二行按码点算，`|` 的位置不同。
    画出来的字形现在只有簇的第一个码点（已知缺口），看的是列位置。

30. tmux 里左右分屏，右边的 pane 跑 `yes | head -500` 与 `less`：只有右半边滚动，左边不动、没有残影
    （DA1 报了 28 / 21，tmux 可能因此开始用左右边距；也在 `berth attach` 里看一遍）。
31. 在窗口里跑 `kitten icat 图.png`、`chafa -f kitty 图.png`、`timg -pk 图.png`：图在文字之间，提示符在图下面；一比一的图不糊
32. `yazi` 里移动光标：预览图跟着换，旧图不残留；退出后屏幕上没有图
33. 图在屏幕上时继续输出、滚动、改窗口大小、`clear`：图跟着它的行走，清屏后没了
34. 把窗口拖到另一块缩放不同的屏幕：图占的格数不变
35. 有图时 `berth attach` 到这个 pane 再脱离：窗口里的图还在；attach 里 `icat` 的大小合理
36. 停掉 daemon 再起来：窗口重连后没有错的图
37. vttest 菜单 1（光标移动）：逐屏对照 xterm
38. vttest 菜单 2（屏幕特性）：逐屏对照 xterm；80 / 132 列切换与双高双宽行不支持，这几屏不算
39. 触控板与鼠标滚轮翻历史：手感、方向；翻到一半时让程序继续输出，画面不动，右下角出现「↓ 有新输出」，点它回到底部
40. 在 `less`、`vim`、`claude` 里滚轮各归谁；按着 Shift 滚
41. `Cmd+V` / `Ctrl+Shift+V` 粘贴（中文、多行）；在 vim 插入模式里粘贴不乱缩进
42. 翻到有图片的历史：图在原来的行上
43. 拖动、双击、三击、按着 Alt 拖选字；拖出上边能选进历史；复制到别的程序里，折行的地方没有多余换行
44. 在开了鼠标的程序（vim `:set mouse=a`、claude）里按着 Shift 选字
45. 往 `cat` 或 `sh` 里粘多行：弹确认，取消后键盘还在终端
46. Linux：选中即进主选区，中键粘贴；Windows：复制的多行文字粘到记事本里换行正常
47. 按着 `Cmd` / `Ctrl` 悬停：下划线、手形指针、底行显示地址；点开浏览器。`ls --hyperlink` 的文件链接：确认后在文件管理器里显示
48. nvim 里用 OSC 52 复制（`"+y`，ssh 里也试）：右上角提示，粘到别处内容对；切到别的窗口时后台 pane 改不了剪贴板
49. 写一个配置文件换字体、字号、颜色，切走再切回窗口：生效；故意写错一项：侧栏说明是哪一项，别的照用
50. `Cmd` / `Ctrl+Shift` 加 `=` `-` `0`：只有当前窗口变，行列数跟着变，图片不错位
51. 用你自己的 zsh 配置开几个 pane：提示符、补全、主题和以前一样；跑一条失败的命令，提示符左边有红条，Ctrl+C 的没有
52. `cd` 到别处再新建 pane：落在同一目录；从 ssh 到别的机器的 pane 里新建：落在家目录
53. `Cmd+Shift+↑` 一路跳到最早的命令，`↓` 跳回底部；跳到的那条左边有竖条
54. `make` 失败后按 `Cmd+Shift+C`：右上角写明复制了哪条、多少行，贴出来就是输出；再按一次贴出来是命令
55. 鼠标停在侧栏的 pane 上：提示当前目录，`cd` 之后跟着变
56. `Cmd+F` 找中文（用输入法）：打字时输入框不丢焦点、不丢正在拼的字；回车、`Shift+回车` 前后跳，Esc 后键盘回到终端
57. 一边有输出一边找：画面不跳，计数跟着变
58. 查找框里 `回车` 连按能一直往上走（焦点不丢），`Shift+回车` 往下，Esc 一次就关掉、键盘回到终端；新建 pane、批注的输入框 Esc 也关得掉
59. 关掉正在跑 agent 的 pane，右上角说 60 秒内可恢复；`Cmd+Shift+T` 回来后画面、历史都在，agent 没有停。只有一个 pane 时也看得见提示
60. `Cmd+Shift+E` 打开 Compose 框，用输入法打一长段中文、换行、改中间的字：不丢字、不失焦；`Cmd+回车` 发出去是一整段
61. 打 `@` 加几个字母：候选里上下选、回车插入，光标落在路径后面；输入法正在拼字时回车、上下键归输入法
62. 写一半切到别的 pane 再切回来：草稿还在；空着时按 `↑` 找回上一条；agent 正等批准时发：框里写明为什么没发
63. 一条测试失败后按 `Cmd+Shift+A`：切到同一 worktree 的 agent，Compose 框里是命令、退出码、输出尾部，像密钥的已隐去；看过再 `Cmd+回车` 发
64. 往上翻一条很长的输出：第一行一直写着是哪条命令，点它回到命令开头
65. 开着 Claude Code 与 Codex 各一个会话，重启机器后打开 Berth：问要不要恢复，勾选后接回原来的对话、在原来的目录；shell 回到原来的目录
66. 勾「以后自动恢复」后再重启一次：不问就接回来
67. 拖窗口边缘变窄再变宽：长命令、长日志行重新折行，变回原宽度时和原来一样；zsh 的提示符不重复
68. pane 里 `npm run dev`（或 `python3 -m http.server`）：几秒内侧栏 pane 下面出现 `:端口`，点它浏览器打开；停掉服务后消失
69. pane 里 `gh pr view --web`（或 `python3 -m webbrowser http://localhost:8000`）：经 Berth 打开；不安全的地址先问
70. 有 PR 的分支：侧栏 worktree 下面一行「PR #N ✓ ✗ …」，点它打开 PR；`git push` 后几秒内更新；没装或没登录 `gh` 时这一行不出现
71. check 失败时点「交给 agent」：切到这个 worktree 的 agent，Compose 框里是失败的 check 名字与 `gh pr checks N`，确认后才发
72. 配好 `[[remote]]` 与免密 ssh 的 Linux 机器：`Cmd+Shift+R` 选它，新窗口标题写着机器名，pane 在远端跑；打字、选区、查找、交给 agent 都正常
73. 远端窗口里断网再连上（或合上笔记本再打开）：顶上提示重连，回来后画面追平、pane 没断；远端没开 linger 时状态行有提示
74. 远端没装 Berth、ssh 要密码、远端版本不同：窗口说清楚原因，不反复重试；远端 pane 里的 `localhost` 链接与端口不在本机打开
75. 从草稿 Release 下载 dmg（浏览器下载，带隔离属性）：拖进「应用程序」，按 README 放行后能打开，pane 正常；daemon 与持有进程从应用里拉起
76. 打开 VoiceOver：画布读作文本区域，上下逐行读可见的内容；跑 `ls` 后播报新输出；vim、htop 里不反复播报；选中文字后能读出选中的内容
77. 第一次在 Secrets 里放好证书与公证 key 后跑 `release`：签名、公证、staple 都过；下载的 dmg 打开时不再拦
78. 一台没装过 Berth 的 x86_64 Linux（较老的发行版也行）：解开远端包放进 `~/.local/bin`，本机 `Cmd+Shift+R` 连上
79. 一台没装过 Berth 的 Linux（x86_64 与 aarch64 各一台更好）：配好 `ssh = "…"` 的 `[[remote]]`，从 dmg 装的 Berth 跑
    `berth remote install <name>` 成功；PATH 里没有 berth 也连得上；连之前没装时窗口提示里有这条命令
80. 同一台远端：`berth cp` 上传、下载一个文件和一个目录；远端 pane 里起 `python3 -m http.server 8000`，侧栏点 8000
    后本机浏览器打开、侧栏注「→ 本机 :8000」；关掉远端窗口后本机没有残留的 ssh 进程
81. pane 命名：跑 Claude Code 的 pane 在侧栏显示它设的标题；`Cmd+Shift+L` 改名、空着提交清掉；`berth pane rename` 同样生效，
    重启 Berth 后名字还在；配置 `[naming] summarize = true` 后，一轮结束几秒内侧栏换成总结的名字
82. agent teams：Berth 的 pane 里跑 `berth claude-teams`，让 Claude 开两三个 teammate：每个 teammate 出现在侧栏、
    名字是 teammate 名、有 agent 状态；teammate 干完后 Claude 关掉它们；
    看 `~/Library/Application Support/Berth/logs/tmux-shim.log` 里有没有 `FAILED` 的行（有就把那几行发我）
83. 分屏：`Cmd+D`、`Cmd+Shift+D` 嵌套分几栏；拖分隔条时 Claude Code 跟着重排、agent 正在输出也不会打断拖动；
    `Cmd+Option+方向键` 换栏、没有焦点的栏变暗；`Cmd+Shift+X` 收起、`Cmd+Shift+W` 关 pane 时那一栏跟着收起；侧栏「并」；
    各栏里用中文输入法；查找、Compose 框开着时换栏；两个缩放不同的显示器之间拖窗口；退出再打开布局还在；开两个窗口也一样
84. 通知接外部命令：按 README 的例子配一个 ntfy 脚本，`berth notify --test` 手机收到；锁屏离开，agent 等批准时 10 秒后收到一条，
    坐在窗口前看着那个 pane 时不收；窗口停在那个 pane 上、人走开两分多钟后才等批准的，也要收到（不锁屏、锁屏各试一次）
85. 翻长输出：Claude Code 跑过几轮后 `Cmd+F` 打开正则找 `error|warning`，再开「只看匹配的行」：点一行回到原文、`Esc` 退回；点开关之后
    键盘落在列表上（上下键、回车）；`Cmd+B` 打几个书签，改窗口宽度后还在原来那行；查找框空着走书签；中文输入法在查找框里照常
86. 字形：国旗、家庭、肤色 emoji、`e` 加重音、`✔️` 在 Claude Code 的输出里画得对；斜体是字体自己的斜体；选中、复制它们得到原来的文字
87. Compose 框：贴一张截图、从 Finder 拖一张图和一个文本文件、从网页里拖一张图；光标处是 `[图片 1]`，发出去变成路径，agent 读得到；拼音打到一半时、点回终端之后传完，都不受影响；文本照常粘贴、能撤销；点「去掉」占位也没了；远端窗口里贴图，远端的 agent 读得到
88. 分屏：`Cmd+Shift+回车` 放大一栏、再按还原，侧栏底部写着还有几栏，别的栏里的 agent 照常跑、还原后画面是新的；放大时换栏、分栏、收起、别的栏的 pane 自己退出都先还原；`Cmd+Option+Shift+方向键` 换位置，焦点跟着走；重启后布局不是放大的样子
89. 发布过一个版本之后：`berth update` 说得对；`[update] check = true` 时有新版本在侧栏底部看得到、关掉后那一行没了；没打开时不联网
90. 快捷命令：`Cmd+Shift+P` 列出仓库的和自己的，选一条、填参数（选项、自由填写）、回车跑起来并切过去；仓库的第一次先看到全文，回车不会误批准；用中文输入法填参数；跑完 pane 留着看输出
91. agent 休眠：真的 Claude Code、Codex 各点一次「休」，内存还回来、最后一屏还在；点它接回同一个会话、能接着聊；正显示着、有未读、在干活、有后台任务时拒绝并说得清为什么；`sleep_after_hours` 到点自动停；带几个 MCP 服务、用 powerlevel10k 的 zsh 里也停得下来（停不下来时看提示里说的是哪个程序）
92. 图标：装好后访达、程序坞、启动台、⌘Tab 里是夕阳那套，各尺寸清楚；`[app] icon` 换成别的几套，重开后程序坞跟着换，App 照常打开（签名没坏）
93. `clone_dirs = ["node_modules"]`：新建 worktree 几秒内完成，`node_modules` 在新 worktree 里能用、磁盘几乎没多占；在外接的非 APFS 盘上的仓库会提示跳过
94. Review 窗口：让 agent 跑两三轮、中间自己改几行；打开文件时行号左边写着「本轮」「#2」，自己改的行空着；换成看「第 1 轮」时标注跟着变
95. 布局模板：摆好三栏（agent、dev server、shell）`berth layout save x`，到另一个 worktree 里 `berth layout open x`：开出一个新窗口、三栏的比例与程序都对，目录是新 worktree 的
96. 重启后精确恢复：一个 pane 里跑出几 MB 的彩色输出（比 4 MiB 多），设好标题，`kill -9` 掉 berthd 再打开窗口：最早的几行还能翻到，颜色、折行、命令标记、书签与重启前一样，标题还在；daemon 不在时程序又输出的也接在后面
97. 编排：在一个 Claude Code 里让它用 `berth task new/send` 把两件小活派给另外两个 pane 里的 Claude Code；侧栏在 worker 下面写「1 件活 · 在做 task N」；worker 做完交回执后，派活的那个 Claude Code 收到一行「task N 由 pane … 做完了」并接着干
98. 浏览器：在 agent 的 pane 里 `berth browser open http://localhost:<端口>`，Chrome 开出一个新窗口（专用 profile）；`berth browser snapshot` 列出按钮与输入框；侧栏 pane 下面写着「网页 地址 拾取」，点「拾取」后在浏览器里点一个按钮，Compose 框里出现它的 HTML、样式与截图路径；`berth browser eval` 时窗口弹出批准卡片
99. Chat：装了 Gemini CLI 的机器上 `berth chat new`，窗口里出现一个 Chat pane；在底下输入框里打一句话回车，上面流式出现回答、工具调用与计划；agent 要改文件时出现红色的「?」与 y / n 提示，侧栏变「等批准」，按 y 后继续；Ctrl-C 能取消这一轮

## S4a 结项（2026-12-14）

S4a（term-core 的协议面）的六个计划都做完了：测试设施（语料回放、对照内核、esctest2、模糊测试）；解析器与屏幕操作；
查询应答、键盘（legacy 与 Kitty 协议）、鼠标、焦点；OSC、滚动历史、协议增量与窗口接线；Unicode 表与模式 2027；左右边距与矩形操作（计划 6，2026-12-15 补上）。
下面按规格（`docs/superpowers/specs/2026-12-14-s4-term-core-design.md`）第 7 节逐条报告。

### 自动化要求

| 要求 | 结果 |
|---|---|
| 每个分派处理器有带出处的单元测试 | 有。term-core 的测试按主题分文件（`tests/parser.rs`、`screen_ops.rs`、`modes.rs`、`queries.rs`、`keys.rs`、`kitty_keys.rs`、`mouse.rs`、`osc.rs`、`links.rs`、`history.rs`、`graphemes.rs` ……），用例注明对应的 esctest2 用例或语料段 |
| 语料回放与快照一致；对照没有未下结论的差异 | 达到。63 段录制全部与快照一致；与 alacritty_terminal 对照：906 个检查点一致，16 个有结论的差异（都是对照内核一侧：不支持模式 47、CBT 的边界、待换行的取消、不支持模式 2027、不支持左右边距与矩形操作），0 个未下结论 |
| esctest2 棘轮只增不减；通过率 ≥ 80% | 达到：518 / 640 = 80.9%。见下面「esctest2 80%」 |
| 模糊测试两个目标各 10 分钟无崩溃；固定种子的随机用例在 CI 里跑 | 达到：S4a 最后一个提交上，parser 目标 601 秒 4 925 317 次、terminal 目标 601 秒 392 767 次，都没有崩溃。`tests/robustness.rs` 与 `tests/graphemes.rs` 的随机用例在 CI 里跑 |
| 键盘编码、鼠标各模式、DECRQM 的表驱动用例 | 有（`keys.rs`、`kitty_keys.rs`、`mouse.rs`、`modes.rs`） |
| 协议的 schema 基准与样例更新；旧样本仍能解码 | 达到。只新增标签，v1 的黄金字节没变。新旧不一致时的行为见 docs/08 第 3.2 节（松开键由屏幕帧的 `key_release` 做闸） |
| 现有的端到端测试不回退 | 达到。本机（macOS）`cargo test --workspace` 全过；CI 三个平台加 conformance、deny 全绿（含三个平台的 `berth-app --smoke`）。中间有三次 CI 的 macOS 任务没分到 runner（15 分钟后被取消，一个步骤都没执行，与代码无关）；S4a 最后的提交上它跑了并且通过 |

### esctest2 80%

计划 5 结束时是 371 / 640（58.0%），没过的都在动工前划在范围外的几类里。计划 6 补上了左右边距、矩形与列操作
（到 78.9%）和反向折行（到 80.9%）。剩下没过的 80 个不打算做：X11 颜色空间与 xterm 的特殊颜色 33、会动窗口的操作与
标题报告 20，其余是没实现的模式与设置、80 / 132 列、一致性级别、xterm 的 VT525 身份。逐类的理由在
`tools/esctest/README.md`。另有 42 个用例 xterm 自己也不过，分母里算着。

### 已知缺口（都记在各计划的台账与对应的文档里）

- **键盘**：三个平台的窗口层现在报得出按下、重复、松开、Shift / Ctrl / Alt / 徽标键、打出的字。报不出小键盘与主键盘的区别、
  修饰键自己的按下、锁定键的状态、shifted / base 键位。打字走文字通道：程序开了 Kitty 的「所有键都用转义码」时，
  文字键的按下仍然是文字本身。
- **渲染**：闪烁画成常亮；Linux 没有彩色 emoji。（多码点的簇、真斜体 2026-12-21 补上了。）
- **内核给了事件、还没人用的**：OSC 7（目录）、OSC 52（剪贴板写入）、OSC 133（命令标记）、超链接的点击。都等 S5 的
  信任策略与界面。
- **窗口里翻看滚动历史、选区与复制**：S5。现在只有 `berth pane capture --lines N`。
- **窗口这一侧的新代码没有人手点过**（鼠标、松开键、新属性的绘制、光标形状、终端图片、翻看、选区、粘贴、链接、配置与命令标记）：验收清单第 21–99 项。

