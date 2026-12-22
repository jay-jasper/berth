# 11 测试、基准与性能红线

状态：设计。目标是让「全自研内核」的兼容性长尾可度量、可回归。门槛数字除特别说明外都是**估算**（目标值），P0/P2 实测后修订。

## 1. 测试分层

| 类型 | 做法 | 门槛（估算） |
|---|---|---|
| 单元测试 | term-core 无 IO，直接喂字节比网格；每个 dispatch 处理器带出处（esctest2 用例名或回放语料） | 合并必过 |
| vttest | 在无界面 term-core 里跑，把每屏网格哈希和人工确认过的基准比对（vttest：invisible-island.net，已确认存在） | P2 通过光标移动、屏幕特性两个菜单；P3 覆盖主要菜单 |
| esctest2 | 用 Python 脚本驱动，通过查询序列读回终端状态，自动判定（ThomasDickey/esctest2，已确认存在） | P2、P3 通过率 80% 以上（P3 原定 90%，2026-12-21 改） |
| 真实 TUI 回放 | 录下 Claude Code、Codex、Neovim、htop 的真实会话（PTY 字节流 + 时间戳），回放进 term-core，逐帧比对网格快照；正确性基准来自 oracle（1.2 节）或人工确认的快照。P1 起 `berth attach` 自用会话经脱敏后持续进入语料库 | 每个程序至少 20 段会话；P2 起全部通过才能合并 |
| 模糊测试 | cargo-fuzz 打解析器和整个 `Terminal`，随机字节夹杂随机 resize | CI 每晚跑；发布前 24 小时无崩溃 |
| 属性测试 | proptest：重排往返（宽度 A→B→A 后逻辑行不变）、alt screen 切换不污染主屏、协议编解码往返 | P3 |
| 渲染金样 | 离屏 wgpu 渲染到纹理，与金样图像素比对：CJK、emoji、box drawing、下划线样式；Metal、DX12、Vulkan 分别存基准，允许小容差 | P1 起 |
| 契约测试 | `ShellHost` 与 `CanvasHost` 三平台各一份：终端有焦点时外壳快捷键命中/未命中/IME 组合中三种情形（[06](06-shell-nsh.md)） | P0 起 |
| ConPTY 回放 | Windows 上把同一回放语料再经 ConPTY 跑一遍，比对与 Unix PTY 的网格差异（resize 重绘、win32-input-mode、Kitty 键盘协议穿透） | P2 起 |
| 进程回收测试 | 起一棵含 `setsid`、daemonize、嵌套 shell 的进程树，关闭 pane 后断言无残留（三平台各一套实现） | P1 起 |
| daemon 存活测试 | 杀掉 daemon（含 `SIGKILL` 与模拟 panic=abort）后，`berth-pty` 下的进程继续运行；新 daemon 重新连上并恢复屏幕（检查点 + 之后的字节重放；检查点用不了时只重放缓冲）；断言输入类消息从不进入持久化路径 | P1 起 |
| 协议兼容测试 | schema 快照测试（导出全部 prost 消息的标签表，与仓库基准比对，只允许新增）；黄金字节样本（旧版本编码的样本新版必须能解）；编解码往返的属性测试 | P1 起 |
| Git 测试 | 临时仓库里跑 baseline 捕获、增量捕获（含文件监听丢事件时 stat 扫描兜底）、diff、hunk 回滚、worktree 生命周期；含 `git gc --prune=now` 后 baseline 仍可用（影子仓库 + ref） | P1 起 |
| agent 适配器测试 | 每个 agent 的 hook 事件样本 → 状态 / 回合边界 / Feed 请求的映射；Feed 超时后交还 agent 的输出格式；hook 在 daemon 不可达时静默成功；屏幕规则用回放语料逐条验证（每条规则至少一段录制），`agent explain` 的输出稳定 | P1 起（屏幕规则 P2） |
| 注意力与通知测试 | turn / seen_turn 在多客户端间一致；Feed 第一个回答生效；来自终端输出与远端的通知被剥控制字符、限长、限速；已接 hook 的 agent 不产生重复通知 | P1 起 |
| 原子提交测试 | `Submit::WhenIdle` 在 agent 忙时等待、在 blocked 时拒绝；批注批次的发送、Resolve、下一批自动带上未解决项 | P1 起 |
| 恢复安全测试 | 篡改批准记录（命令前缀、cwd、环境变量、签名）后不自动执行；经 socket 提出的恢复绑定只返回 `approval_required`；仓库 `berth.toml` 命令变化后重新要求审批 | P3（仓库命令审批 P1） |
| IME 与平台手测 | 见 [07](07-input-ime-a11y.md) 第 3 节的矩阵；另测 Compose 框里的中文长文本输入 | P0 起，每次发布前 |

