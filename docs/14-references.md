# 14 参考项目与来源

逐项的功能调研、机制与集成提案见 [research/2026-12-06](research/2026-12-06-competitive-research.md)。

**总则：以下全部是「参考，不采用」。** 只借设计、协议和踩过的坑，不把任何代码引入终端内核和渲染层（[ADR-0002](decisions/ADR-0002-own-kernel-no-libghostty.md)、[ADR-0004](decisions/ADR-0004-wgpu-canvas.md)）。唯一采用的第三方框架是外壳 nsh（[ADR-0003](decisions/ADR-0003-nsh-as-shell.md)）。星标数和提交日期取自 2026-12-06（迪拜时间）的 GitHub API，之后会变。

「同名核对」：本文的 rex 指 Superlogical Rex（OSC 7501/7577、Block、Compose 输入都是它的术语）；Orca 指 stablyai/orca，与 `orca-cli/orca`（一个 Go 小工具）和 GNOME 的 Orca 读屏器重名，所以它在 Linux 上的命令叫 `orca-ide`；nsh.dev 与 nsh.tools、`nuta/nsh`（POSIX shell）无关（已确认）。

## 1. 项目速查

| 项目 | 是什么 | 技术栈 | 许可证 | Stars · 最近提交 | 借鉴什么（只读） | 状态 |
|---|---|---|---|---|---|---|
| **Rex**（Superlogical） | Mitchell Hashimoto 新公司做的终端 + 内置复用器；server 持有会话，Mac/iOS 客户端连上去；12/3 取消候补名单 | 客户端用 libghostty 渲染；server 支持 macOS/Linux/FreeBSD/Windows；Lua 配置、JSON CLI | 闭源（宣称永久免费） | 无公开仓库 | server 持有一切状态；session/window/block 模型；Compose 输入；OSC 7501/7577 规范；自描述 CLI；内置 Tailscale；iOS 客户端 | 参考，不采用；只实现其公开协议 |
| **cmux**（manaflow-ai） | 面向 AI agent 的 macOS 终端：竖排标签、通知环、内置浏览器、socket API | Swift + AppKit + libghostty | GPL-3.0-or-later；server 部分 BUSL-1.1 | 29,085 · 12/6 | 通知环与通知面板；OSC 9/99/777；侧栏元数据（分支、PR、端口）；socket API；用签名命令前缀做会话恢复 | 参考，不采用；GPL 不能照抄代码；只支持 macOS |
| **Warp** | 从终端演化来的 agent 开发环境，Block 模型 | Rust；自研 UI 框架（Metal/wgpu + winit fork）；vte fork | 客户端 AGPL-3.0；`warpui` 系列 crate 为 MIT | 66,223 · 12/6 | Block 模型（每条命令一组网格）；输入编辑器；GPU UI 框架思路 | 参考，不采用；自己维护 vte 与 winit 的 fork，说明上游满足不了需求 |
| **herdr** | 跑在现有终端里的 agent 复用器：每个 pane 标 working/blocked/idle，可分离会话 | Rust + ratatui + libghostty-vt + portable-pty | Apache-2.0（2026-07-22 从 AGPL 改过来） | 54,356 · 12/6 | 状态检测：进程识别 + 每个 agent 一份屏幕 manifest + hook，`agent explain`；NDJSON socket API；把 CLI 当插件 API；`agent.prompt` 的 wait；多机侧栏 | 参考，不采用；TUI 的 server 重启后进程不保留 |
| **herdr-app / herdr-core** | herdr 2：桌面 App + 后台运行时 `hc` + 手机 App；终端由 holder 进程托管，core 重启、更新、App 退出都不杀进程 | GPUI（gpui-pre 0.3.14 fork）+ gpui-kit + ghostty-sys + QuickJS mods；core 用 JSON-RPC 2.0 + OpenRPC | Apache-2.0 | 3,930 / 1,095 · 12/4、12/6 | holder 进程架构（印证 ADR-0009）；状态只认 OSC 7501；turn + seen 的跨客户端已读；`--via` 自定义传输；父子终端树 | 参考，不采用（按硬约束不引入代码） |
| **Orca**（stablyai） | 多 agent、每个任务一个 worktree，带 Diff 批注、编排、手机端 | TypeScript + Electron + xterm.js（WebGL）+ React Native | MIT | 158,614 · 12/6 | worktree 生命周期（后台创建、强制删除、保留未合并分支）；Annotate AI Diff 回传 agent；coordinator/worker 编排与 `worker_done`；Chat UI 与 CLI 互切 | 参考，不采用；它正是要摆脱的 Web 栈；其 `~/.orca/agent-hooks` 可作兼容目标（待验证） |
| **Ghostty** | 终端；libghostty 是它的核心库 | Zig；macOS 用 Swift/AppKit，Linux 用 GTK | MIT | — | 8 B `Cell = packed struct(u64)`；每页 style/字素/超链接表；PageList；SIMD 解析；程序化绘制框线；CoreText 字体路线；SurfaceView 的 NSTextInputClient | 参考，不采用（不链接 libghostty，按其布局自己实现） |
| **Alacritty / vte** | Rust 终端；`alacritty_terminal` 是其内核，`vte` 是解析器 | Rust | Apache-2.0（vte：Apache-2.0 / MIT） | — | `grid/resize.rs`（重排）、`storage.rs`、图集与字形缓存；`SYNC_UPDATE_TIMEOUT = 150ms`；`params.rs` 子参数；Cell ≤ 24 B | 参考，不采用；测试期 oracle 是否允许见 [13](13-risks.md) Q4 |
| **Zed** | 编辑器；终端基于 alacritty_terminal | Rust + GPUI | 各 crate 许可证不同（待核对） | — | `terminal_view` 与 IME 实现、`uniform_list` 虚拟化思路、`gpui_apple/shaders.metal` | 参考，不采用 |
| **WezTerm** | 终端 | Rust | MIT | — | `vtparse`、`wezterm-escape-parser`、`term/src/terminalstate` 的协议覆盖（kitty 图形、sixel）；稳定版 tag 停在 2024-02 | 参考，不采用 |
| **kitty** | 终端；Kitty 键盘协议、图形协议的来源 | C/Python | GPL-3.0（待核对） | — | `docs/keyboard-protocol.rst`、`kitty/key_encoding.c` | 只读规范；不引入代码 |
| **mosh** | 状态同步远程终端 | C++ | GPL-3.0（待核对） | — | `terminaldisplay.cc` 的状态差分思路 | 参考，不采用 |
| **nsh**（longbridge） | 跨平台原生 UI 框架 | Rust 核心 + 可选 TSX | Apache-2.0（`Cargo.toml` 与 `LICENSE-APACHE`；GitHub 字段显示 NOASSERTION，见 [13](13-risks.md) Q6） | 3,939 · 12/6 | —— | **采用**（仅外壳），见 [06](06-shell-nsh.md) |

