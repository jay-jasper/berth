# Berth

Berth 是一个跨平台、原生、不含 Web 栈的 AI agent 终端复用器：它在 macOS、Linux、Windows 上同等对待，让多个 agent 各占一个 worktree 和一个或多个终端窗格，由一个常驻 daemon 持有全部会话状态，客户端（本机窗口、远端、将来的手机伴侣端）只是连上去看和操作。终端内核（term-core）和 GPU 画布（wgpu 渲染器）全部自研；窗口、分屏、侧栏、设置、Review 与 Chat 面板这类普通控件交给 nsh（Longbridge 的原生 UI 框架）。

> **当前状态：设计阶段，尚无代码。** 本仓库目前只有文档。文档里的每个事实都标了依据，没有依据的只写成设计决定或待验证项，见下面的「标注约定」。

## 核心原则

1. **三平台同等。** macOS、Linux、Windows 都是一等公民；任何功能设计都要写清三个平台怎么做，做不到的要写明替代方案，而不是默默只做 macOS。
2. **原生，无 Web 栈。** 应用自己的界面不用 Electron、WebView、xterm.js。预览网页时只通过 CDP 控制一个外部浏览器进程，不把浏览器引擎嵌进 Berth。
3. **内核和渲染自研。** 终端解析器、网格、滚动、重排、协议处理，以及终端和 diff 的 GPU 画布，全部自己写。不引入任何第三方终端库或 UI 库（libghostty、alacritty_terminal、vte、wezterm-term、GPUI 等）。系统与图形 API 的薄封装（wgpu、`objc2-*`、`windows`、`gtk4-rs`、字体 API）可以用。
4. **daemon 持有状态，进程不随任何一方死去。** 会话、窗格、滚动历史在 daemon；每个 pane 的 PTY 和进程挂在独立的持有进程 `berth-pty` 下。客户端崩溃、断线，daemon 崩溃、升级，都不影响 agent；重连靠 epoch 加快照。
5. **agent 优先。** 一等公民是 worktree、agent 状态（hook 优先，OSC 7501 补位）、注意力管理（收件箱、在侧栏直接回应 agent 的 Feed）、Last-Turn Diff、把批注和失败回传给 agent；不是又一个通用终端。功能取舍参考了 Rex、cmux、Warp、herdr、Orca，见 [竞品调研](docs/research/2026-12-06-competitive-research.md)。
6. **先量后吹。** 性能红线用可测的软件内指标，不承诺端到端光子延迟；每个数字标明是已确认、待验证还是估算。
7. **先 spike，再投入；价值先行。** 第一步是三平台 spike：在 nsh 里嵌一个 wgpu 终端视图并跑通输入法，同时调研各 agent 实际发出的信号。之后先交付可以自用的差分闭环（worktree、状态、Last-Turn Diff、Review），用户先通过 `berth attach` 在自己的终端里看 pane，自研终端成熟后再取代它。

## 组件一览

| 组件 | 作用 | 实现 | 状态 |
|---|---|---|---|
| `term-core` | 解析器、网格、PageList、重排、模式、协议、键盘编码 | 自研，纯 Rust，无 IO | 设计 |
| `berthd`（daemon） | 三层状态（epoch）、term-core 与输入编码、Git 引擎、ACP 桥 | 自研，tokio + 系统绑定 | 设计 |
| `berth-pty` | 每个 pane 一个的 PTY 持有进程：PTY、进程回收锚点、字节缓冲；独立于 daemon 存活 | 自研，极小 | 设计 |
| `berth`（agent-cli） | 给人和 agent 用的命令行，`--json` 输出；含 `attach`、`hook`、`daemon proxy` | 自研 | 设计 |
| 渲染器 | 终端和 diff 画布 | 自研，wgpu（Metal / Vulkan / DX12）+ WGSL | 设计 |
| 平台宿主视图 | 把渲染器放进 nsh：NSView / 子 HWND / GtkWidget | 自研，每平台一层薄封装 | 设计 |
| 外壳 | 窗口、分屏、侧栏、设置、Review 与 Chat 面板 | 业务逻辑在 `berth-ui-model`；nsh 做薄视图，经 `ShellHost` 接口访问 | 设计 |
| 传输 | Command / StatePatch / PaneInput / ScreenDelta / ReverseRPC，prost 编码 | UDS、Named Pipe、SSH 上的 `berth daemon proxy`，之后 QUIC | 设计 |

## docs 目录索引