**已落地的（S4a 计划 1，2026-12-14）**：

| 类型 | 入口 | 现状 |
|---|---|---|
| 真实 TUI 回放 | `cargo test -p berth-rec --test corpus`；语料与重录办法见 [`corpus/README.md`](../corpus/README.md) | 70 段、约 970 个检查点：nvim 20、vim 20、less 5、git 5、tmux 2、fzf 2、bat 2、nano 1、原始转义 13（都是合成内容）。查询应答补全之后（S4a 计划 3）重录过一次——程序拿到应答后会走新的路径。Claude Code、Codex、htop 的会话会显示本机信息，录成 `*.berthrec.local` 留在本地，不入库 |
| 差分对照 | `cd tools/oracle && cargo run -- compare ../../corpus`；结论在 [`corpus/verdicts.toml`](../corpus/verdicts.toml) | CI 的 `conformance` 任务里跑；有没看过的差异、或结论已经过时，都失败 |
| esctest2 | [`tools/esctest/run.sh`](../tools/esctest/README.md)；棘轮 `tools/esctest/baseline.txt` | 640 个用例，通过 518（80.9%，S4a 计划 6 结束时）。期望按 xterm 413 及以后的行为。没过的 80 个都在有意不做的几类里，另有 42 个 xterm 自己也不过；明细见 `tools/esctest/README.md` |
| Unicode 表 | `sh tools/gen-unicode/fetch.sh target/ucd && cargo run -p gen-unicode -- --check target/ucd`；`cargo test -p term-core --test grapheme` | 表可复现（CI 的 `conformance` 任务核对）；UCD 的 GraphemeBreakTest 全过；模式 2027 有固定种子的随机用例检查网格的不变量（宽字符头尾配对、光标在屏幕里） |
| 模糊测试 | `cd fuzz && cargo +nightly fuzz run parser`（或 `terminal`、`fastpath`：整串写与逐个写结果相同）；工作流 `.github/workflows/fuzz.yml`（和 ci 一样只手动触发，还没有开定时） | 解析器的目标还检查「怎么分块都得到同一串动作」；`Terminal` 的目标与 `crates/term-core/tests/robustness.rs` 用同一组不变量 |

### 1.1 回放录制格式（设计）

```text
.berthrec = 头(JSON 一行) + 记录流
头: { "v":1, "app":"claude-code", "version":"…", "cols":120, "rows":40, "env":{…可公开部分…}, "platform":"macos" }
记录: [t_ms: u32 | dir: u8(0=PTY输出 1=用户输入 2=resize) | len: u32 | bytes]
```

录制时先过脱敏（[02](02-protocols.md) 第 7 节）再入库；语料入库前人工确认不含秘密。`*.berthrec.local` 已在 `.gitignore`，供个人未脱敏录制使用。

期望的屏幕是文本快照（`.snap`，定义在 `tools/berth-rec/src/snapshot.rs`）：每个检查点一段——表头（序号、时间、尺寸、光标、是否备用屏）、每行的文字（`|…|`，去掉行尾空白）、每行非默认的属性段（`@ 行: 起-止 属性`）。检查点取在「一批输出之后、下一次输入或改尺寸之前」，以及录制的结尾。多数时候那是程序画完一帧、等人反应的时刻；但终端的应答也记在输入方向，所以程序一边输出一边发查询时（nvim 启动），检查点会落在一帧的中间——它仍然是确定的（回放只取决于文件），只是不一定是「一帧」。表头总是带光标的位置（隐藏时加 `hidden`），并列出不在默认值上的模式（`modes=app-cursor,paste,mouse=any…`）。属性现在只有前景、背景、粗体、反显；内核支持了更多（下划线样式、超链接……）就往属性段里加词，不改结构。

