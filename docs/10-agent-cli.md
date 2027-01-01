# 10 agent-cli：`berth` 命令

状态：设计。`berth` 是给人和 agent 都用的命令行，通过本机 UDS / Named Pipe 与 `berthd` 通信（[08](08-protocol-transport.md)）。设计原则来自 Rex（自描述 CLI、JSON 输出）和 herdr（把 CLI 当插件 API、NDJSON）的公开做法（已确认存在这种思路，见 [14](14-references.md)；命令名与行为全部是 Berth 自己的设计）。

## 1. 原则

1. 每个命令都支持 `--json`：输出一个 JSON 对象；流式命令输出 NDJSON（每行一个对象）。
2. 默认面向人的输出稳定但不承诺格式；`--json` 的 schema 带版本号，只追加字段。
3. 退出码有定义，agent 可以据此分支。
4. 自描述：`berth schema` 输出所有命令与 JSON schema，`berth <cmd> --help --json` 输出该命令的机器可读说明。
5. 在 pane 里运行时自动识别上下文：环境变量 `BERTH_PANE_ID`、`BERTH_SOCKET`（daemon 注入）决定默认作用于「当前 pane / 当前 worktree」。**环境变量只用于推断默认对象，不作为权限依据**（第 5 节）。
6. 不要求交互：所有命令可在无 TTY 下运行；危险操作需要 `--yes` 或 `--force`。`berth attach` 例外，它需要一个 TTY。

## 2. 命令一览（设计）

**S1 已实现**（`crates/berth-cli`，[S1 规格](superpowers/specs/2026-12-07-s1-daemon-core-design.md)第 5.7 节）：`berth daemon start|stop|status [--json]`、`berth ls [--json]`、`berth pane new|close|send|capture|resize`、`berth attach PANE [--force] [--detach-key KEY]`。daemon 不在时任何命令都会自动拉起它（`BERTH_NO_AUTOSTART=1` 关闭）。退出码按第 4 节：S1 用到 0 成功、1 一般错误、2 用法错误、3 冲突（pane 正被别人 attach）、4 找不到 pane、5 daemon 不可达。其余命令在后续子项目实现。

