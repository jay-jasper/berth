# P4 头三项：编排协议、外部浏览器（含 Design Mode）、ACP 卡片流

状态：已批准（2026-12-22；按建议：K → L → M 全做；L 只支持 Chromium 系；K 的回执默认唤醒协调者）

三项互不依赖。建议的顺序是 K → L → M：先做最小、马上能用的，最大、最依赖窗口的放最后。每项照旧各自测试、opus 终审、
推送、跑 CI；窗口这一侧的代码进验收清单，实机验收往后放。

## K. 编排协议：Run / Task / Dispatch（[10](../../10-agent-cli.md) 第 157 行）

**现状**：一个 agent 编排别的 agent 只有 `berth pane new/prompt/wait/capture`。`pane prompt --wait` 把「提交、等本轮结束」
合成一次调用。缺的几样：
- 派出去的活没有编号，干完没有回执。
- 派活的 agent 要么阻塞着等，要么自己轮询。
- 派出去的活和结果都不留记录。

**做**

- daemon 记三样东西：
  - **Run**：一次编排，由一个协调者 pane 开。
  - **Task**：一件要干的活，带文字说明。
  - **Dispatch**：把一个 Task 交给一个 worker pane 的一次投递；重派就是同一个 Task 的新 Dispatch。
  - 三样都存进 SQLite，daemon 重启后还在。
- 命令行：
  - `berth task new --text T [--run R]`：开一件活，返回 task id。
  - `berth task send TASK --to PANE`：投递，返回 dispatch id。走 `Submit::WhenIdle`：等 worker 空闲再粘贴、回车；
    worker blocked 时拒绝。消息里带上两个 id，以及一句「做完运行 `berth task done …`」。
  - `berth task done DISPATCH [--result TEXT | --result-file F]`：worker 交回执。只有那个 worker pane 里的进程能交，
    靠 `BERTH_PANE_ID` 加 daemon 对进程的归属核对，和 hook 同一套校验。
  - `berth task wait [TASK…] [--any] [--timeout]`：阻塞等。
  - `berth task ls [--run R] [--json]`。
- 事件驱动唤醒：协调者不用一直等着。回执到了，daemon 按 `Submit::WhenIdle` 往协调者 pane 里送一行
  「task 3 由 pane w2 完成：<结果的第一行>」。开关是 `--notify`，默认开。
- 没交回执、worker 的这一轮却结束了：Dispatch 标成「结束了没有回执」，也唤醒协调者，让它自己决定是重派还是去看屏幕。
- 窗口：侧栏每个 pane 下面显示它手上的 Dispatch（几件活、哪件在做），不单做一页。

**不做**：自动拆任务、自动选 worker（那是协调者 agent 的事）；跨 daemon 派活。

**测试**：
- 两个假 agent（shell 脚本）扮演 worker，协调者派三件活、收回执、`wait --any`。
- 回执被别的 pane 冒充时拒绝。
- worker 结束一轮没交回执时，协调者被唤醒。
- daemon 重启后记录还在。

## L. 外部浏览器：`berth browser` 与 Design Mode（[09](../../09-ui-blocks.md) 第 5 节）

**现状**：没有。Berth 不嵌浏览器引擎（ADR-0001）。

**做**

- daemon 按需拉起一个 Chromium 系浏览器：
  - 用 Berth 专用的 profile（`data_dir/browser-profile`）。
  - 走 `--remote-debugging-pipe`，不开端口，别的程序连不上。
  - 找浏览器的顺序：配置的 `[browser] path` → Chrome → Edge → Chromium → Brave，三个平台各有常见位置。
  - 找不到时明说，不去下载。
- 给 agent 的命令（参考 cmux、agent-browser 的接口）：
  - `berth browser open URL`
  - `berth browser snapshot`：返回无障碍树，每个可操作元素带一个 ref。
  - `berth browser click REF`、`fill REF TEXT`、`press KEY`
  - `berth browser eval JS`（要批准）
  - `berth browser console`、`berth browser screenshot [--out F]`
  - 操作之后可附带一份新快照（`--snapshot`）。
