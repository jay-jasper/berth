# 09 界面块：Terminal、Code Review、Agent Chat、预览

状态：设计。界面由两类东西组成：**自研画布**（终端与 diff 正文，wgpu）和 **nsh 控件**（其余全部）。分工原则见 [06](06-shell-nsh.md) 与 [07](07-input-ime-a11y.md)：真正的文本编辑一律交给 nsh 的 Input，画布只保留终端必须的部分。

## 1. 窗口结构

```mermaid
flowchart LR
  subgraph W["窗口（nsh）"]
    SB["侧栏<br/>按仓库分组的 worktree + 状态环 + 未读<br/>（nsh List）"]
    IB["收件箱 / Feed 面板<br/>（nsh List 卡片）"]
    subgraph SP["分屏树（nsh View + flex + 拖拽手柄）"]
      T1["Terminal 块<br/>（自研画布）"]
      T2["Terminal 块"]
      CR["Code Review 块<br/>文件树/评论：nsh；diff 正文：自研画布"]
      CH["Agent Chat 块<br/>（nsh List 卡片）"]
    end
  end
  SB --- SP
  SP --- IB
```

- **分屏树**：nsh 的 `SplitView` 只是 2–3 栏导航栈，不是可任意嵌套、拖拽的二叉分屏树（已确认），所以分屏树自己用 nsh 的 View + flex + 拖拽手柄实现，状态由 daemon 下发（`LayoutTree`，设计）。v1 一棵分屏树只属于一个 daemon（[08](08-protocol-transport.md) 第 4.2 节）。拖动手柄时比例按易失状态更新，松手时提交一次持久状态（[ADR-0008](decisions/ADR-0008-state-layers.md)）。
- 侧栏汇总所有已连接 daemon（本机与远端）的 worktree，按仓库分组、可嵌套，每个 worktree 一行：所属 daemon、分支与 ahead/behind、PR 状态（[04](04-git-engine.md) 第 3.6 节）、监听端口（[03](03-daemon.md) 第 5.4 节）、工作区状态与备注（[04](04-git-engine.md) 第 2 节）、agent 自报的元数据（`berth meta`，[10](10-agent-cli.md)）、聚合状态环（状态取自哪个来源也要可见，见 [15](15-agent-signals.md)）、未读点与最新一条消息（[16](16-attention.md)）。参考 cmux、Orca、herdr 的侧栏（已确认）。
  - **S3c 的实际做法**（2026-12-14，[规格](superpowers/specs/2026-12-14-s3c-worktree-design.md)）：侧栏三级——仓库标题（「+ worktree」「移除」）→ worktree 行（`分支 · 状态 — 备注`，「+ pane」「状态」「删除」；新建的进度或错误、「重试」；等批准的仓库命令挂一张卡片：「批准并运行」只批准卡片上那几条、「不运行」结束新建）→ 它的 pane 行；不属于任何 worktree 的 pane 在「其他」组；一个仓库都没有时还是一列 pane。底部「添加仓库…」。添加仓库、新建 worktree、工作区状态、删除确认用同一个表单弹层；删除确认先向 daemon 问一遍会丢什么（未提交的文件、改过的本地文件、要关的 pane、archive 命令、分支是否已合并）再给出对应的按钮。逻辑在 `berth-ui-model` 的 `wtree`（树）与 `wtui`（弹层与请求），请求以窗口身份走一条短连接；ahead/behind、PR 状态、端口、嵌套、远端 daemon 还没有。
- 收件箱面板与 Feed 卡片见 [16](16-attention.md)：Feed 卡片同时出现在侧栏顶部和系统通知上，可以不切换 pane 就批准权限、审批计划、回答提问。
- 侧栏、Review、评论、设置的状态与交互逻辑在 `berth-ui-model` 里，nsh 只做薄视图（[06](06-shell-nsh.md) 第 5 节）。

```rust
pub enum LayoutTree {
    Leaf { slot: SlotId, content: BlockRef },
    Split { dir: SplitDir, ratio: f32, a: Box<LayoutTree>, b: Box<LayoutTree> },
}
pub enum BlockRef { Terminal(PaneId), Review(WorktreeId), Chat(ChatId), Preview(PreviewId) }
```

## 2. Terminal 块