```text
berth daemon  start|stop|status|logs            # 管理本机 daemon
berth daemon  proxy --stdio                     # 远端用：转发帧到本机 daemon，没有就拉起（08 第 4.1 节）
berth run     [NAME [ARG=VALUE…]] [--list] [--dir D] [--yes] [--json]  # 快捷命令（[[commands]]），在新 pane 里跑，输出 pane id；已实现（2026-12-21）
berth layout  save|open NAME [--dir D] | ls | rm NAME  # 布局模板：存当前窗口的分栏与各栏的程序，换个目录照样开（2026-12-22）
berth update                                    # 查 GitHub 上最新发布的版本，不下载；已实现（2026-12-21）
berth doctor                                    # 诊断（回收方式、ConPTY 来源、wgpu 后端、IM 模块、远端 linger…）
berth ls      [--worktree W] [--status S]       # 列出 worktree / pane，含状态
berth status  [PANE]                            # 单个 pane 的聚合状态、各来源的原始信号

berth attach       PANE                                     # 在当前终端里透传该 pane 的原始输出与输入（ADR-0012）
berth pane new     [--worktree W] [--cwd D] [--split right|down] -- CMD...
berth pane close   PANE [--grace 2s | --undo]   # --undo：先留一阵，期间可以恢复
berth pane sleep | wake PANE                  # agent 休眠 / 唤醒（接回会话）；不满足条件时拒绝并说明；已实现（2026-12-21）
berth pane undo-close [PANE]                  # 恢复刚关掉的 pane，不写是哪个就恢复最近的
berth pane send    PANE (--text T | --keys K | --stdin | --raw HEX) [--submit | --submit-when-idle [--timeout 60s]]
                                                            # --keys 用 Kitty 风格键名，由 daemon 按当前模式编码；--submit 原子地粘贴并回车
berth pane prompt  PANE --text T [--wait [--timeout 30m]]   # = send --submit-when-idle；--wait 等到本轮结束；agent 处于 blocked 时拒绝（退出码 9）
berth pane capture PANE [--lines N] [--scrollback] [--redact] [--logical-lines] [--last-command]
berth pane wait    PANE (--state done|idle|blocked|error|exit) [--timeout 30m]
berth pane resize  PANE COLSxROWS

berth hook    EVENT [--wait] [--json]  # S2a 已实现（--agent、PAYLOAD；--wait 在 S2b）           # 给 agent 的 hook 调用：从 stdin 读事件数据（ADR-0011）；--wait 用于 Feed（16）
berth agent   explain [PANE] [--json]           # S5d 已实现：状态依据什么、现在能不能往里发文字（15 第 1 节）
berth skill   install [--agent A]       # S2a 已实现               # 安装教 agent 使用 berth 的 SKILL.md（15 第 4 节）

berth inbox   [--unread] [--follow] [--json]    # 收件箱（16）；S2b 已实现
berth inbox   read|unread PANE          # S2a 已实现                  # 标为已读 / 未读
berth feed    ls [--json] | answer ID allow|always|deny [--message M] [--answer 'Q=LABEL'...]  # S2b 已实现
berth notify  [--pane P] TITLE [BODY]           # 进统一通知管线（16 第 4 节）；S2b 已实现（收件箱）
berth meta    set KEY VALUE [--ttl 10m] [--icon I] [--color C] | progress 0-100 | log [--level L] TEXT | clear KEY
                                                            # pane 元数据，显示在侧栏；每 pane ≤ 32 个 key

berth worktree new  --branch B [--repo R] [--base REF] [--no-setup] [--wait]   # S3c 已实现（--from-pr / --from-sha / --issue 在 P3）
berth worktree retry W [--wait]                              # 从停下的那一步继续（失败后、批准后）；S3c 已实现
berth worktree ls   [--repo R] [--json]                      # S3c 已实现
berth worktree set  W [--status todo|in-progress|in-review|completed] [--comment C]   # S3c 已实现；pane 里只能设自己所在的
berth worktree rm   W [--check] [--force] [--discard-local] [--delete-branch | --force-delete-branch]   # S3c 已实现；--check 只看会丢什么；--discard-local 放弃改过的本地文件（.env 之类）；--force 连未提交的改动、失败或未批准的 archive 也不管
berth worktree skip  W                                       # 不运行这次新建剩下的仓库命令，结束新建；S3c 已实现
berth worktree approve [--repo R] [--list | --revoke] [--yes] # 先列出，确认后只批准列出的那几条（按哈希）；agent 不能批准；S3c 已实现
berth repo    add PATH | rm PATH | ls [--json]              # Berth 记住的仓库；S3c 已实现
berth ports   [--worktree W] [--all]            # 端口扫描结果与归属（03 第 5.4 节）
berth open    URL|PATH                          # 作为 $BROWSER：远端 localhost 先转发再在客户端打开

berth diff    [--pane P] [--dir D] [--turn N | --since-turn N | --uncommitted | --base REF] [--stat] [--json]  # S3a 已实现；--worktree W（S3c，默认看它未提交的改动）
berth review  blame FILE [--pane P] [--turn N] [--json]   # 每一行是哪一轮改的（2026-12-22）
berth turns   [--pane P] [--dir D] [--json]      # S3a 已实现：一个 pane 的回合列表
berth review  annotate --file F (--lines A-B | --line N | --whole-file) --text T [--pane P] [--dir D] [--turn N|--uncommitted|--base REF]  # S3b 已实现
berth review  ls [--json] | edit ID --text T | rm ID                                  # S3b 已实现
berth review  send [--no-submit] [--cancel] [--pane P]      # 批量回传未 Resolved 的批注（09 第 3.1 节）；S3b 已实现
berth review  resolve ID [--undo]                           # S3b 已实现
berth review  revert --file F --hunk K [--check]             # 回滚第 K 块（--check 只验证）；S3b 已实现
berth review  undo                                           # 撤销最近一次回滚；S3b 已实现
berth review  attach  (--command-block ID | --check NAME | --hook-failure | --conflicts)  # 把失败交给 agent（09 第 3.2 节）

berth layout  export [--window W] | apply FILE|NAME          # 声明式布局（ADR-0016）
berth run     NAME [ARG=VALUE...]                           # 执行 berth.toml 里的参数化命令（ADR-0016）

berth events  [--follow] [--filter pane.state,worktree.*] [--since-seq N]   # 事件流（NDJSON，带 seq）
berth task    new --text T [--run R] [--quiet] | send TASK --to PANE | done DISPATCH [--result T | --result-file F]
              | wait TASK... [--any] [--timeout S] [--json] | ls [--run R] [--json]   # 编排（P4 K，2026-12-22）
berth browser [--pane P] [--snapshot] [--json] open URL|FILE | snapshot | click REF | fill REF TEXT | press KEY
              | eval JS | console | screenshot [--out F] | pick      # 外部浏览器（P4 L，2026-12-22；eval 与密码框要批准）
berth chat    new [--cwd D] [--title T] [-- CMD...] | send PANE --text T [--wait] | read PANE [--after N] [--follow] [--json]
              | cancel PANE                                  # Chat pane（ACP，P4 M，2026-12-22）
berth schema  [CMD]                                         # 机器可读 schema（JSON Schema + 示例）
```