`berth-rec script` 按脚本录制（等多久、发什么键、改成多大），不需要真实终端：程序跑在 PTY 里，term-core 充当终端回答它的查询，应答记在输入方向——和在真实终端里录的同形。脚本录制不走上面的脱敏：它靠的是只录合成内容、给程序一份固定的环境（固定的 `PATH`、`TZ=UTC`、`HOME` 指向临时目录），测试再扫一遍录制里有没有本机的路径。直接打印转义序列的脚本（`corpus/raw`）分阶段跑、阶段之间等一次回车，每个阶段结束都有检查点。

### 1.2 差分对照（oracle）

同一份录制字节同时喂 term-core 和一个现成内核（如 alacritty_terminal、libghostty-vt），比对网格。**只作离线工具**，放在 `tools/oracle`，不在产品依赖图里；CI 用 `cargo deny` 保证产品 crate 不依赖它们（[00](00-overview.md) 第 5 节）。项目负责人已允许（2026-12-06 设计评审，[13](13-risks.md) Q4）。oracle 与 term-core 不一致时，以规范和人工判断定是谁错，结论写进用例。

落地（S4a）：对照内核是 `alacritty_terminal`；`tools/oracle` 是工作区之外的独立 cargo 工程（自己的 `Cargo.lock`），所以工作区的 `cargo deny` 禁用清单原样有效。两边用同一组检查点、同一种文本快照，逐个检查点比对；结论在 `corpus/verdicts.toml`，每条写明谁错（`term-core` / `oracle` / `both-ok`）和依据，并且按检查点带着差异的指纹——同一处的差异以后变了，旧结论就不再生效。对照内核不是标准答案——它不支持的东西（如模式 47）也会造成差异。

## 2. 三平台 CI 矩阵（设计）

| 作业 | macOS | Linux | Windows |
|---|---|---|---|
| runner | macos-15（arm64） | ubuntu-24.04 | windows-2025 |
| term-core、协议、回放、模糊（短时） | ✓ | ✓ | ✓ |
| 渲染金样 | Metal 在托管机上能否用待验证；不行就放自建 Mac runner | 软件 Vulkan：lavapipe | 软件 DX12：WARP |
| 宿主视图与输入契约测试 | ✓（需要 GUI 会话，待验证） | X11 用 Xvfb；Wayland 用无头 compositor（weston 或 sway headless；注意 weston 不支持 text-input-v3，已确认，IME 测试要换别的） | ✓（交互桌面会话，待验证） |
| PTY / 进程回收 | openpty + 轮询回收 | openpty + cgroup/subreaper | ConPTY（随包 OpenConsole）+ Job Object |
| CoW | APFS `clonefile` | 若 runner 文件系统为 ext4 则测回退；btrfs/XFS 用 loop 设备（待验证） | ReFS 需要 Dev Drive 或 ReFS 卷（托管机是否可用待验证） |
| 打包冒烟 | ✓ | ✓ | ✓ |

runner 标签以当时 GitHub 提供的为准（待验证）。P0 起每个 PR 必须三平台全绿；只有「P0 spike 验收」里需要真机和输入法的项走手测。

```yaml
# .github/workflows/ci.yml（示意，设计；实现阶段再创建）
strategy:
  fail-fast: false
  matrix:
    os: [macos-15, ubuntu-24.04, windows-2025]
steps:
  - uses: actions/checkout@v4
  - run: cargo test --workspace --locked
  - run: cargo test -p term-core --features replay   # 回放语料
  - run: cargo deny check bans                        # 产品依赖图禁止第三方终端/UI 库（tools/oracle 除外）
  - run: cargo test -p term-proto --test schema_snapshot   # prost 标签表只允许新增
```

## 3. 基准

| 基准 | 内容 | 备注 |
|---|---|---|
| 解析微基准 | 纯 ASCII 日志、SGR 密集、Unicode 密集 | 只测扫描 + 分派 |
| 端到端 `cat` | `cat` 100 MB 文件到 pane，测到网格稳定 | 受 PTY、样式应用、宽度查表限制 |
| 内存 | 每个 pane 在 1 万和 5 万行时的 RSS | 对照第 5 节的预算 |
| 延迟 | 按键事件到帧提交（软件内埋点） | 口径见第 4 节 |
| 帧时间 | p50/p99 | 空闲 0 帧是硬指标 |
| 传输 | 刷屏场景下 ScreenDelta 字节数与压缩后字节数 | 验证 [08](08-protocol-transport.md) 的流量估算 |

