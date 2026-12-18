# S6d：端口与 PR 设计

- 日期：2026-12-18
- 状态：已批准（2026-12-18，第 7 节四项都按建议）
- 上游：[S6 总规格](2026-12-18-s6-mvp-design.md)；[docs/03](../../03-daemon.md) 第 5.4 节（端口）；[docs/04](../../04-git-engine.md) 第 3.6 节（PR）。

## 1. 现状（2026-12-18 核对代码）

- 不知道 pane 里的程序开了哪些端口。`npm run dev` 起来以后，要自己从输出里找 `http://localhost:5173`，再去浏览器里敲。
- 已有的零件：
  - `berthd/src/procs.rs`：三个平台都能查父进程 pid，`owner_pane` 沿父进程链把一个 pid 归到 pane（S2 用来认 hook 的调用方）。
  - 窗口能打开链接：`app.rs` 的 `open_link` 走 `links::judge`（只直接打开安全的 `http(s)`，其余先问）。
  - 侧栏按 worktree 分组，知道每个 worktree 的路径与分支。
- 不知道 worktree 的分支有没有 PR、check 过没过：要切到浏览器或敲 `gh pr status`。

## 2. 目标

1. 侧栏每个 pane 下面列出它里面的程序正在监听的 TCP 端口（`:5173`），点一下用默认浏览器打开 `http://localhost:5173`。
2. `berth open <url>`：pane 里的程序要开浏览器时，交给 Berth 开（pane 里设好 `BROWSER=berth open`）。
3. 侧栏每个 worktree 显示它的分支对应的 PR：编号、状态（草稿 / 打开 / 合并 / 关闭）、check 汇总（通过 / 失败 / 进行中）。点编号用浏览器打开 PR。
4. 失败的 check 可以一键交给这个 worktree 里的 agent（接 S6a 的交接：预填 Compose 框，用户确认后才发）。

## 3. 不做

- 远端 pane 的端口转发（S6e 之后，P4 的 `berth forward`）。
- UDP、只在 127.0.0.1 以外地址监听的区分：都按「本机可以连」列出来，地址写在悬停提示里。
- GitLab、Bitbucket：只做 GitHub（`gh`）。
- 在 Berth 里看 PR 的评论、改 PR：点进浏览器看。

## 4. 反目标

- 不常驻高频轮询：端口只在有事发生时扫；PR 的请求次数按小时算有上限（第 5.2 节）。
- 不替用户登录 GitHub、不存令牌：只用用户自己已经登录好的 `gh`；没装或没登录就不显示 PR，不报错。
- 不把用户的仓库、分支名发给 GitHub 以外的任何地方。

## 5. 做法

### 5.1 端口（决定 1）

- **谁来扫**：daemon。列出本机所有正在监听的 TCP socket 与它的 pid，再用已有的 `owner_pane` 把 pid 归到 pane。不经 `berth-pty`（docs/03 原设计是让持有进程扫自己的进程树）：daemon 已经有归属的办法，一次扫完所有 pane，少一层协议。
  - macOS：`proc_listallpids` + `proc_pidinfo(PROC_PIDLISTFDS)` + `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)`，挑 `TSI_S_LISTEN` 的。
    `libc` crate 只有前三样里的函数与 `PROC_PIDLISTFDS`；`socket_fdinfo` 结构、`PROC_PIDFDSOCKETINFO`、`TSI_S_LISTEN` 要按 `sys/proc_info.h` 自己定义
    （只用到端口、状态、协议族几个字段，用固定偏移读并在测试里对拍真实监听的端口）。
  - Linux：`/proc/net/tcp{,6}` 里状态 `0A`（LISTEN）的 inode ↔ `/proc/<pid>/fd` 指向的 `socket:[inode]`。
  - Windows：`GetExtendedTcpTable(TCP_TABLE_OWNER_PID_LISTENER)`，IPv4 与 IPv6 各一次。本机没有 Windows，只在 CI 上编译与跑单元测试（同 S5c、S5d）。
  - 读不到的进程（别的用户的）跳过：pane 里的程序都是用户自己的。