- 内容：一个自研画布（wgpu）+ 平台宿主视图；输入、IME、剪贴板、无障碍按 [07](07-input-ime-a11y.md)。
- 边缘装饰（nsh 控件，位于画布之外，避免 Windows airspace 问题）：标题栏（标题、cwd、状态图标）、右上角动作按钮；覆盖在画布上方的东西（搜索框、命令面板）用独立 popup 窗口（Windows）或同层叠放（macOS、Linux），见 [06](06-shell-nsh.md) 第 7 节。
- **命令块**（依赖 OSC 133，决定见 [ADR-0015](decisions/ADR-0015-command-blocks-row-marks.md)；参考 Warp Block 的交互，不照搬其每命令一网格）：
  - 上一条/下一条命令跳转；复制某条命令、输出或两者；重跑；
  - 退出码非 0 的命令在左侧标红；书签（没有滚动条，不画位置标记）；
  - sticky command header：长输出滚动时把命令行固定在 pane 顶部，点击跳回开头；
  - 限定在一条命令内查找；正则过滤视图（不删行、可反选、可带上下文行）；
  - 「交给 agent」：把某条命令和它的输出作为输入发给同 worktree 的 agent（第 3.2 节）。
  - 阶段：跳转、复制、失败标红在 P2；其余在 P3。
- 状态环：来自 `PaneStatus`；`blocked` 时标题栏显示原因（`kind` + `msg`）并可以一键聚焦；未读时边框显示提示环（[16](16-attention.md)）。
- 搜索：在 term-core 里搜（含滚动历史，冷页按需解压）；高亮由渲染器画。
- **Compose 框**（P2；参考 Warp 叠加在 CLI agent 上方的 Rich input 与 Rex 的 Compose，已确认）：在 agent pane 底部叠加一个原生多行输入框（nsh Input），支持 `@` 引用 worktree 内的文件、粘贴或拖入图片（保存到临时目录后插入路径）、发送历史；发送时走原子提交（`Submit::Enter`，[08](08-protocol-transport.md) 第 3.2 节）。用快捷键呼出与收起，终端本身的输入不受影响。Windows 上它在画布上方，按 [06](06-shell-nsh.md) 第 7 节用独立 popup 窗口实现以避开 airspace。
  - **贴图、拖文件（2026-12-21）**：图片（按内容认 PNG、JPEG、GIF、WebP，单张最多 10 MiB）经 `PutFile` 存进 daemon 那台机器的
    数据目录 `attached/`（0700 / 0600，名字由 daemon 起，一周后删掉），光标处放占位 `[图片 1]`，
    发送时才换成路径（传完之前不能发；不重建输入框，所以不打断输入法）；框里列着、可以去掉。
    不是图片的：本机窗口插入原路径，远端窗口提示用 `berth cp`。
  - **落地（S5d 计划 2）**：`Cmd+Shift+E`（别的平台 `Ctrl+Shift+E`）打开，贴着窗口底边。`Cmd+回车` 发送、回车换行；草稿与最近 50 条发过的按 pane 记在
    窗口内存里；`@` 补全 pane 当前目录底下的文件，插入 `@路径`。agent 正在干活时照发（Claude Code 会排队，Codex 插进当前这一轮）；前台是 shell、没检测到
    agent、没开括号粘贴、agent 正等用户回答时不发，原因写在框里。
- **给 pane 起名字（2026-12-20）**：`Cmd+Shift+L`（别的平台 `Ctrl+Shift+L`）弹出输入框，预填现在起的名字，空着提交就清掉（[16](16-attention.md) 第 5 节）。
- **过滤、正则查找、书签（2026-12-21，[规格](superpowers/specs/2026-12-21-filter-bookmarks-design.md)）**：按行做，不靠命令边界，agent 的 pane 里也能用。
  列表是界面模型拼出来的一屏，看得见的那几行用 `HistoryFetch.only` 去要；书签记在内核的行标记上，跟着滚动与重排走，整份随帧发给窗口。
  不存盘。没有反选、上下文行、滚动条。
- **分屏（2026-12-21，[规格](superpowers/specs/2026-12-21-split-view-design.md)）**：每一栏是 `berth-ui-model` 里的一个「窗口」，哪几栏在哪个系统窗口由
  `berth-app` 的 `splits` 管；同方向连续分的在同一层。快捷键见 README。没有焦点的栏压暗；侧栏里别的栏的 pane 用浅一档的底色。
  布局整份存在 daemon（`SaveLayout`），窗口程序启动后第一次连上时恢复；系统窗口的位置与大小不存。还没有：拖动换位置、放大一栏、tab、diff 放进分栏。
- **交给 agent（S6a）**：`Cmd+Shift+A`（别的平台 `Ctrl+Shift+A`）把当前这条命令（没跳过就是最近跑完的）的命令行、退出码、输出的最后 200 行（最多 16 KiB）
  放进同一 worktree（没有 worktree 时同一目录）里最近看过的那个 agent 的 Compose 框，加在草稿后面，并切到那个 pane；不自动发。交出去之前把像密钥、
  口令、私钥块的内容换成「«已隐去»」，状态行写明隐去了几处：这是减少意外，不是保证。