基准进 CI 并设回归阈值（相对上一版本的变化幅度，值待基线建立后定）。

## 4. 性能红线（修正口径）

| 指标 | 原方案 | 问题 | 修正后的口径与目标（估算） |
|---|---|---|---|
| 解析吞吐 | SIMD 快路径，解析 >400–500 MB/s | 只测解析器的微基准可以做到，`cat` 端到端受 PTY 和网格写入限制；瓶颈通常在样式应用和宽度查表，不在扫描 ESC（已确认） | **分开定义两个数**：解析微基准 ASCII ≥ 400 MB/s（目标）；端到端 `cat` 另设目标，P1 实测后定。**实测（2026-12-15，M3 Pro，`cargo bench -p term-core`）**：S4b 做完后解析器单独约 2300 MiB/s，`Terminal::feed` 纯 ASCII 245–270（之前 48，目标 150）；各种流见 S4b 规格 5.5 |
| 延迟 | 输入到光子 < 8 ms | 做不到：高速摄像实测 macOS 上最快的终端约 29 ms（lkhrs，2022）；显示器扫描和合成器占一帧以上；daemon 往返（已确认） | **只承诺软件内部指标**：按键事件到帧提交 p99 — macOS 8 ms、Windows 10 ms、Linux 12 ms；不承诺光子延迟 |
| 冷启动内存 | 单会话 < 35 MB | 很紧：nsh 实测 AppKit 空窗口约 17 MB，再加 GPU 上下文、字形图集、daemon 与客户端两个进程、每个 pane 一个 `berth-pty`；第三方测的空闲内存 Alacritty 约 75 MB、Ghostty 约 174 MB（旧版本，已确认来源） | **不设绝对数**；P0/P1 实测三平台的客户端 + daemon + 持有进程 RSS 基线，P1 结束时定相对目标（待验证） |
| 帧率 | 稳定 120 FPS | 做得到，前提是 ProMotion 屏且主线程不做塑形和 IO（Zed/GPUI 公开宣称 120 FPS，已确认） | 滚动输出时跟上显示器刷新率；空闲 0 帧 |
| 滚动内存 | 10 个 worktree、各 5 万行，总 < 250 MB | 与 16 B cell 设计自相矛盾（见下）；且把进程基线混进了滚动预算 | **只约束滚动区**：10 个 pane × 5 万行的滚动区 ≤ 160 MB；8 B cell + 冷页压缩 + 按字节限制滚动，见第 5 节。整体内存用上一行的相对目标 |
| 远端流量 | 恒定几十 KB/s | 估算整屏滚动 60 Hz 约 600 KB/s，zstd 后约 100–200 KB/s | 自适应帧率；见 [08](08-protocol-transport.md) |

## 5. 内存预算计算

前提：10 个 pane（每个 worktree 一个）、每个 5 万行滚动、120 列。

| 方案 | 计算 | 结果 |
|---|---|---|
| 原方案 16 B cell | 10 × 50,000 × 120 × 16 B | 960 MB（已确认算术） |
| 8 B cell（Berth 布局） | 10 × 50,000 × 120 × 8 B | 480 MB（已确认算术；Ghostty 讨论区估算有效占用约 12.5 B/cell，因为空白也预分配，见 ghostty discussions #9821） |
| 8 B + 冷页压缩 | 480 MB ÷ 5（压缩倍率为**估算**） | 约 96 MB |
| 原目标上限（含进程基线） | — | 250 MB（已改为滚动区 ≤ 160 MB，见下） |

若 cell 用 16 B 且只做 5 倍压缩，也要 192 MB，加上 GPU 上下文、图集和两个进程的基线，余量很小。结论：**只有活动区用定长 cell、滚动区压缩（裁掉行尾空白、样式改存成 run、再 LZ4 或 zstd），并且按字节限制滚动长度，滚动区才压得进 160 MB。**

预算口径（设计，估算）：**硬目标只针对滚动区**；进程基线（daemon、客户端、持有进程）在 P0/P1 实测后定相对目标，不再和滚动区加总成一个绝对数——wgpu 在 Vulkan、DX12 上光驱动的常驻内存就可能占掉几十 MB，事先定绝对数没有依据。

