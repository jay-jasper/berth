# P0a spike 报告

状态：草稿。G1 一节由计划 2 Task 8 定稿；其余小节由计划 4 补齐。状态只用「已确认」「不支持」「待 P0b」，尚未检查的项写「待人工检查」（规格 2.8）。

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
| 8 | 按键到帧提交 p99（目标 8 ms，含持有进程往返） | 未达标 | release 构建、约 200 个样本：p50 5.5–6.0 ms，p99 10.9–14.4 ms；按规格 2.2 再加 1 ms 的 daemon 一跳。p50 在目标内，p99 超出。S1 用 Instruments 拆分各段（持有进程往返、喂终端、渲染、present 等待）再定。统计口径修正：按键 1 秒后才到的输出（`sleep 10` 后回车）不算回显 |
| 9 | 存活：Cmd+Q 后 shell 继续运行；重开后重连并补回输出 | 已确认 | 侧栏显示 `reconnected: slot 1, 2`，`ls` 等输出按原样补回 |
| 10 | nsh 弹层盖在视图上方；第二个窗口挂终端 | 未验证，S1b | P0a 没有弹层与副窗口 |

验收中的其他发现：

- Linux 的 `post_ui` 原本用 `MainContext::invoke`，在主线程上会当场执行闭包，画帧时 post 的闭包因此在注册表被借用时运行（CI 冒烟 panic）；三个平台现在都推迟到下一轮事件循环。
- 5 次从终端启动 release 构建中有 1 次，窗口建好了却始终没被放到屏幕上（主线程空闲，`activate` 也无效），之后 4 次没有复现。打包成 .app 后复核。
- `Session::shutdown` 原本发完结束请求就断开连接，持有进程交不出退出码，会等 10 分钟才退出；改为保留连接到 `Session` 被丢弃。