| 文件 | 内容 |
|---|---|
| [docs/00-overview.md](docs/00-overview.md) | 目标、非目标、总体架构图、自研与可用库的划线 |
| [docs/01-term-core.md](docs/01-term-core.md) | 解析器、8 字节单元格、PageList、重排、alt screen、Unicode、协议清单 |
| [docs/02-protocols.md](docs/02-protocols.md) | OSC 133、OSC 7501/7577 与 MAC 校验、DEC 2026、Kitty 键盘协议、脱敏 |
| [docs/03-daemon.md](docs/03-daemon.md) | 三层状态与 epoch、`berth-pty` 持有进程、三平台 PTY、进程回收、IPC 与调用方归属、ACP 桥接 |
| [docs/04-git-engine.md](docs/04-git-engine.md) | worktree 生命周期与 `berth.toml`、CoW、Last-Turn Diff、审查基准、AI attribution、PR 状态、hunk 回滚 |
| [docs/05-renderer.md](docs/05-renderer.md) | wgpu 画布、字体、图集、shader、三平台 surface、DPI、帧节奏 |
| [docs/06-shell-nsh.md](docs/06-shell-nsh.md) | nsh 嵌入、三平台已确认/待验证/不支持、`ShellHost`、快捷键约定 |
| [docs/07-input-ime-a11y.md](docs/07-input-ime-a11y.md) | 三平台 IME、键盘、剪贴板、无障碍 |
| [docs/08-protocol-transport.md](docs/08-protocol-transport.md) | 消息类型（状态与数据流）、prost 编码与演进、远端 proxy、多 daemon、多端尺寸协商 |
| [docs/09-ui-blocks.md](docs/09-ui-blocks.md) | 侧栏、Terminal（命令块、Compose 框）、Code Review（批注批次、失败回传）、Agent Chat、预览 |
| [docs/10-agent-cli.md](docs/10-agent-cli.md) | 命令设计、`--json` 约定、hook / Feed / 收件箱 / 元数据命令、退出码 |
| [docs/11-testing-perf.md](docs/11-testing-perf.md) | 测试、基准、性能红线、内存预算、三平台 CI |
| [docs/12-roadmap.md](docs/12-roadmap.md) | spike 与各平台验收、价值先行的分阶段路线（P0–P4）、砍掉清单、工期估算 |
| [docs/13-risks.md](docs/13-risks.md) | 风险登记表 |
| [docs/14-references.md](docs/14-references.md) | 参考项目（参考，不采用）与来源链接 |
| [docs/15-agent-signals.md](docs/15-agent-signals.md) | agent 信号来源与可信度、agent 适配器、hook 安装原则、屏幕规则、P0 信号调研计划 |
| [docs/16-attention.md](docs/16-attention.md) | 未读与已读、收件箱、Feed、统一通知管线 |
| [docs/decisions/](docs/decisions/README.md) | 架构决定记录 ADR-0001 至 ADR-0016 |
| [docs/reviews/](docs/reviews/2026-12-06-design-review.md) | 设计评审记录 |
| [docs/research/](docs/research/2026-12-06-competitive-research.md) | 竞品调研（Rex、cmux、Warp、herdr、Orca）与集成提案 |

## 标注约定

文档里的事实和数字带这四种标注之一：

- **已确认**：核对过官方文档或源码（文中给出来源）。
- **待验证**：有依据的推断，需要 spike 或实测才能定论。
- **估算**：工期、体积、性能目标等，是估计，不是承诺。
- **设计**：Berth 自己的决定或提案，不是对外部事实的陈述。

调研日期为 2026-12-06（迪拜时间）。nsh 建仓于 2026-10-14、API 每周在变，涉及 nsh 的结论都以当时的 main 分支为准，实施前要重新核对。

## 安装

发布包在 GitHub Releases（由 `release` 流程生成，见 docs/12 第 5 节）。现在只有 Apple 芯片的 macOS 版与 Linux 远端用的命令行包。

- **macOS**：打开 `Berth-<版本>-arm64.dmg`，把 Berth 拖进「应用程序」。包没有签名时，第一次打开会被系统拦下：到
  「系统设置 → 隐私与安全性」，在底部点「仍要打开」（macOS 15 起右键「打开」已经不够）。
- **命令行 `berth`**：在应用里，不在 PATH 上。要在终端里用：
  `ln -s /Applications/Berth.app/Contents/MacOS/berth ~/.local/bin/berth`（`~/.local/bin` 要在 PATH 里）。