- **什么时候扫**：命令开始（OSC 133 `C`）后 1、3、10 秒各一次；有命令在跑的 pane 存在时，之后每 10 秒一次；命令结束（`D`）时一次；没有命令在跑就不扫。没有 shell 集成的 pane，按「一直有命令在跑」算。
- **送到窗口**：`PaneState` 加一个字段 `ports`（端口号、监听地址、进程名），变了才发补丁（不加新的消息类型）。
- **打开**：侧栏点端口 → `http://localhost:<port>`，走已有的 `open_link`。

### 5.2 PR（决定 2、3）

- **怎么问**：daemon 在 worktree 目录里跑 `gh pr view --json number,state,isDraft,url,statusCheckRollup`（找不到 PR 时 `gh` 退出码非零，当作「没有 PR」）。不自己发 HTTP、不读令牌：认证、代理、企业版 GitHub 都交给 `gh`。
  - 找不到 `gh`、`gh auth status` 不通、remote 不是 GitHub：这个仓库不问，侧栏不显示 PR 那一栏。
- **多久问一次**：
  - 窗口在前台时，侧栏看得到的 worktree 每 60 秒；看不到的、窗口在后台时每 5 分钟；PR 已合并或关闭的每 30 分钟。各加 ±10% 抖动。
  - 一个 pane 里 `git push`、`gh pr …` 这类命令结束（OSC 133 `D`，按命令行开头认）后，它所在的 worktree 马上问一次。
  - 估算：10 个 worktree 每小时约 600 次 `gh` 调用；GitHub 对登录用户是每小时 5000 次（GraphQL 按点数算，`gh pr view` 一次约 1 点）。
- **送到窗口**：worktree 的状态里加 `pr`（编号、状态、是否草稿、check 汇总：通过 / 失败 / 进行中各几个、失败的 check 名字、URL）。
- **失败的 check 交给 agent**：侧栏 PR 那一栏右键或快捷键 → 选这个 worktree 里的 agent pane → Compose 预填「PR #N 这几个 check 失败了：…，用 `gh pr checks N` 看日志并修好」，用户确认才发（S6a 的 `Prefill`，不自动发）。只给 check 名字与链接，不去拉日志：日志可能很大，也可能有密钥，让 agent 自己用 `gh` 看。

### 5.3 `berth open`（决定 4）

- 新子命令 `berth open <url>`：经 daemon 转给窗口，窗口按 `links::judge` 判断，安全的直接用默认浏览器打开，其余先问。没有窗口连着时，退回系统的打开方式（macOS `open`，Linux `xdg-open`，Windows `start`），同样只开 `http(s)`。
- daemon 起 shell 时设 `BROWSER="<berth 路径> open"`；用户自己设过 `BROWSER` 的不覆盖。

## 6. 测试

- 端口：测试里起一个监听随机端口的子进程（`std::net::TcpListener`），挂在一个 pane 下面，等 `PaneState.ports` 出现它；进程退出后消失。三个平台都跑（Windows 在 CI）。
- PR：用一个假的 `gh`（测试里放进 PATH 的脚本，按参数吐固定 JSON）测解析、轮询间隔、命令结束后马上问、`gh` 不在时不显示；不连真的 GitHub。
- `berth open`：没有窗口时走系统打开的那条路只测 URL 判断，不真的打开浏览器；有窗口时测请求转到了窗口。
- 协议：schema 只增不改。

## 7. 负责人的决定（2026-12-18：全部按建议）

1. **端口由 daemon 全局扫，按父进程链归到 pane**（建议），还是按 docs/03 原设计由每个 `berth-pty` 扫自己的进程树。前者少一层协议、复用已有归属；后者对 double-fork 出去、被过继给 init 的服务也认得出（前者认不出，除非它还用着 pane 的终端）。
2. **PR 用 `gh` 命令**（建议），还是自己发 HTTP（docs/04 的写法：依次读 `GH_TOKEN`、`GITHUB_TOKEN`、`gh auth token`）。前者不碰令牌、少写代码，代价是每次起一个进程；后者能并发、能用条件请求省额度。
3. **轮询间隔**：前台可见 60 秒、其余 5 分钟（建议），还是 docs/04 原写的 10 秒 / 60 秒。10 秒在 worktree 多时容易碰到 GitHub 的额度。
4. **`BROWSER` 默认指向 `berth open`**（建议），还是只在用户打开设置时才设。默认设上之后，`gh pr view --web`、`npm` 的 `open` 都会经过 Berth 的链接判断。