## 2. 来源链接

### 2.1 外壳与平台

- nsh 仓库：<https://github.com/longbridge/nsh>；文档：<https://nsh.dev/docs/native-components>、<https://nsh.dev/docs/linux>、<https://nsh.dev/docs/windows>、<https://nsh.dev/elements/shader>
- nsh 源码：`crates/nsh-platform-macos/src/{native,keyboard,keymap,window}.rs`、`crates/nsh-platform-windows/src/{native,keymap}.rs`、`crates/nsh-platform-linux/src/{keymap,gpu}.rs`（均在 `https://github.com/longbridge/nsh/blob/main/` 下）
- wgpu `SurfaceTargetUnsafe`：<https://docs.rs/wgpu/latest/wgpu/enum.SurfaceTargetUnsafe.html>
- GTK：<https://docs.gtk.org/gtk4/class.GraphicsOffload.html>、<https://docs.gtk.org/gdk4/class.DmabufTextureBuilder.html>、<https://docs.gtk.org/gtk4/iface.AccessibleText.html>
- gtk4-rs #1278（wgpu 控件与 dmabuf 方案）：<https://github.com/gtk-rs/gtk4-rs/issues/1278>
- Fcitx 5 与 Wayland：<https://fcitx-im.org/wiki/Using_Fcitx_5_on_Wayland>；GTK 开发博客「Input methods in GTK+ 4」：<https://blogs.gnome.org/gtk/2018/03/06/input-methods-in-gtk-4/>
- winit-appkit `view.rs`：<https://github.com/rust-windowing/winit/blob/master/winit-appkit/src/view.rs>
- Ghostty SurfaceView：<https://github.com/ghostty-org/ghostty/blob/main/macos/Sources/Ghostty/Surface%20View/SurfaceView_AppKit.swift>
- AccessKit macOS 适配器：<https://github.com/AccessKit/accesskit/blob/main/adapters/macos/src/adapter.rs>
- Windows Terminal TSF：<https://github.com/microsoft/terminal/tree/main/src/tsf>