- **顶上那条（S6a）**：翻看历史、画面第一行落在某条命令的输出里时，第一行写着那条命令（失败的带 `✕ 退出码`），点它跳回命令开头。
- **Undo Close**：关闭 pane 后有一段时间可以撤销（[03](03-daemon.md) 第 4.2 节）。

## 3. Code Review 块

目标：看上一轮期间工作区改了什么、批注、回传、回滚单个 hunk。UI 文案用「本轮期间工作区的变化」，不说「agent 改了什么」（归属的限制见 [04](04-git-engine.md) 第 3.3 节）；与其他回合重叠时显示标注。P1 交付（[12](12-roadmap.md)）。

| 区域 | 实现 | 说明 |
|---|---|---|
| 文件树 | nsh List | 状态（M/A/D/R）、未捕获文件提示（[04](04-git-engine.md) 第 3.2 节） |
| diff 正文 | 自研画布，复用终端的网格渲染器与字形图集 | 一个 diff 动辄上万行，每行一个系统文本视图开销大、跨行选区难处理；行级批注锚点和 hunk 高亮在网格坐标里最好算；渲染器只写一套（设计） |
| 评论卡片、批注输入框 | nsh List + Input | 文本编辑交给系统控件 |
| 语法高亮 | tree-sitter，后台线程，结果作为样式区间喂给网格 | tree-sitter 是解析库，不是终端/UI 库，可用（设计；语法库的体积与许可证逐个核对，待验证） |

diff 数据来自 daemon 的 `DiffSet`（[04](04-git-engine.md) 第 3.4 节），客户端按需拉取 hunk 内容。视图模式：统一、并排（宽窗口）。**审查基准**可切换：本轮（默认）、从某一轮起、未提交改动、相对 main 或任意分支（`DiffBase`，[04](04-git-engine.md) 第 3.4 节；参考 Warp）。gutter 可显示每一行是哪一轮写的（AI attribution，P3，[04](04-git-engine.md) 第 3.5 节；参考 Orca）。hunk 级操作：回滚、复制、把 hunk 作为输入交给 agent。

### 3.1 批注与回传 agent

> **S3b 的实际做法**（2026-12-11，[规格](superpowers/specs/2026-12-11-s3b-review-design.md)）：diff 正文先用 nsh 的文字行画（单文件 2000 行上限），不做自研画布、并排、语法高亮；数据与批注逻辑与画法无关，之后可换。批注按工作区存在 daemon 的 `data_dir/review/<repo-id>-<tree-key>.json`（0600），代码片段取自批注针对的那一端（已结束回合取结束快照）。发送只给检测到 agent、且程序开了括号粘贴的 pane：agent 等批准 / 等回答时拒绝；在跑时排队（投递时才组装内容，10 分钟、pane 退出或取消时作废）；空闲 / 完成 / 出错时立即以括号粘贴写入、另一次写入回车。回滚按块（只限普通文本文件的新增 / 修改 / 删除），agent 在跑时拒绝，`git apply -R --check` 不过就不动文件；最近一次回滚可撤销（回滚后文件没再变过才行）。回滚与撤销的事实并入下一批回传。命令行：`berth review annotate | ls | edit | rm | resolve | send [--cancel] | revert | undo`。窗口：侧栏 pane 行的「审」打开一个没有画布的审查窗口（同一个 pane 只开一个），左栏改动文件、右栏选中文件的 diff；点增行或上下文行写单行批注，文件标题上写整个文件的批注；不在当前 diff 可见行里的批注列在文件末尾「其他批注」。窗口的请求走一条短连接（与命令行相同），批注变化（`ReviewChanged`）与重连时重新拉取；逻辑在 `berth-ui-model::review`，nsh 只画。

参考 Orca Annotate AI Diff 与 Warp Interactive Code Review（已确认），不引入代码。

```rust
pub struct Annotation {
    pub id: AnnotationId,
    pub wt: WorktreeId,
    pub path: PathBuf,
    pub scope: AnnotationScope,         // Line(u32) / Lines(u32, u32) / File
    pub side: DiffSide,                 // v1 只支持修改后的一侧（New）
    pub text: String,                   // 用户批注（Markdown）
    pub snippet: String,                // 被批注的代码，自动附带
    pub base: DiffBase,                 // 批注时的审查基准
    pub state: AnnotationState,         // Draft / Sent { at } / Resolved
}
```

