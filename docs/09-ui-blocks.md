# 09 界面块：Terminal、Code Review、Agent Chat、预览

状态：设计。界面由两类东西组成：**自研画布**（终端与 diff 正文，wgpu）和 **nsh 控件**（其余全部）。分工原则见 [06](06-shell-nsh.md) 与 [07](07-input-ime-a11y.md)：真正的文本编辑一律交给 nsh 的 Input，画布只保留终端必须的部分。

## 1. 窗口结构

```mermaid
flowchart LR
  subgraph W["窗口（nsh）"]
    SB["侧栏<br/>worktree 列表 + 状态环<br/>（nsh List）"]
    subgraph SP["分屏树（nsh View + flex + 拖拽手柄）"]
      T1["Terminal 块<br/>（自研画布）"]
      T2["Terminal 块"]
      CR["Code Review 块<br/>文件树/评论：nsh；diff 正文：自研画布"]
      CH["Agent Chat 块<br/>（nsh List 卡片）"]
    end
  end
  SB --- SP
```

- **分屏树**：nsh 的 `SplitView` 只是 2–3 栏导航栈，不是可任意嵌套、拖拽的二叉分屏树（已确认），所以分屏树自己用 nsh 的 View + flex + 拖拽手柄实现，状态由 daemon 下发（`LayoutTree`，设计）。
- 侧栏每个 worktree 一行：分支、PR/端口等元数据（参考 cmux 的侧栏元数据，见 [14](14-references.md)）、聚合状态环（[02](02-protocols.md) 第 2.3 节）。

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
- 命令块导航（依赖 OSC 133，[02](02-protocols.md)）：上一条/下一条命令、复制上一条输出、重跑。
- 状态环：来自 `PaneStatus`；`blocked` 时标题栏显示原因（`kind` + `msg`）并可以一键聚焦。通知：对终端外的效果（桌面通知、声音）限速（[02](02-protocols.md)）。
- 搜索：在 term-core 里搜（含滚动历史，冷页按需解压）；高亮由渲染器画。

## 3. Code Review 块

目标：看 agent 上一轮改了什么、批注、回传、回滚单个 hunk。

| 区域 | 实现 | 说明 |
|---|---|---|
| 文件树 | nsh List | 状态（M/A/D/R）、未捕获文件提示（[04](04-git-engine.md) 第 3.2 节） |
| diff 正文 | 自研画布，复用终端的网格渲染器与字形图集 | 一个 diff 动辄上万行，每行一个系统文本视图开销大、跨行选区难处理；行级批注锚点和 hunk 高亮在网格坐标里最好算；渲染器只写一套（设计） |
| 评论卡片、批注输入框 | nsh List + Input | 文本编辑交给系统控件 |
| 语法高亮 | tree-sitter，后台线程，结果作为样式区间喂给网格 | tree-sitter 是解析库，不是终端/UI 库，可用（设计；语法库的体积与许可证逐个核对，待验证） |

diff 数据来自 daemon 的 `DiffSet`（[04](04-git-engine.md) 第 3.4 节），客户端按需拉取 hunk 内容。视图模式：统一、并排（宽窗口）、仅看某个 turn。

### 3.1 批注与回传 agent

```rust
pub struct Annotation {
    pub id: AnnotationId,
    pub wt: WorktreeId,
    pub path: PathBuf,
    pub range: LineRange,               // 新文件行号（或旧文件，标注 side）
    pub side: DiffSide,
    pub text: String,                   // 用户批注
    pub snippet: String,                // 被批注的代码，自动附带
    pub turn: TurnId,
}
```

回传（设计）：把一组 `Annotation` 渲染成一段结构化文本（文件、行范围、代码片段、批注），经 `PasteText` 送进该 worktree 的 agent pane，或在 ACP 会话里作为一次 `session/prompt`（[03](03-daemon.md) 第 7 节）。回滚 hunk 后附带一句「用户回滚了 path:L–L」（[04](04-git-engine.md) 第 5 节）。Orca 的 Annotate AI Diff 是同类做法，参考其设计（已确认存在该功能，不引入代码）。

## 4. Agent Chat 块

- 数据源：ACP 桥（[03](03-daemon.md) 第 7 节）；每条 `session/update` 变成一张卡片：消息块（agent、用户、思考）、工具调用（带状态与输出）、计划、可用命令、模式变化。
- 权限请求（`session/request_permission`）渲染成批准/拒绝按钮；同时 pane 状态置 `blocked(kind=permission)`。
- 渲染：nsh List（虚拟化，单元格复用，已确认其 List 支持）。长输出卡片内的代码块用自研画布的只读实例（避免大量文本控件，设计）。
- 与终端互切：不是同一个流的两种视图，而是按 session id 在 ACP 进程与 CLI 进程间交接（[03](03-daemon.md)），前提是 agent 支持 `session/load`（待逐个验证）。
- 阶段：P3 之后（[12](12-roadmap.md)）。首版 agent 都当终端程序跑。

## 5. 预览块（CDP 方案）

**首版不做**（[12](12-roadmap.md) 砍掉清单）。设计保留如下。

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
- 预览窗口是浏览器自己的窗口，Berth 不嵌入它；Berth 里只放控制条和结果。若将来要嵌入网页（nsh 在各平台有 WebView：Windows 的 WebView2 等，已确认），需要新的 ADR 推翻 ADR-0001，不在本设计范围。
