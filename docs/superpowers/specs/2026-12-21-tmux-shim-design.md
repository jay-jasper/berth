# Claude agent teams 的 tmux shim（P4，[10](../../10-agent-cli.md) 第 153 行）

状态：已批准（2026-12-21；第 5 节：1 选 B，daemon 加「在原 pane 重新起进程」；2 选 A，实机确认放进验收清单）

## 1. 要解决的事

Claude Code 的 agent teams（实验功能，`CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1`）让一个 leader 拉起几个 teammate。
teammate 有三种显示方式（`teammateMode`）：在 leader 的进程里（`in-process`）、tmux 分屏、iTerm2 分屏。
默认 `auto`：环境里有 `TMUX` 就用 tmux，否则在 leader 的进程里跑。

在 Berth 里跑，teammate 都挤在 leader 的 pane 里，侧栏看不到每个 teammate 的状态，也没法单独看它的输出。
cmux 的做法（已确认）：给 Claude 伪造 `TMUX` / `TMUX_PANE`，PATH 上放一个假的 `tmux`，
把它收到的 tmux 命令翻成自己的分屏操作。于是每个 teammate 变成一个原生 pane。

## 2. 范围

做：

- `berth claude-teams [claude 的参数…]`：在当前 Berth pane 里以 teams 模式启动 Claude Code，teammate 各开一个 Berth pane，
  名字用 Claude 给的 teammate 名。
- 一个假 `tmux`：只实现 agent teams 用到的子集（第 3.3 节），其余命令报错并记日志。
- teammate pane 照常走 `claude` 包装脚本，所以侧栏照常显示它们的 agent 状态、提醒照常发。

不做：

- 通用 tmux 兼容：在 Berth 里正常用真 tmux 不受影响（不设 `TMUX` 的 pane 里 shim 根本不在 PATH 上）。
- 窗口里并排显示（Berth 的窗口一次显示一个 pane，没有分屏）：`select-layout`、`resize-pane` 一律当成功、不做事。
- iTerm2 模式的仿造（`it2`）。
- 远端 pane 里的 `berth claude-teams`：远端没有本机的 daemon；远端装了 berth（`berth remote install`）时它连远端 daemon，同样能用，但这次不专门测。

## 3. 设计

### 3.1 启动

`berth claude-teams [args…]`（只能在 Berth 的 pane 里运行，否则报错退出）：

1. 设 `TMUX=<run_dir>/tmux-shim/<leader id>,<pid>,0`（Claude 只看它是否非空；格式照 tmux 的 `socket,pid,session`，pid 用 `berth claude-teams` 自己的）、
   `TMUX_PANE=%<n>`（见 3.2）、`CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1`。
2. 把 `<data_dir>/tmux-shim/` 放到 PATH 最前面。这个目录由 `berth claude-teams` 自己写（每次覆盖），里面只有一个 `tmux` 脚本：
   `exec <berth> tmux "$@"`。Windows 上不支持 `berth claude-teams`：agent teams 的 tmux 模式本身不支持 Windows。
3. exec `claude args…`（走 PATH 上的包装脚本，hook 照常注入）。

用户若在 Claude 的设置里把 `teammateMode` 设成了 `in-process`，以用户的设置为准，shim 不起作用。

### 3.2 编号

tmux 的 pane 编号是 `%<数字>`，Claude 可能按这个格式解析，所以不直接用 Berth 的 pane id。
Berth 的 pane id 是 8 个 base32 字符（40 位），一一对应成十进制数：`%` + 那个数。不用存映射表，双向都能算。
不是这个格式的 id（不会出现，防御）换算失败时报错。

- window 固定 `@1`，session 名固定 `berth`。
- 新开的 teammate pane：daemon 建 pane 时，若请求的环境里有 `TMUX` 且含 `/tmux-shim/`，就补上它自己的 `TMUX_PANE`（`pane.rs` 设 `BERTH_PANE_ID` 的同一处）。
- leader 的「window」里有哪些 pane：`TMUX` 第一段那个文件（`<run_dir>/tmux-shim/<leader id>`）每行一个 pane id，split / new-window 成功后追加一行；
  读的时候滤掉已经不存在的 pane。leader 自己算第一个。

### 3.3 支持的命令

依据：本机 Claude Code 2.1.353 里 tmux 后端用到的子命令字符串，cmux 的兼容层只看了行为、没抄代码。
全局选项 `-L`、`-S` 忽略（Claude 不在 tmux 里时会用 `-L claude-swarm-…` 另起 server，我们设了 `TMUX` 不会走到那条路，防御）。