- **批次语义**：批注先存为草稿，攒够一批后点「发送给 agent」一次性发出，避免 agent 来回摇摆；已发送的批注保留在 diff 上供复核修复，可标记 Resolved 折叠；未 Resolved 的批注在下一次发送时自动带上。发送后再编辑会清除「已发送」标记。
- **回传格式**（确定性的纯文本，字段名与 Orca 兼容，降低 agent 的学习成本）：

  ```text
  以下是对本轮改动的审查意见，请逐条处理：

  File: src/auth/login.rs
  Lines: 42-57
  Code:
      <被批注的代码片段>
  User comment: "这里没有处理 token 过期的情况"

  File: src/auth/mod.rs
  Scope: file
  User comment: "把 login 相关的类型移到单独的模块"
  ```

- **投递**：终端 agent 走原子提交 `Submit::WhenIdle`（先等 agent 进入 idle/done，再粘贴并回车；agent 处于 blocked 时拒绝并提示，[08](08-protocol-transport.md) 第 3.2 节）；ACP 会话作为一次 `session/prompt`（[03](03-daemon.md) 第 7 节）。也可以选「只放进输入框，不提交」。
- 回滚 hunk 后附带一句「用户回滚了 path:L–L」（[04](04-git-engine.md) 第 5 节），并入下一批。

### 3.2 把失败变成 agent 输入（P3）

参考 Orca 的 Fix broken checks、Fix with AI、Resolve with AI 与 Warp 的「把失败命令的输出附给 agent」（已确认）。以下来源都能一键生成一段输入，经同样的原子提交交给同一 worktree 的 agent：

| 来源 | 内容 |
|---|---|
| 失败的命令块（退出码非 0） | 命令、退出码、输出尾部（经脱敏，长度有上限） |
| pre-commit / git hook 失败 | hook 名称与输出 |
| PR 上失败的 check | check 名称、链接、可取到的日志摘要（[04](04-git-engine.md) 第 3.6 节） |
| 合并冲突 | 冲突文件列表与冲突块 |

生成的文本先在 Compose 框里显示，用户可以编辑后再发。

## 4. Agent Chat 块

**2026-12-22 做了**（P4 M，规格 `docs/superpowers/specs/2026-12-22-p4-orchestration-browser-acp-design.md`），与下面的设计的出入：

- **不是 nsh List 的卡片，而是画在 pane 里的一份记录**：daemon 给 Chat pane 一个虚拟终端，把卡片按顺序画进去
  （你说的话蓝色、agent 的话、想法灰色斜体、工具调用黄色 ⏺ 加状态、计划、权限请求红色 ?、Berth 的话灰色），
  最下面两行是提示与输入框（Enter 发送、Ctrl-C 取消这一轮、等批准时 y 允许 / a 总是允许 / n 拒绝）。这样 Chat pane
  就是普通的 pane：分栏、Compose 框、侧栏状态、收件箱、`berth pane capture` 都照常（`berth attach` 不行：它没有持有进程）。卡片本身也存着，`berth chat read --json` 取得到，
  以后要做 List 视图直接用它。agent 给的文字去掉控制字符再画（不让它往终端里注入转义）。
- 默认起 `gemini --acp`（Gemini CLI 原生支持 ACP），`config.toml` 的 `[chat] agent` 可以换（Claude Code、Codex 要另装适配包）。
- 「在终端里继续」（`session/load` 交接）没有做；`elicitation/create` 没有做。

原来的设计：

- 数据源：ACP 桥（[03](03-daemon.md) 第 7 节）；每条 `session/update` 变成一张卡片：消息块（agent、用户、思考）、工具调用（带状态与输出）、计划、可用命令、模式变化。
- 权限请求（`session/request_permission`）渲染成批准/拒绝按钮；同时 pane 状态置 `blocked(kind=permission)`。
- 渲染：nsh List（虚拟化，单元格复用，已确认其 List 支持）。长输出卡片内的代码块用自研画布的只读实例（避免大量文本控件，设计）。
- 与终端互切：不是同一个流的两种视图，而是按 session id 在 ACP 进程与 CLI 进程间交接（[03](03-daemon.md)），前提是 agent 支持 `session/load`（待逐个验证）。
- 阶段：P4（[12](12-roadmap.md)）。首版 agent 都当终端程序跑。

## 5. 预览块（CDP 方案）

**2026-12-22 做了**（P4 L，规格 `docs/superpowers/specs/2026-12-22-p4-orchestration-browser-acp-design.md`），与下面的设计的出入：

