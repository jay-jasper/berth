# 12 路线图、验收与工期

状态：设计。**所有工期都是估算。** 基准团队：2 人全职、三平台同时推进；1 人约乘 1.6，3 人约乘 0.8（估算）。「尚无代码」，下面的数字没有任何实测支撑，P0 之后用实测重估。

## 1. 阶段总览

```mermaid
flowchart LR
  P0["P0 三平台 spike<br/>4–6 周"] --> P1["P1 term-core v0<br/>8–12 周"] --> P2["P2 agent 级兼容<br/>10–14 周"] --> P3["P3 产品 MVP<br/>10–14 周"] --> L["之后<br/>按需"]
```

| 阶段 | 周期（估算） | 交付 | 验收标准 |
|---|---|---|---|
| **P0 三平台 spike** | 4–6 周 | nsh 的 Rust 外壳（窗口、侧栏、两栏分屏）+ `term.surface` 组件的三套宿主：macOS NSView + CAMetalLayer、Windows 子 HWND、Linux GtkWidget + dmabuf 纹理；同一个 wgpu 渲染器画 200×60 网格；接真实 PTY（Unix 用 openpty，Windows 用随包 ConPTY）跑 zsh 和 pwsh（只需最小解析）；三平台 IME 打通；3-OS CI 跑起来 | 见第 2 节三平台清单，全部通过才进 P1；某个平台不通过就启用它的替代方案并重估工期 |
| **P1 term-core v0** | 8–12 周 | 完整解析器（含 `:` 子参数）、8 字节 Cell 与旁路表、PageList（暂不压缩）、主屏与备用屏、SGR 全集、基本模式；三平台字体后端（CoreText、DirectWrite、fontconfig + FreeType）、字形图集和 box drawing（CPU sprite）、选区、惯性滚动 | 三平台日常可用：zsh、bash、pwsh、less、vim；vttest 光标移动与屏幕特性两个菜单通过；模糊测试 24 小时无崩溃；三个后端渲染金样通过 |
| **P2 agent 级兼容** | 10–14 周 | Kitty 键盘协议、DEC 2026、Mode 2027 与宽度表、bracketed paste、SGR 鼠标、焦点事件、查询应答、OSC 8/52/133/7501/7577（带 MAC 校验）、win32-input-mode；daemon（UDS / Named Pipe）、Job Object 回收、agent-cli、worktree 管理、状态环 | Claude Code、Codex、Neovim、htop 的回放语料三平台全部通过（含走 ConPTY 的回放）；esctest2 通过率 80% 以上；ASCII 解析 400 MB/s 以上；按键到帧提交 p99：macOS 8 ms、Windows 10 ms、Linux 12 ms 以内 |
| **P3 产品 MVP** | 10–14 周 | 重排、冷页压缩与按字节限滚动、Review diff 视图 + nsh 评论面板、Last-Turn Diff（影子仓库 + ref）、CoW（clonefile / FICLONE / ReFS 块克隆 + 回退）、会话恢复（OSC 7577）、SSH 远端 daemon、三平台基础无障碍（AX / UIA / AT-SPI）、签名打包（macOS 公证、Windows Authenticode、Linux deb/rpm/AppImage）、Windows IME 换 TSF | 10 个 pane × 5 万行实测低于 250 MB；esctest2 90% 以上；三个平台各有人连续日用两周，不再回到原来的终端 |
| **之后** | 按需 | ACP 卡片流、Windows 换 DComp visual 消除 airspace（需要 nsh 上游支持键盘与 IME）、Flatpak、nsh 做的 iOS 伴侣端、QUIC、CDP 预览 | — |

**合计（估算）**：四阶段区间相加 32–46 周，约 8–11 个月（含余量），比只做 macOS 的 6–9 个月多约 30–40%。工期风险集中在：兼容性长尾（Ghostty 从开工到 1.0 约两年，已确认；本方案的「4–6 个月让主要项可用」是估算）、三平台 IME、nsh 非 mac 后端成熟度（[13](13-risks.md)）。

## 2. P0 三平台 spike 验收清单

**共用：**