### 2.2 PTY、进程、文件系统

- CreatePseudoConsole：<https://learn.microsoft.com/en-us/windows/console/createpseudoconsole>
- NuGet Microsoft.Windows.Console.ConPTY：<https://www.nuget.org/packages/Microsoft.Windows.Console.ConPTY>
- ConPTY「Goodbye VtEngine」（PR #17510）：<https://github.com/microsoft/terminal/pull/17510>
- XNU `event.h`（`NOTE_TRACK` 不再支持）：<https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/event.h>
- ReFS 块克隆：<https://learn.microsoft.com/en-us/windows/win32/fileio/block-cloning>；Dev Drive：<https://learn.microsoft.com/en-us/windows/dev-drive/>

### 2.3 协议与终端知识

- OSC 7501：<https://www.superlogical.com/rex/docs/build/program-status>；作者博文：<https://mitchellh.com/writing/program-status-osc7501>
- OSC 7577：<https://www.superlogical.com/rex/docs/build/program-resume>
- Kitty 键盘协议：<https://github.com/kovidgoyal/kitty/blob/master/docs/keyboard-protocol.rst>
- DEC 2026 同步输出：<https://gist.github.com/christianparpart/d8a62cc1ab659194337d73e399004036>
- Mode 2027 / terminal-unicode-core：<https://github.com/contour-terminal/terminal-unicode-core>
- Semantic prompts（OSC 133）：<https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md>
- Paul Williams 的 DEC 解析器：<https://vt100.net/emu/dec_ansi_parser>
- vttest：<https://invisible-island.net/vttest/>；esctest2：<https://github.com/ThomasDickey/esctest2>
- Ghostty `page.zig`：<https://github.com/ghostty-org/ghostty/blob/main/src/terminal/page.zig>；滚动内存讨论 #9821：<https://github.com/ghostty-org/ghostty/discussions/9821>
- Alacritty vte `ansi.rs`：<https://github.com/alacritty/vte/blob/master/src/ansi.rs>
- ACP：<https://agentclientprotocol.com/protocol/overview>；仓库：<https://github.com/agentclientprotocol/agent-client-protocol>

### 2.4 Git

- gitoxide crate-status：<https://github.com/GitoxideLabs/gitoxide/blob/main/crate-status.md>
- `git gc`（`gc.pruneExpire`）：<https://git-scm.com/docs/git-gc>
- `.worktreeinclude` 约定的实现文档（CCManager）：<https://raw.githubusercontent.com/kbwo/ccmanager/main/docs/worktree-include.md>；git-worktreeinclude：<https://github.com/satococoa/git-worktreeinclude>

### 2.5 参考项目

- cmux：<https://github.com/manaflow-ai/cmux>；Warp：<https://github.com/warpdotdev/warp>；herdr：<https://github.com/herdrdev/herdr>；herdr-app：<https://github.com/herdrdev/herdr-app>；Orca：<https://github.com/stablyai/orca>，终端文档：<https://www.onorca.dev/docs/terminal>
- 每会话一个持有进程的思路（[ADR-0009](decisions/ADR-0009-pty-holder-process.md) 的参考，只读）：dtach <https://github.com/crigler/dtach>；shpool <https://github.com/shell-pool/shpool>（许可证与现状待核对）
- Warp 技术文章：<https://www.warp.dev/blog/how-warp-works>
- Rex 介绍：<https://flaviocopes.com/rex/>

### 2.6 性能数据来源

- 终端延迟实测：<https://www.lkhrs.com/blog/terminal-latency/>（2022-07-06）
- 终端空闲内存对比：<https://www.bitdoze.com/ghostty-vs-kitty/>（2026-11-30；引用较旧版本的基准）