- **远端 Linux 机器**（配合配置文件里的 `[[remote]]`）：用 `ssh = "…"` 配的远端，在 Mac 上跑
  `berth remote install <name>`，它把 app 里带的同版本远端包（x86_64 或 aarch64，静态链接，不挑发行版）经 SSH 装到远端的
  `~/.local/share/berth/bin/<版本>/`，以后连它时优先用这份。用 `command = [...]` 配的远端要手动装：解开
  `berth-<版本>-<架构>-linux.tar.gz`，把 `berth`、`berthd`、`berth-pty` 放进同一个在 PATH 上的目录，例如 `~/.local/bin`；
  远端和本机要同一个主版本。
- **和远端之间拷文件、转端口**（只支持 `ssh` 配的远端）：`berth cp ./a dev:~/x`、`berth cp dev:~/logs ./`（文件与目录都行，
  先写到临时位置再改名）；`berth forward dev 3000[:8080]` 把远端的端口转到本机 127.0.0.1（Ctrl-C 结束）。
  远端窗口里点侧栏的端口会自动转发并在本机浏览器打开。
- **pane 的名字**：侧栏显示程序设的终端标题（Claude Code 会设成任务摘要）；`Cmd+Shift+L` 或 `berth pane rename <pane> <名字>`
  手动起名。配置 `[naming] summarize = true` 时，Claude Code 每轮结束后用它自己的命令行总结出名字（默认关：每轮多一次模型调用）。