### 2.1 `berth attach`（设计）

- 透传 `berth-pty` 的原始字节，经 daemon 转发（[S1 规格](superpowers/specs/2026-12-07-s1-daemon-core-design.md)第 5.5 节）：用户自己的终端负责解析与渲染；daemon 里的 term-core 并行解析同一份字节，用于 capture、搜索、状态判断，它的缺陷不影响用户看到的画面。daemon 崩溃时 attach 画面中断、进程不受影响，daemon 重启后重新 attach。
- attach 时先发一份由 term-core 状态生成的画面（含备用屏、括号粘贴、鼠标等终端模式），脱离时把用户的终端模式复原（S1 规格第 5.6 节）。有 attach 端时终端查询由用户的终端应答，daemon 不应答。
- 同一 pane 同时只能有一个 attach 端；attach 时 daemon 把尺寸所有权交给它，并抖动一次 PTY 尺寸触发程序重绘。
- 脱离：默认 `Ctrl+\` 两次（可配置），脱离后 pane 继续运行。
- P1 的自用通道，长期保留为可选功能；主体验是 Berth 自己的窗口（[ADR-0012](decisions/ADR-0012-passthrough-attach-value-first.md)）。

### 2.2 `berth hook`（设计）

- 供 agent 的 hook 配置调用，例如回合开始、回合结束、请求权限。事件名与各 agent 的映射见 [15](15-agent-signals.md)。
- daemon 用对端 pid 校验调用方属于某个 pane 的进程树，据此确定 pane；不信任环境变量。
- 回合开始的 hook 若是同步调用，`berth hook` 在 baseline 捕获完成后才返回（[04](04-git-engine.md) 第 3.3 节）。
- `berth` 不在 pane 里或 daemon 不可达时静默成功（退出码 0），不能让 agent 因为 Berth 而失败。
- `--wait`（Feed，[16](16-attention.md) 第 3 节）：权限、计划、提问类事件阻塞等待用户在 Feed 里回答，最多等超时（默认 120 s）；按该 agent 的 hook 输出格式写出决定；超时或无客户端在线时输出「无决定」，让 agent 回退到自己的提示。
- 会话开始的 hook 输出一段简短上下文，告诉 agent 它所在的 worktree、pane 和可用的 `berth` 命令（参考 `rex skill setup`，已确认）。
- hook 上报的 agent session id 用于原生 resume（[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）。

### 2.3 自描述与给 agent 用的约定（设计）

- `berth schema [CMD]` 输出命令的输入输出 JSON Schema、示例请求与响应（由 `term-proto` 的类型导出，参考 Rex `rex api describe` 与 herdr-core 的 OpenRPC，已确认）；schema 也随 `berth skill install` 写进 agent 的 skill 文件。
- `berth events` 每行带 `seq`；`--since-seq` 从某个位置续读；落后过多时输出 `{"type":"events_lost"}` 并退出，调用方用 `berth ls --json` 对账后重新订阅（[08](08-protocol-transport.md) 第 4.3 节）。
- `berth meta` 的值只影响显示，不影响状态判断；带 TTL，过期自动清除（参考 herdr `report_metadata`，已确认）。

## 3. `--json` 约定（设计）

统一的信封（已实现：设 `BERTH_JSON=v1` 时所有 `--json` 输出与出错都套上它；不设时只输出 `data` 本身，已有脚本不受影响。`epoch` 暂未填）：

```json
{ "schema": "berth.v1", "ok": true, "data": { /* 命令特定 */ }, "epoch": 123 }
{ "schema": "berth.v1", "ok": false, "error": { "code": "pane_not_found", "message": "…", "hint": "…" }, "epoch": 123 }
```

例：`berth ls --json`

```json
{
  "schema": "berth.v1", "ok": true, "epoch": 123,
  "data": { "worktrees": [
    { "id": "wt_3f", "daemon": "local", "repo": "/work/app", "branch": "feat/login", "path": "/work/app-wt/feat-login",
      "status": "blocked",
      "panes": [ { "id": "p_81", "title": "claude", "app": "claude-code", "state": "blocked", "state_source": "hook",
                   "kind": "permission", "msg": "Run npm test?", "size": { "cols": 120, "rows": 40 } } ] }
  ] }
}
```

`berth events --follow --json`（NDJSON，一行一个）：

```json
{"t":"2026-12-06T10:31:02+04:00","type":"pane.state","pane":"p_81","from":"working","to":"blocked","kind":"permission","source":"hook"}
{"t":"2026-12-06T10:31:09+04:00","type":"turn.end","worktree":"wt_3f","turn":"t_12","files_changed":3}
```

时间戳用带偏移的 ISO 8601；`msg`、`title` 是已解码的文本（对 OSC 7501 的 base64 在 daemon 侧解码，不把原始 base64 暴露给调用者）；`source` 取 `hook`、`osc7501`、`screen_rule`。

## 4. 退出码（设计）

| 码 | 含义 |
|---|---|
| 0 | 成功 |
| 1 | 一般错误 |
| 2 | 用法错误 |
| 3 | 冲突（如 hunk 反向应用失败、worktree 路径已存在、pane 已有 attach 端） |
| 4 | 未找到（pane、worktree、turn） |
| 5 | daemon 不可达或协议版本不兼容 |
| 6 | 超时（`wait`） |
| 7 | 权限被拒绝（如 OSC 52 读被拒、路径越界、调用方不属于该 pane） |
| 8 | `wait` 期间 pane 先退出 |
| 9 | agent 处于 blocked（`--submit*`、`pane prompt` 被拒绝，避免把文本当作对权限提示的回答） |
| 10 | 需要用户批准（例如经 CLI 提出的恢复绑定、仓库命令首次执行，返回 `approval_required`） |

`berth pane wait` 在命中目标状态时返回 0；`--state exit` 时 pane 退出返回 0；等待其他状态期间 pane 先退出返回 8；超时返回 6。`berth pane prompt --wait` 在本轮结束（agent 回到 idle/done）时返回 0。

## 5. 与 agent 的集成

- agent 可以用 `berth pane new/prompt/wait/capture` 编排别的 agent：`pane prompt --wait` 把「提交 + 等本轮结束」做成一次调用（参考 herdr `agent.prompt` 的 wait，已确认），覆盖多数编排场景。更完整的 coordinator/worker 协议（参考 Orca，已确认）2026-12-22 做了（`berth task`，规格
  `docs/superpowers/specs/2026-12-22-p4-orchestration-browser-acp-design.md` 的 K）：
  - Task 是一件活，Dispatch 是把它交给一个 worker pane 的一次投递（重派就是新的一次）；Run 是一次编排，缺省是协调者 pane 的编号。
  - 在 pane 里 `task new` 的，那个 pane 就是协调者。`task send` 等 worker 的 agent 空闲再粘贴、回车（送不进去的 pane 直接拒绝），
    消息末尾带上 task 与 dispatch 两个编号和交回执的命令；排 30 分钟还没送出去算失败。
  - `task done` 只有收这件活的 pane 里的进程能交（daemon 按对端 pid 与进程树认，和 hook 一样）。
  - 回执到了、worker 这一轮结束了没交（agent 的轮数涨了、不在干活）、agent 半路退出、pane 换了进程或关了、排了 30 分钟没送出去：
    往协调者里送一行（等它空闲；`--quiet` 不送；回执用「」括起来，标明是 worker 说的）。
  - 往一个 pane 里粘过一段之后，等它的 agent 接手（开始干活或轮数变了，最多 10 秒）再粘下一段，和 `berth review send` 互相让。
  - `task wait` 等到有结果为止（现在是每 300 毫秒问一次）；还没派出去的活直接报错，到时限退出码 6；`--json` 给数组。
  - 记录存在 SQLite（最多 1000 件，先丢做完了的），daemon 重启后还在；要送给协调者的话只在内存里，重启就没了。
    侧栏每个 pane 下面写着它手上几件活、在做哪件。
- Claude Code agent teams（参考 cmux claude-teams，已确认；2026-12-21 做了，规格 `docs/superpowers/specs/2026-12-21-tmux-shim-design.md`）：`berth claude-teams [args]` 为 Claude 伪造 `TMUX` / `TMUX_PANE` 并把 PATH 上的 `tmux` 指向 `berth tmux`，把 `split-window`、`send-keys`、`capture-pane`、`respawn-pane` 等命令翻译成 daemon 命令，于是 teammate 变成原生 pane。只实现 agent teams 用到的命令子集；`respawn-pane` 对应新命令 `RespawnPane`（在原 pane 里换进程）。
- `berth pane capture --redact` 走脱敏（[02](02-protocols.md) 第 7 节）；`--logical-lines` 把折行合并成逻辑行，适合喂给 agent。
- 权限：CLI 只能操作自己用户的 daemon（OS 对端凭据校验，[03](03-daemon.md) 第 6 节）。在 pane 内运行的 `berth` 默认只能操作**同一 worktree** 的 pane，跨 worktree 需要 `--allow-cross-worktree`；「在哪个 pane 内」由 daemon 用对端 pid 与进程树判断，不看环境变量。这是防误伤的护栏，不是对抗同用户恶意进程的安全边界。
- 状态上报走 `berth hook`（第 2.2 节），是比 OSC 7501 更可信的通道（[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)）。

## 6. 实现要点（设计）

- crate `berth-cli`，只依赖 `term-proto`；启动时若 daemon 不在则按需拉起（`berth daemon start --if-needed`）。
- 除 `attach` 外，所有命令是一次 RPC 或一个流；没有本地状态。
- `--keys` 解析成 `KeyEvent`、`--text` 成 `Text`、`--raw` 成 `Raw`，都作为 `PaneInput` 发给 daemon，与 GUI 共用同一个编码器（[08](08-protocol-transport.md) 第 3.2 节）；`--submit` 与 `pane prompt` 用 `Paste { submit }`。
- 外部自动化（[ADR-0016](decisions/ADR-0016-extension-model.md)）：任意程序订阅 `berth events` 并调用 `berth` 命令即可，不需要插件 SDK。
- 版本检查：CLI 与 daemon 主版本不一致返回退出码 5 并说明如何升级。