- 只认 Chromium 系（Chrome、Edge、Chromium、Brave），按这个顺序找，`config.toml` 的 `[browser] path` 可以指定。走
  `--remote-debugging-pipe`（POSIX 上 fd 3 读、fd 4 写，每条 JSON 以 NUL 结尾），专用 profile 在 `data_dir/browser-profile`。
  Windows 要用 `--remote-debugging-io-pipes` 传句柄，还没做：在 Windows 上报「不支持」。
- daemon 被强行结束时浏览器不一定跟着退；下次拉起前看 profile 的 `SingletonLock`（「主机名-pid」）：主机名是这台、
  那个进程的命令行里有我们的 `--user-data-dir` 才结束它，否则只删掉留下的锁文件。
  daemon 正常停下时关浏览器；pane 关了关它的标签页。
- 每个 pane 一个标签页。快照是无障碍树（`Accessibility.getFullAXTree`），能操作的元素带 `ref=eN`，N 是元素的 backendNodeId；
  点击是真的鼠标事件（滚到看得见、取盒模型中心），填写先清空再 `Input.insertText`。
- `eval` 与往密码框里打字要批准：开一个 Feed 请求（窗口里是卡片，终端里 `berth feed answer`），答了才做。
  - 看的是打字那一刻焦点在哪里（往下进 shadow root 与同源 iframe；进不去的跨源 iframe 也算要批准），`fill` 与打出字来的 `press` 都看。
  - 卡片上给整段脚本，太长时写明总长度、给开头与结尾。
  - 发请求的 pane 不能自己批准（`--pane` 指的是别的 pane 时也一样）。
  - 卡片只在 pane 关了、CLI 断了、超时时收掉（算没批准）；点进 pane、attach 这些收 hook 卡片的时机不收它。
- Design Mode：侧栏在 pane 下面写着它的标签页的地址，旁边一个「拾取」。点了进检查模式，用户在浏览器里点一个元素，
  组装成批注（地址、HTML 片段（截到 4096 字）、布局与外观相关、不是默认值的样式、元素截图的路径）放进这个 pane 的 Compose 框，
  用户补一句再发。source map 的源码位置没有做。

原来的设计：

约束：Berth 自己的界面不含 Web 栈（[ADR-0001](decisions/ADR-0001-no-web-stack.md)），所以预览**不嵌入浏览器引擎**，而是控制一个外部浏览器进程。

```mermaid
sequenceDiagram
  participant U as 用户
  participant B as Berth（客户端/daemon）
  participant C as 外部 Chromium 系浏览器（独立 profile）
  U->>B: 打开预览 http://localhost:5173
  B->>C: 启动：--user-data-dir=<Berth 专用目录> --remote-debugging-pipe（或端口）
  B->>C: CDP：Page.navigate
  U->>B: 点「拾取元素」
  B->>C: CDP：Overlay.setInspectMode / DOM.getNodeForLocation
  C-->>B: 节点信息（selector、outerHTML 片段、box model）
  B->>B: 组装成批注（含截图 Page.captureScreenshot）→ 回传 agent（3.1）
```

要点：

- **不能直接连用户日常的 Chrome/Arc**：Chrome 136 起不允许对默认用户目录开启 `--remote-debugging-port`（已确认），必须另开一个 profile，用户要在里面重新登录。所以 Berth 用专用 profile，文档要向用户明说。
- 浏览器可执行文件的发现按平台：macOS 的 `.app` 路径、Windows 注册表与常见安装目录、Linux 的 `$PATH` 与常见包名（具体清单待写）。
- CDP 能力：导航、截图、DOM 拾取、控制台与网络日志回传；传输用 `--remote-debugging-pipe` 比开端口更安全（可行性与各浏览器支持待验证）。
- 给 agent 用的浏览器命令（P4，参考 cmux 移植自 agent-browser 的 API，已确认）：`berth browser open/snapshot/click/fill/eval/console`；`snapshot` 返回带 ref 的无障碍树，后续操作用 ref 指定元素，操作后可附带一份新快照。
- Design Mode（P4，参考 Orca，已确认）：用户在外部浏览器里点选元素，Berth 把 HTML 片段、computed CSS、截图（有 source map 时附源码位置）组装成批注，走第 3.1 节的回传。
- 远端 worktree 的预览：浏览器在本机，localhost 经连接转发到远端（[03](03-daemon.md) 第 5.4 节）。
- 预览窗口是浏览器自己的窗口，Berth 不嵌入它；Berth 里只放控制条和结果。若将来要嵌入网页（nsh 在各平台有 WebView：Windows 的 WebView2 等，已确认），需要新的 ADR 推翻 ADR-0001，不在本设计范围。