- [ ] 同一份 wgpu 渲染器代码在三平台出图；
- [ ] 空闲 0 帧；滚动输出时跟上显示器刷新率；
- [ ] 拖拽窗口和分屏手柄时不拉伸、不闪黑；
- [ ] 软件内测按键到帧提交：macOS 8 ms、Windows 10 ms、Linux 12 ms 以内（估算目标）；
- [ ] 3-OS CI 全绿（term-core 单测、回放样例、构建、金样用软件后端）；
- [ ] 产出一份 `spike-report`：每个「待验证」项变成「已确认」或「不支持」，并更新 [06](06-shell-nsh.md)。

**macOS：**

- [ ] 在 Retina 屏和 1x 外接屏之间拖动，字形按新倍率重建、保持清晰；
- [ ] 点击成为 first responder；Tab 和 Shift+Tab 能进出；
- [ ] Cmd 快捷键归外壳（如 Cmd+T）；Ctrl+C、Ctrl+R、Option 组合、Esc 送到 PTY；
- [ ] 拼音、双拼、日文假名、emoji 面板（Ctrl+Cmd+Space）能输入；预编辑画在光标处，候选窗跟随；组合期间退格/回车/空格归输入法；
- [ ] nsh 弹层盖在视图上方；第二个窗口也能挂终端；
- [ ] VoiceOver 能把终端读成文本区域并读出当前行。

**Windows：**

- [ ] 子 HWND 跟随布局移动、裁剪、隐藏；
- [ ] 100%、150%、200% 混合 DPI 的多显示器间拖动后字形清晰；
- [ ] 点击获得焦点后 Ctrl+C、Ctrl+R、Alt 组合送到 ConPTY；外壳快捷键（如 Ctrl+Shift+T）经 `ShellHost` 转发生效；
- [ ] 新版微软拼音、搜狗、日文 IME 能输入；预编辑画在光标处；候选窗跟随；
- [ ] 列出 airspace 挡住了哪些 nsh 弹层，并验证独立 popup 窗口方案可行；
- [ ] 随包 ConPTY 跑 pwsh 和 cmd；win32-input-mode 下按键正确；OSC 7501/7577/133 透传情况；Kitty 键盘协议是否穿透；
- [ ] 讲述人能读出当前行（可推迟到 P1）。

**Linux：**

- [ ] GtkWidget 嵌入并能获得焦点；
- [ ] dmabuf 纹理在 GNOME Wayland、KDE Wayland、X11 上都能显示；用 `GDK_DEBUG=offload,dmabuf` 确认没有回读（不行就切到回读兜底，并记下延迟）；
- [ ] 125%、150% 分数缩放下清晰；
- [ ] IBus 拼音、Fcitx5 拼音和日文，在 Wayland（text-input-v3）和 X11 上都能输入；候选窗跟随光标；
- [ ] 组合时外壳快捷键不误触发；
- [ ] GNOME 的 Orca 读屏器能读出当前行（可推迟到 P1）；
- [ ] NVIDIA 专有驱动上也跑一遍。

**判定：** 任何一项必须改 nsh 才能做到，记成 fork 补丁或上游 PR；某个平台整体不通过，就把该平台的 `ShellHost` 换成纯原生实现并重估工期。

## 3. 第一版砍掉的功能

- 移动端、QUIC/iroh、ACP 卡片流、CDP 与网页预览；
- kitty 图形协议和 sixel、连字；
- 共享内存环形缓冲（本机 UDS 足够）；
- 流式脱敏（只在 capture/导出/发给 agent 时做）；
- 多端独立重排（只承诺裁剪/缩放；TUI 无法重排）；
- Flatpak 和 Snap（沙箱里起宿主 shell 要绕一层 `flatpak-spawn --host`）；
- Windows 的 DComp 无 airspace 路线（依赖 nsh 上游）。

**不再砍**：Windows、ConPTY、Linux GUI（三平台同等，[ADR-0005](decisions/ADR-0005-three-platforms-equal.md)）。

规则：任何一项卡住超过两周就砍功能，不砍质量。

## 4. 里程碑检查点（设计）

| 时点 | 决策 |
|---|---|
| P0 结束 | 每个平台的 nsh 嵌入方案定案（保留 / 提 PR / 换纯原生外壳）；重估总工期 |
| P1 结束 | 内存与解析基线实测，修订第 [11](11-testing-perf.md) 的预算与红线 |
| P2 结束 | 回放语料与 esctest2 通过率是否达标；决定 P3 范围是否收缩 |
| P3 结束 | 三平台日用两周后发布第一个内部版本 |