```text
滚动区：10 × 每 pane 字节上限 ≤ 160 MB → 每 pane 默认上限 16 MiB（压缩后）    ← 硬目标（P3 验收）
进程基线（参考值，待实测）：
  ├─ daemon（运行时、SQLite、Git 缓存）               ≈ 30 MB
  ├─ 客户端（nsh 外壳 + wgpu + 图集 + 镜像网格）        ≈ 60 MB，可能更高
  └─ berth-pty × 10                                   ≈ 10–20 MB
```

每 pane 16 MiB 压缩后上限，按 5 倍压缩与行尾裁剪，大致能容纳 10 万行量级的典型输出（估算，强依赖输出内容）；上限按字节而非行数，因为宽终端和高密度输出（每行都满列、样式多变）单行体积差异很大。`ScrollbackStats` 对用户可见，用户可按 pane 调高。以上是当初的估算。

**实测（S4b，2026-12-15）**：没有用 LZ4 / zstd，只靠裁行尾、样式成段、省长度表，5 万行 × 120 列：普通文本 6.8 MiB、带颜色的日志 5.2、中文 15.4，都在每 pane 16 MiB 之内；10 个 pane × 5 万行普通文本约 68 MiB。

**进程实测（S6 之后，2026-12-20，M3 Pro，release 构建，`scripts/measure-memory.sh`）**：一个隔离的 daemon 开 10 个 pane，
宽 120，每个灌 5 万行，量 RSS：

| 内容 | berthd | berth-pty × 10（合计） |
|---|---|---|
| 空 pane（基线） | 10.6 MiB | 20.8 MiB |
| 普通文本（约 110 列） | 99.7 MiB | 61.9 MiB |
| 带颜色的日志 | 126.4 MiB | 61.8 MiB |
| 中文（约 50 个汉字） | 195.5 MiB | 61.7 MiB |

- **滚动区 ≤ 160 MB 的硬目标**：普通文本与带颜色的日志达标；中文 5 万行每 pane 约 15.4 MiB，贴着每 pane 16 MiB 的上限，
  10 个 pane 合计约 154 MiB（161 MB）。按字节限量保证了不会再多：更多的中文输出会淘汰最老的行，不会涨内存。
- berthd 比滚动区本身多出约 20–40 MiB：运行时、每个 pane 的屏幕与发送缓冲、分配器留着的空闲页。
- **持有进程**每个从空闲的 2 MiB 涨到约 6 MiB，多出的就是 ADR-0009 定的 4 MiB 输出环形缓冲。
  第一次量时约 10 MiB：环形缓冲逐步翻倍、每帧输出临时分配三份拷贝，用过的块被分配器留着（vmmap 里的 `Malloc Small (empty)`）；
  改成环形缓冲一次分配足、每条连接复用一块发送缓冲之后降到现在的数。属于进程基线，不在滚动区预算里。
- **复测（P3，2026-12-22）**：
  - 中文行的长度表不再存。原来每格记一个字节的长度，汉字的头格、尾格各一个，占一行的三分之一上下。现在写入时
    验证「每格正好一个字、宽字后面跟一格后半格」推得出来就不存，读的时候现推；带组合字符等推不出来的行照旧存。
    中文 5 万行每 pane 从 15.4 MiB 降到 8.0 MiB，berthd 从 195.5 降到约 107–120 MiB，**三种内容都在 160 MB 之内**。
  - 检查点（docs/03 第 4 节）生成之后再量（`MEM_SETTLE=40`）：一开始整份在内存里拼成几 MB 的一块，macOS 的
    malloc 留着释放的大块，berthd 多了约 60 MB；改成边生成边写文件（每次 64 KiB）之后不再涨：
    footprint 普通文本 94 MB、带颜色 119 MB、中文 115 MB。
  - 闲置久了 RSS 会被系统压缩压低（同一份数据有过 6 MiB 的读数），脚本另给 berthd 的 `footprint`（含被压缩的页）。
- **窗口进程没量**（要开窗口）：它镜像当前画面与翻看时取回的历史行缓存，不存整份滚动区。等 macOS 日用时用活动监视器看。