- 每个 pane 一个浏览器标签页（target）：几个 agent 同时用不会互相抢页面。
- **Design Mode**：
  - 用户在 pane 的菜单里点「拾取网页元素」，浏览器进入检查模式（CDP `Overlay.setInspectMode`）。
  - 用户点中一个元素后，Berth 收齐它的 outerHTML 片段（截断到 4 KB）、computed CSS 里非默认的部分和元素截图；
    有 source map 时再附上源码位置。
  - 这些组装成一条批注，按 Review 批注的老路送给这个 pane 的 agent，送之前可以再写一句话。
- 远端 worktree：浏览器在本机，`localhost:端口` 经 `berth forward` 转过去（已有）。

**安全**：
- `eval` 和 `fill` 进密码框要批准，和 approvals 同一套。
- 专用 profile 里的登录状态只在本机；文档里说明要在里面重新登录（Chrome 136 起不许对默认 profile 开调试）。
- 浏览器跟着 daemon 走：daemon 退出，浏览器也关。

**不做**：Firefox（CDP 支持在退场，WebDriver BiDi 以后再说）；把浏览器嵌进 Berth 窗口；录制回放。

**测试**：
- CI 上的 Linux（有 Chromium）与 macOS（runner 装了 Chrome），用 headless：打开本地一个静态页、snapshot、点击、
  填表、读 console、截图。
- 找不到浏览器时报错清楚。
- Design Mode 的组装：喂一个固定的 CDP 节点回复，拼出的批注逐字段对。
- Windows 上 pipe 的传法不一样（要传句柄）：先在 CI 上验证；不行就先只支持 macOS、Linux，Windows 标「未做」。

## M. ACP 卡片流（[03](../../03-daemon.md) 第 7 节、[09](../../09-ui-blocks.md) 第 4 节）

**现状**：agent 都当终端程序跑。

**做**

- daemon 的 ACP 桥：
  - 每个会话一个 agent 子进程，stdin/stdout 上跑 JSON-RPC。
  - 实现 `initialize`、`session/new`、`session/prompt`、`session/cancel`、`session/request_permission`，
    支持的话再接 `session/load`。
  - `fs/read_text_file` 与 `fs/write_text_file` 只许读写 worktree 里面：规范化路径后检查前缀，越界的拒绝。
  - `terminal/*` 开成普通的可见 pane。
- 先接一个确认支持 ACP 的 agent。用哪个，开工时查它的最新文档再定；要求能用 `--acp` 之类的参数直接起，不需要额外装桥接包。
- 窗口：
  - 新的 pane 种类「Chat」，用 nsh List 显示卡片：消息、思考（默认折叠）、工具调用（状态加输出）、计划、权限请求（批准 / 拒绝按钮）。
  - 底部一个输入框。
  - 权限请求时 pane 的状态是 blocked，和终端 agent 一样进收件箱。
- 「在终端里继续」：agent 支持 `session/load` 时，结束 ACP 进程，用 resume 起它的命令行版本；反过来也一样。
  不支持的不显示这两个按钮。
- `berth chat send PANE --text T` 给编排用（K 的投递也能投到 Chat pane）。

**不做**：同时支持多家 agent 的 ACP 差异表；`elicitation/create`；卡片里的富文本编辑。

**测试**：
- 一个假的 ACP agent（测试里的小程序，回固定的 JSON-RPC）走完一轮：会话、提示、流式更新、工具调用、权限请求批准与拒绝、
  `fs/*` 越界拒绝、`terminal/create` 开出 pane。
- 窗口这一侧只能单测模型层（卡片列表怎么随更新变）；画面进验收清单。

## 要你定的

1. **顺序和范围**：建议 K → L → M 全做。M 最大，窗口这一侧没法在本机实测（不开窗口），要不要先只做 K、L，M 等实机验收开始以后再做？
2. **L 的浏览器**：只支持 Chromium 系，可以吗？
3. **K 的唤醒**：回执到了就往协调者的输入里送一行（默认开），可以吗？还是只在 `task wait` 里返回，不主动打扰？