| 命令 | 做什么 |
|---|---|
| `-V` | 打印 `tmux 3.4` |
| `display-message -p [-t 目标] 格式` | 展开格式变量（下表）后打印 |
| `split-window` / `new-window` `[-h -v -d -b -f] [-t 目标] [-c 目录] [-l 大小] [-n 名字] [-e K=V]… [-P] [-F 格式] [命令…]` | `NewPane`：目录缺省取目标 pane 的目录；命令缺省开 shell，命令只有一个参数时用 `$SHELL -c '命令'`，几个参数时原样当 argv（同 tmux）；没给 `-c` 时 `near` = 目标（用它的当前目录）。侧栏按创建时间排，不会挨着 leader；带 `-P` 打印格式（缺省同 tmux：`#{session_name}:#{window_index}.#{pane_index}`）；`-n` 给 pane 起名字 |
| `send-keys [-t 目标] [-l] [-N 次数] 键…` | `-l` 原样发送；否则认 `Enter`、`C-m`、`Escape`、`Tab`、`BSpace`、`Space`、方向键、`Home`、`End`、`C-<字母>`、`C-Space`、`M-<键>`，其余原样 |
| `capture-pane -p [-t 目标] [-S 起始] [-E 结束] [-J] [-e]` | 当前屏幕文本；`-S` / `-E` 要的历史行不给（实现时的简化，Claude 要读历史再接 scrollback）；`-e` 忽略（不带颜色） |
| `kill-pane [-t 目标]` | 关闭 pane（`-a` 不支持） |
| `select-pane [-t 目标] [-T 标题] [-P 样式]` | 有 `-T` 时给 pane 起名字（同 `berth pane rename`）；其余不做事 |
| `list-panes [-t 目标] [-s / -a] [-F 格式]` | 列 leader 的「window」里的 pane，每个按格式打印一行 |
| `list-windows [-F 格式]` | 一行，`@1` |
| `has-session [-t 名字]` | 名字是 `berth` 或空时成功 |
| `respawn-pane [-k] [-t 目标] [-c 目录] [-e K=V]… [命令…]` | 新命令 `RespawnPane`（3.4） |
| `show-options [-g/-v/-w/-p] 名字` | `default-shell` 打印 `$SHELL`，其余打印空 |
| `set-option`、`select-layout`、`resize-pane`、`set-hook`、`rename-window`、`select-window`、`refresh-client` | 成功，不做事 |
| 其他 | stderr 打印「berth 的 tmux shim 不支持 <命令>」，退出码 1 |

格式变量：`pane_id`、`pane_title`（pane 名）、`pane_current_path`、`pane_pid`、`pane_width`、`pane_height`、`pane_left` / `pane_top`（0）、
`window_id`、`window_name`、`window_index`（1）、`session_name`、`pane_index`（在「window」里的序号）、`pane_dead`（0）、
`allow-passthrough` / `focus-events`（`off`，见第 4 节）。其余变量展开成空。

目标（`-t`）认：`%<n>`、`berth:@1.%<n>`、`berth:1.<序号>`、只写 session / window（= leader）、不写（= 调用者自己的 `TMUX_PANE`）。

### 3.4 在原 pane 重新起进程（`RespawnPane`，协议只加不改）

`RespawnPane { pane, argv, cwd, env, kill }`：

- pane 的进程还在、又没给 `kill`：拒绝（同 tmux：「pane is still active」）。
- 还在、给了 `kill`：像关闭 pane 一样结束进程树，退出后不删记录，而是用**同一个 id** 起一个新的持有进程跑新命令。
  起之前等旧持有进程的 socket 消失（最多 2 秒），免得新的绑不上。
- 已经退出的：直接起。
- 新进程沿用 pane 的名字、worktree 归属、在侧栏里的位置；屏幕、agent 状态、回合从头开始。目录缺省用原来的。
- 回复在新进程起来（或起不来）之后发。
- 等着旧进程退出时 pane 被关掉（`kill-pane`、窗口里关）：不再换，换的请求回「pane was closed」。
- 正在起（上一次换还没起来）、正在关的 pane：拒绝。
- 旧进程 30 秒还没确认退出（持有进程没有回音）：回错误，pane 按「正在关」处理。
- 正看着它的窗口接着看：订阅留给新进程，下一帧发整屏。

### 3.5 日志

每次调用往 `<data_dir>/logs/tmux-shim.log` 追加一行：时间、子命令、选项字母、退出码。
**不记**参数值（`send-keys` 的内容里是用户的提示词），只为看出 Claude 新版本用了哪些我们没实现的命令。

## 4. 已知限制

- Claude Code 在 tmux 里画图片要 tmux 透传；它会问终端版本，Berth 不回答 `tmux`，Claude 可能在 `/status` 里提示
  「TMUX is set, but the terminal did not answer as tmux」并不在 leader 里画图。teams 模式下只影响图片显示。
- Claude 以后改了用的 tmux 命令：没实现的会失败，Claude 退回报错；日志里能看到是哪条。
- 关掉 leader 不会关 teammate（Claude 正常退出时会自己 `kill-pane`）。

## 5. 决定（2026-12-21）

1. `respawn-pane`：daemon 加 `RespawnPane`（3.4），不用「关掉再开一个新 pane」凑。
2. 实机确认 Claude 实际发的 tmux 命令：放进验收清单，你在 Berth 里跑一次 `berth claude-teams`，看 `tmux-shim.log` 里有没有失败的命令。

## 6. 测试

- 单元：编号换算往返、目标解析、格式展开、`send-keys` 键名翻译、命令行解析（每个命令一条）。
- 集成（临时 daemon，假的 `claude` 脚本按 Claude 的顺序调 `tmux`）：`display-message` 拿到自己的编号；
  `split-window -P -F '#{pane_id}' -c 目录 'echo hi; cat'` 开出 pane，`TMUX_PANE` 对得上；leader 报过当前目录时 `-c` 仍然说了算；
  `send-keys`、`capture-pane` 读回；`select-pane -T` 改名；`list-panes` 计数；`kill-pane` 后计数减一；不支持的命令退出码 1 且日志里有。
- `respawn-pane -k` 之后同一个编号跑的是新命令、名字还在；不带 `-k` 对还在运行的 pane 报错。
- 不在 Berth pane 里运行 `berth claude-teams` 报错。
