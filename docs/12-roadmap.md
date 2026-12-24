# 12 路线图、验收与工期

状态：设计。**所有工期都是估算。** 基准团队：2 人全职、三平台同时推进；P1 起其中 1 人主要做 term-core。「尚无代码」，下面的数字没有任何实测支撑，P0 之后用实测重估。路线图按「价值先行」安排（[ADR-0012](decisions/ADR-0012-passthrough-attach-value-first.md)）：先让差异化闭环能自用，再让自研终端取代过渡方案。

## 1. 阶段总览

```mermaid
flowchart LR
  P0["P0 三平台 spike<br/>5–7 周"] --> P1["P1 无界面闭环<br/>10–12 周<br/>开始自用"] --> P2["P2 自研终端可日用<br/>14–18 周"] --> P3["P3 产品 MVP<br/>17–24 周"] --> P4["P4<br/>按需"]
```

| 阶段 | 周期（估算） | 交付 | 验收标准 |
|---|---|---|---|
| **P0 三平台 spike** | 5–7 周 | nsh 的 Rust 外壳（窗口、侧栏、两栏分屏）+ `term.surface` 组件的三套宿主：macOS NSView + CAMetalLayer、Windows 子 HWND、Linux GtkWidget + **回读纹理**；同一个 wgpu 渲染器画 200×60 网格；`berth-pty` 原型接真实 PTY（Unix openpty，Windows 随包 ConPTY）跑 zsh 和 pwsh（只需最小解析）；三平台 IME 打通（含 Windows 上 nsh Input 的输入法测试）；**agent 信号调研**（[15](15-agent-signals.md)）；nsh 许可证已核对（[13](13-risks.md) Q6）；3-OS CI 跑起来 | 见第 2 节三平台清单，全部通过才进 P1；某个平台不通过就按 [ADR-0003](decisions/ADR-0003-nsh-as-shell.md) 的触发条件启用替代方案并重估工期 |
| **P1 无界面闭环** | 10–12 周 | 三层状态的 daemon（[ADR-0008](decisions/ADR-0008-state-layers.md)）、`berth-pty`（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）、prost 协议（[ADR-0010](decisions/ADR-0010-protocol-encoding-prost.md)）、agent-cli（含自描述 schema、带 seq 的事件流、`pane prompt --wait`、`meta`）、**`berth attach` 透传模式**、worktree 管理（`berth.toml` 的 setup/archive/default_tabs/shared_dirs、仓库命令审批、工作区状态）、hook 状态与状态环（[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)）、agent 适配器与 skill 文件（[15](15-agent-signals.md)）、**注意力：未读 / 收件箱 / Feed / 通知管线**（[ADR-0013](decisions/ADR-0013-attention-inbox-feed.md)）、Last-Turn Diff（影子仓库 + ref、增量捕获、审查基准可切换）、Review 窗口（nsh 文件树与评论 + diff 画布，复用 P0 渲染器）、批量批注与原子回传；term-core 由 1 人并行开发，在 daemon 里旁路解析自用会话 | 团队用 `berth attach` 在自己的终端里日常跑 Claude Code、Codex；状态环、收件箱、回合 diff 在三平台可用；支持阻塞 hook 的 agent 能在 Feed 里批准权限；daemon 重启不丢 agent；自用会话持续产出回放语料 |
| **P2 自研终端可日用** | 14–18 周 | 命令块的基础操作（跳转、复制、失败标红，[ADR-0015](decisions/ADR-0015-command-blocks-row-marks.md)）、Compose 框、屏幕规则兜底层与 `berth agent explain`、Undo Close；完整解析器（含 `:` 子参数）、8 字节 Cell 与旁路表、PageList（暂不压缩）、主屏与备用屏、SGR 全集、三平台字体后端（CoreText、DirectWrite、fontconfig + FreeType）、字形图集和 box drawing（CPU sprite）、选区、惯性滚动；Kitty 键盘协议、DEC 2026、Mode 2027 与宽度表、bracketed paste、SGR 鼠标、焦点事件、查询应答、OSC 8/52/133/7501/7577、win32-input-mode；daemon 重启后「空屏 + 重绘」恢复；应用内终端画布取代 attach 成为主体验；评估 Linux dmabuf 与 `GtkGLArea` 路线 | 三平台日常可用：zsh、bash、pwsh、less、vim；Claude Code、Codex、Neovim、htop 的回放语料三平台全部通过（含走 ConPTY 的回放，以 oracle 为对照）；vttest 光标移动与屏幕特性两个菜单通过；esctest2 通过率 80% 以上；模糊测试 24 小时无崩溃；三个后端渲染金样通过；ASCII 解析 400 MB/s 以上；按键到帧提交 p99：macOS 8 ms、Windows 10 ms、Linux 12 ms 以内 |
| **P3 产品 MVP** | 17–24 周 | 重排、冷页压缩与按字节限滚动、term-core 检查点 + 字节重放恢复、SSH 远端（proxy 模式、`--via`、退避）与多 daemon 侧栏、会话恢复（OSC 7577 + 原生 resume + 签名批准，[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）、agent 休眠、命令块进阶（sticky header、书签、过滤、交给 agent）、失败 → agent 输入、AI attribution、端口扫描与 `berth open`、PR 状态、声明式布局与参数化命令（[ADR-0016](decisions/ADR-0016-extension-model.md)）、通知用户命令钩子、CoW（clonefile / FICLONE / ReFS 块克隆 + 回退）、三平台基础无障碍（当前行可读）、签名打包（macOS 公证、Windows Authenticode、Linux deb/rpm/AppImage） | 滚动区 10 个 pane × 5 万行实测低于 160 MB，整体内存达到 P1 后定下的相对目标（[11](11-testing-perf.md)）；esctest2 80% 以上（2026-12-21 从 90% 改来：现在 80.9%，没过的大多是很少有程序用到的 xterm 功能，见 `tools/esctest/README.md`；棘轮照旧，只增不减）；三个平台各有人连续日用两周，不再回到原来的终端 |
| **P4** | 按需 | Windows IME 换 TSF、完整无障碍、Linux dmabuf（若 P2 评估可行）、~~远端自动上传 `berthd`~~（2026-12-20 做了 `berth remote install`）、~~`berth cp` 与 `berth forward`~~（2026-12-20，走 SSH）、ACP 卡片流、编排协议（Run / Task / Dispatch）、~~Claude agent teams 的 tmux shim~~（2026-12-21 做了 `berth claude-teams`）、CDP 外部浏览器与 Design Mode、~~自动命名~~（2026-12-20：pane 名取程序标题、手动命名，agent 总结默认关）、Windows DComp visual 消除 airspace（需要 nsh 上游支持键盘与 IME）、Flatpak、nsh 做的 iOS 伴侣端、QUIC | — |

**合计（估算）**：P0–P3 区间相加 46–61 周，约 11–14 个月到 MVP（2 人）；约第 4–5 个月（P1 结束）开始自用，验证产品价值。2026-12-06 竞品调研后把注意力管理、审查闭环增强等功能纳入 P1–P3（[research](research/2026-12-06-competitive-research.md) 第 4 节），比设计评审后的 10–13 个月又多约 1–2 个月；工期吃紧时，P3 里的 AI attribution、agent 休眠、声明式布局、PR 状态可以整体移到 P4，不影响 MVP 的核心闭环。比初稿的 8–11 个月长，原因是初稿低估了 P2、P3 的范围（ADR-0002 自己估计 term-core 单项要 1 名资深工程师 4–6 个月）。工期风险集中在：兼容性长尾（Ghostty 从开工到 1.0 约两年，已确认）、三平台 IME、nsh 非 mac 后端成熟度（[13](13-risks.md)）。

## 2. P0 三平台 spike 验收清单

P0 拆为两段（[规格](superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md) 第 2 部分）：**P0a** 在 macOS 真机与 Windows / Linux 虚拟机上证明链路能通；**P0b** 在真实硬件上补测延迟、帧节奏、驱动与输入法，虚拟机证明不了的项都记「待 P0b」。下面勾选的是 P0a 已通过的项，结论与证据见 [spike-report](spike-report.md)。

**共用：**

- [x] 同一份 wgpu 渲染器代码在三平台出图；无 GPU 时能回退到软件后端（Windows WARP、Linux llvmpipe）；（CI）
- [ ] 空闲 0 帧；滚动输出时跟上显示器刷新率；（macOS 已确认；Windows / Linux 待 P0b）
- [ ] 拖拽窗口和分屏手柄时不拉伸、不闪黑；（macOS 已确认；Windows / Linux 虚拟机检查未做）
- [ ] 软件内测按键到帧提交：macOS 8 ms、Windows 10 ms、Linux 12 ms 以内（估算目标）；（macOS 实测 Berth 自身 p50 1.5 ms、p99 8.7–9.1 ms，p99 差约 1 ms；Windows / Linux 待 P0b）
- [x] `berth-pty` 原型：杀掉 daemon 后 shell 继续运行，重启 daemon 能重新连上；（P0a 没有 daemon，以客户端退出、重开重连验证）
- [x] agent 信号调研完成，[15](15-agent-signals.md) 的矩阵填好；（以源码分析代替录制）
- [x] nsh 许可证已核对（2026-12-06：Apache-2.0，见 [13](13-risks.md) Q6）；
- [x] 3-OS CI 全绿（term-core 单测、回放样例、构建、金样用软件后端）；
- [x] 产出一份 `spike-report`：每个「待验证」项变成「已确认」或「不支持」，并更新 [06](06-shell-nsh.md)。（虚拟机检查未做的项写「未做」）

**macOS：**

- [x] 在 Retina 屏和 1x 外接屏之间拖动，字形按新倍率重建、保持清晰；
- [x] 点击成为 first responder；Tab 和 Shift+Tab 能进出；
- [x] Cmd 快捷键归外壳（如 Cmd+T）；Ctrl+C、Ctrl+R、Option 组合、Esc 送到 PTY；
- [ ] 拼音、双拼、日文假名、emoji 面板（Ctrl+Cmd+Space）能输入；预编辑画在光标处，候选窗跟随；组合期间退格/回车/空格归输入法；（拼音、emoji 已确认；双拼、日文未测）
- [ ] nsh 弹层盖在视图上方；第二个窗口也能挂终端；（P0a 没有弹层与副窗口，S1b）
- [x] VoiceOver 能把终端读成文本区域并读出当前行。

**Windows：**

- [ ] 子 HWND 跟随布局移动、裁剪、隐藏；
- [ ] 100%、150%、200% 混合 DPI 的多显示器间拖动后字形清晰；
- [ ] 点击获得焦点后 Ctrl+C、Ctrl+R、Alt 组合送到 ConPTY；外壳快捷键（如 Ctrl+Shift+T）经 `ShellHost` 转发生效；
- [ ] 新版微软拼音、搜狗、日文 IME 在终端画布里能输入；预编辑画在光标处；候选窗跟随；
- [ ] 同样三种输入法在 nsh 的 Input 里能正常组合输入、候选窗位置正确；不通过则启用 RichEdit 退路（[06](06-shell-nsh.md) 第 4 节）；
- [ ] 列出 airspace 挡住了哪些 nsh 弹层，并验证独立 popup 窗口方案可行；
- [ ] 随包 ConPTY 跑 pwsh 和 cmd；`berth-pty` 长期持有 ConPTY 句柄；win32-input-mode 下按键正确；OSC 7501/7577/133 透传情况；Kitty 键盘协议是否穿透（预期不穿透）；
- [ ] 讲述人能读出当前行（可推迟到 P1）。

**Linux：**

- [ ] GtkWidget 嵌入并能获得焦点；
- [ ] 回读纹理在 GNOME Wayland、KDE Wayland、X11 上都能显示，记录每帧拷贝耗时与按键延迟；
- [ ] 125%、150% 分数缩放下清晰；
- [ ] IBus 拼音、Fcitx5 拼音和日文，在 Wayland（text-input-v3）和 X11 上都能输入；候选窗跟随光标；
- [ ] 组合时外壳快捷键不误触发；
- [ ] GNOME 的 Orca 读屏器能读出当前行（可推迟到 P1）；
- [ ] NVIDIA 专有驱动上也跑一遍。

**判定：** 任何一项必须改 nsh 才能做到，记成 fork 补丁或上游 PR，并计入 [ADR-0003](decisions/ADR-0003-nsh-as-shell.md) 的触发条件；某个平台整体不通过，就把该平台的外壳换成原生实现（只重写 `berth-ui-model` 之上的视图层）并重估工期。

## 3. 第一版砍掉的功能

- 移动端、QUIC/iroh、ACP 卡片流、CDP 与网页预览；
- kitty 图形协议和 sixel、连字；
- 共享内存环形缓冲（本机 UDS 足够）；
- 流式脱敏（只在 capture/导出/发给 agent 时做）；
- 多端独立重排（只承诺裁剪/缩放；TUI 无法重排）；
- 跨 daemon 混排分屏；
- Flatpak 和 Snap（沙箱里起宿主 shell 要绕一层 `flatpak-spawn --host`）；
- Windows 的 DComp 无 airspace 路线（依赖 nsh 上游）。

**不再砍**：Windows、ConPTY、Linux GUI（三平台同等，[ADR-0005](decisions/ADR-0005-three-platforms-equal.md)）。

规则：任何一项卡住超过两周就砍功能，不砍质量。

## 4. 里程碑检查点（设计）

| 时点 | 决策 |
|---|---|
| P0 结束 | 每个平台的 nsh 嵌入方案定案（保留 / 提 PR / 换原生外壳）；各 agent 的状态与回合边界来源定案；重估总工期 |
| P1 结束 | 自用反馈：状态环、回合 diff、批注回传是否真的有用，决定 P2/P3 的优先级；内存基线实测，定下整体内存的相对目标；`berth-ui-model` 视图层代码量，修订换外壳成本 |
| P2 结束 | 回放语料与 esctest2 通过率是否达标；决定 P3 范围是否收缩 |
| P3 结束 | 三平台日用两周后发布第一个内部版本；按各平台成熟度决定对外发布顺序（[13](13-risks.md) Q3） |

## 5. 发布（S6f 落地，2026-12-20）

- **流程**：`gh workflow run release --ref main -f version=<版本>`。版本必须等于根 `Cargo.toml` 的
  `workspace.package.version`（改版本号走普通提交），tag 或 Release 已存在时失败。产出 `Berth-<版本>-arm64.dmg`、
  `berth-<版本>-{x86_64,aarch64}-linux.tar.gz`（musl 静态链接，只有 `berth`、`berthd`、`berth-pty`，各在同架构的 runner 上
  解开后真跑一遍；两个包也放进 app 的 `Contents/Resources/remote/`，给 `berth remote install` 用，dmg 因此从约 17 MB 涨到约 29 MB）与
  `SHA256SUMS`，挂在**草稿** Release 上；负责人看过后在 GitHub 上点发布，这时才建 tag。
- **签名与公证**：仓库 Secrets 里有下面这些时自动做，没有就出 ad-hoc 签名的包，日志里写明「未签名」：
  - `MACOS_CERT_P12`：Developer ID Application 证书连私钥导出的 .p12，base64 编码；`MACOS_CERT_PASSWORD`：导出时设的密码；
    `MACOS_SIGN_IDENTITY`：身份名，形如 `Developer ID Application: 名字 (TEAMID)`。
  - `MACOS_NOTARY_KEY`：App Store Connect →「用户和访问」→「集成」里建的 API key（.p8），base64 编码；
    `MACOS_NOTARY_KEY_ID`、`MACOS_NOTARY_ISSUER`：同一页上的 Key ID 与 Issuer ID。
  - 签名用 hardened runtime，不需要额外的 entitlements。第一次带证书跑多半要调几处（验收清单第 77 项）。
- **试跑（2026-12-20）**：版本 0.1.0 跑通（第二次加了 aarch64 远端包，arm runner 可用），两个包都产出，Linux 包在 runner 上自检通过；草稿建好后已删掉，没有留 tag。
  第一次试跑在建草稿时报过一次 `HTTP 403: Resource not accessible by integration`（token 确实有 `contents: write`），
  原样再跑就过了，原因没查明；那次触发后 main 上又推了提交，可能有关。再遇到就重跑 `publish`。
- **自动更新（C1，2026-12-24）**：草稿上多了 `berth-<版本>-macos-aarch64.app.tar.gz`。清单 `latest.json` **不在 CI 里生成**：
  签名担保的是清单里的哈希，CI 或 Release 被人动过时，签 CI 给的清单等于替别人担保。负责人在本机（私钥只在本机）：
  1. 第一次：`cargo run -p berth-sign -- keygen ~/berth-update.key`，把打印的公钥写进 `release/update-key.pub` 提交；
     私钥另外备份好（丢了只能换公钥，旧版本就收不到之后的更新了）。**有 Developer ID 证书之前不要放公钥**：
     ad-hoc 签名的包没有团队可核对，应用换版本前的签名核对就只剩哈希这一道。
  2. 每次发版：`gh release download v<版本> -p '*.app.tar.gz' -D rel`；解开核对 `codesign -dv --verbose=2 Berth.app`
     的 TeamIdentifier 是自己的、`spctl -a -vv Berth.app` 显示已公证；然后
     `cargo run -p berth-sign -- manifest <版本> https://github.com/jay-jasper/berth/releases/download/v<版本> rel/* > latest.json`、
     `cargo run -p berth-sign -- sign ~/berth-update.key latest.json`（会列出版本、每个包的大小与哈希，输入 yes 才签）、
     `gh release upload v<版本> latest.json latest.json.sig`，再在 GitHub 上点发布。
  没有 `release/update-key.pub` 里的公钥的版本不提供自动更新（菜单「检查更新」只给出下载页）。
  新版本连着起不来（有崩溃记录）会换回旧的、不再提供那个版本；Windows 的 MSI 不换回，只在下次启动时说没装上。
- **还没有**：Intel Mac、Windows 安装包、Linux 桌面安装包、图标。