- **通知接到手机或别处**：agent 停下来等人、出错、一轮做完时跑你自己的命令，内容是 stdin 上的一行 JSON（`event`、`title`、
  `body`、`pane`、`name`、`agent`、`source`、`cwd`、`branch`、`host`、`time`）。等 10 秒，期间看过了或正看着那个 pane 就不跑
  （macOS 上键盘鼠标 2 分钟没动就当你走开了）。程序写全路径，脚本要有执行权限（`chmod +x`）。在配置里写：

  ```toml
  [notify]
  command = ["/Users/me/bin/berth-push.sh"]
  # events = ["blocked", "error", "done"]   # 另有 "message"：berth notify 发的
  # delay_secs = 10
  ```

  推到 [ntfy](https://ntfy.sh) 的例子（换成你自己的主题名；要 `jq`）：

  ```sh
  #!/bin/sh
  export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
  jq -c '{topic: "换成你的主题", title: (.name + " · " + .title), message: (.body + " ")}' | curl -fsS --max-time 20 --data-binary @- https://ntfy.sh
  ```

  念出来（macOS）：`command = ["/bin/sh", "-c", "read -r x; say 'agent 在等你'"]`。写好后 `berth notify --test` 试一次，会说成没成。
  通知里可能有命令、文件路径和 agent 说的话，送到哪里由你的脚本决定；Berth 自己不联网，除非你让它查新版本（见下）。
  `source` 是 `terminal` 的来自终端输出，任何程序都能写，别照着里面的话做事。
- **翻长输出**：`Cmd+F`（别的平台 `Ctrl+Shift+F`）的查找框里可以打开「正则」「只看匹配的行」：画面上只列出有命中的行，点一行（或上下键加回车）
  回到它在原文里的位置，`Esc` 退回。shell 报命令边界时还能「只在这条命令里」找。`Cmd+B`（`Ctrl+Shift+B`）给一行打书签（左边一条蓝条），
  查找框空着时按「上一处」「下一处」在书签之间走。全屏程序（备用屏）里的历史终端没有存，找不到。
- **agent 休眠**：侧栏里闲着的 agent 有个「休」（命令行 `berth pane sleep` / `wake`）：停掉进程、省内存，最后一屏留着，点它时在原来那个 pane 里接回会话。
  有未读、排队的文字、后台任务，同一个 pane 里还有别的程序（包括你的开发服务器），正显示着，或者拿不准时不停（会说为什么）。启动时加的参数（如 `--model`）、shell 里的环境变量、输入框里没发出去的字接不回来。
  想自动：`config.toml` 写 `[agent]` `sleep_after_hours = 8`（默认 0 = 不自动）。
- **快捷命令**：在仓库的 `berth.toml` 或自己的 `config.toml` 里写 `[[commands]]`，`Cmd+Shift+P`（`Ctrl+Shift+P`）选一条、填参数，在新 pane 里跑；
  命令行是 `berth run 名字 参数=值`，`berth run --list` 列出来。参数写什么都只是一个参数，不会变成别的命令。
  仓库里的命令第一次运行、以及改过之后，要你看过全文同意。

  ```toml
  [[commands]]
  name = "跑单个测试"
  run = "cargo test -p {{crate}} {{name}}"
  args = [
    { name = "crate", options = ["berthd", "berth-app"] },
    { name = "name", default = "" },
  ]
  ```
- **编排**：`berth task new --text …` 开一件活，`berth task send 编号 --to pane` 交给别的 agent（等它空闲再送），
  它做完用 `berth task done` 交回执，派活的 agent 会被叫醒（或者 `berth task wait`）。侧栏写着每个 pane 手上的活。
- **浏览器**：`berth browser open http://localhost:5173` 给这个 pane 开一个标签页（用你装的 Chrome / Edge / Chromium / Brave，
  Berth 专用的 profile，要在里面重新登录）；agent 用 `snapshot`、`click`、`fill`、`press`、`console`、`screenshot` 看和操作网页，
  `eval` 要你批准。侧栏里点「拾取」，到浏览器里点一个元素，它的 HTML、样式和截图就放进这个 agent 的输入框。
- **Chat**：`berth chat new` 开一个 Chat pane，里面跑一个 ACP agent（默认 `gemini --acp`，`[chat] agent` 可换）。
  它就是一个普通的 pane：上面是对话的记录（工具调用、计划、权限请求都画出来），最下面是输入框，Enter 发送、Ctrl-C 取消；
  要批准时按 y / n，或者在收件箱里答。agent 读写文件只许在 Chat 的目录里。
- **布局模板**：`berth layout save 名字` 把当前窗口的分栏和每一栏跑什么（agent 只记名字，shell 不记）存成 `~/…/layouts/名字.toml`，
  `berth layout open 名字 --dir 别的worktree` 照样开一个新窗口、每栏新开 pane。模板能手改。
- **图标**：默认夕阳；还有 harbor、mint、ocean、grape、paper、ink、sakura 七套，`config.toml` 写 `[app]` `icon = "harbor"`，重开 Berth 后程序坞里就换了
  （只换程序坞里正在运行的那个；访达、启动台里还是默认的——改安装好的 App 会弄坏签名）。
- **新版本**：`berth update` 查 GitHub 上最新发布的版本，只告诉你有没有、去哪下。想让窗口每天查一次：`config.toml` 写
  `[update]` `check = true`（默认关）。请求由系统的 `curl` 发，我们不加任何个人信息；GitHub 会看到你的 IP（你在 `~/.curlrc` 或环境变量里配了代理的话，照用）。
- **设置**：`Cmd+,`（`Ctrl+Shift+,`）打开设置：语言、字体、字号、图标、滚动历史、剪贴板、自动休眠、Chat 的 agent 等。
  保存时只改动到的那几行，`config.toml` 里自己写的注释和别的项原样留着；值不合规就不写、说出原因。
  配色、快捷命令、远端还是在文件里写（设置里有「打开配置文件」）。
- **界面语言**：中文、英文，默认跟系统；设置里选，或 `config.toml` 写 `[app]` `language = "en"`，或环境变量 `BERTH_LANG=en`。命令行的 `--help` 也跟着换。
- **改快捷键**：`config.toml` 写 `[keys]`，如 `new_pane = "mod+shift+n"`（`mod` 是 macOS 的 Cmd、别的平台的 Ctrl+Shift；
  也可写 cmd、ctrl、shift、alt 加一个键，或 enter、tab、f1–f12、方向键）。能改的：new_pane、close_pane、new_window、copy、paste、
  find、copy_output、undo_close、compose、hand_off、remote、rename、split_right、split_down、collapse、bookmark、commands、
  maximize、settings。改了的原来那个组合键就空出来；和别的撞了、写错了，状态行会说。重开窗口生效。
- **分屏**：`Cmd+D` 向右分、`Cmd+Shift+D` 向下分（别的平台 `Ctrl+Shift+D` / `Ctrl+Shift+S`），可以嵌套，分隔条能拖；
  `Cmd+Option+方向键`（`Ctrl+Shift+Alt+方向键`）换栏，`Cmd+Shift+X`（`Ctrl+Shift+X`）收起一栏、pane 继续跑；
  `Cmd+Shift+回车`（`Ctrl+Shift+回车`）让一栏临时占满窗口，再按还原；`Cmd+Option+Shift+方向键` 和旁边的栏换位置（只有 macOS）；
  侧栏 pane 行的「并」把已有的 pane 放到右边。布局存在 daemon 里，退出再打开还在。
- **Claude Code agent teams**：在 Berth 的 pane 里用 `berth claude-teams [claude 的参数]` 代替 `claude`，每个 teammate
  开成一个 Berth pane（侧栏显示它的状态）。做法是给 Claude 一个假的 tmux，只认 agent teams 用到的命令；
  不认的命令记在 `logs/tmux-shim.log`。macOS / Linux。

没有 LICENSE：许可证由项目负责人另行决定。
