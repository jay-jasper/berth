# 10 agent-cli：`berth` 命令

状态：设计。`berth` 是给人和 agent 都用的命令行，通过本机 UDS / Named Pipe 与 `berthd` 通信（[08](08-protocol-transport.md)）。设计原则来自 Rex（自描述 CLI、JSON 输出）和 herdr（把 CLI 当插件 API、NDJSON）的公开做法（已确认存在这种思路，见 [14](14-references.md)；命令名与行为全部是 Berth 自己的设计）。

## 1. 原则

1. 每个命令都支持 `--json`：输出一个 JSON 对象；流式命令输出 NDJSON（每行一个对象）。
2. 默认面向人的输出稳定但不承诺格式；`--json` 的 schema 带版本号，只追加字段。
3. 退出码有定义，agent 可以据此分支。
4. 自描述：`berth schema` 输出所有命令与 JSON schema，`berth <cmd> --help --json` 输出该命令的机器可读说明。
5. 在 pane 里运行时自动识别上下文：环境变量 `BERTH_PANE_ID`、`BERTH_SOCKET`（daemon 注入，也用作进程回收标签，[03](03-daemon.md)）；不带参数的命令默认作用于「当前 pane / 当前 worktree」。
6. 不要求交互：所有命令可在无 TTY 下运行；危险操作需要 `--yes` 或 `--force`。

## 2. 命令一览（设计）

```text
berth daemon  start|stop|status|logs            # 管理 daemon
berth doctor                                    # 诊断（回收方式、ConPTY 来源、wgpu 后端、IM 模块…）
berth ls      [--worktree W] [--status S]       # 列出 worktree / pane，含状态
berth status  [PANE]                            # 单个 pane 的聚合状态与 OSC 7501 记录

berth pane new     [--worktree W] [--cwd D] [--split right|down] -- CMD...
berth pane close   PANE [--grace 2s]
berth pane send    PANE (--text T | --keys K | --stdin)     # 写入输入（--keys 用 Kitty 风格键名）
berth pane capture PANE [--lines N] [--scrollback] [--redact] [--logical-lines]
berth pane wait    PANE (--state done|idle|blocked|error|exit) [--timeout 30m]
berth pane resize  PANE COLSxROWS

berth worktree new  --repo R --branch B [--base REF] [--setup]
berth worktree ls
berth worktree rm   W [--force] [--delete-branch]

berth diff    [--turn latest|ID] [--worktree W] [--stat]    # Last-Turn Diff
berth review  annotate --file F --lines A-B --text T        # 加批注
berth review  send                                          # 把批注回传给 agent
berth review  revert  --hunk H [--check]                    # 回滚 hunk（--check 只验证）

berth events  [--follow] [--filter pane.state,worktree.*]   # 事件流（NDJSON）
berth chat    send CHAT --text T                            # 之后（ACP）
berth schema                                                # 机器可读 schema
```

## 3. `--json` 约定（设计）

统一的信封：

```json
{ "schema": "berth.v1", "ok": true, "data": { /* 命令特定 */ }, "epoch": 123 }
{ "schema": "berth.v1", "ok": false, "error": { "code": "pane_not_found", "message": "…", "hint": "…" }, "epoch": 123 }
```

例：`berth ls --json`

```json
{
  "schema": "berth.v1", "ok": true, "epoch": 123,
  "data": { "worktrees": [
    { "id": "wt_3f", "repo": "/work/app", "branch": "feat/login", "path": "/work/app-wt/feat-login",
      "status": "blocked",
      "panes": [ { "id": "p_81", "title": "claude", "app": "claude-code", "state": "blocked",
                   "kind": "permission", "msg": "Run npm test?", "size": { "cols": 120, "rows": 40 } } ] }
  ] }
}
```

`berth events --follow --json`（NDJSON，一行一个）：

```json
{"t":"2026-12-06T10:31:02+04:00","type":"pane.state","pane":"p_81","from":"working","to":"blocked","kind":"permission"}
{"t":"2026-12-06T10:31:09+04:00","type":"turn.end","worktree":"wt_3f","turn":"t_12","files_changed":3}
```

时间戳用带偏移的 ISO 8601；`msg`、`title` 是已解码的文本（对 OSC 7501 的 base64 在 daemon 侧解码，不把原始 base64 暴露给调用者）。

## 4. 退出码（设计）

| 码 | 含义 |
|---|---|
| 0 | 成功 |
| 1 | 一般错误 |
| 2 | 用法错误 |
| 3 | 冲突（如 hunk 反向应用失败、worktree 路径已存在） |
| 4 | 未找到（pane、worktree、turn） |
| 5 | daemon 不可达或协议版本不兼容 |
| 6 | 超时（`wait`） |
| 7 | 权限被拒绝（如 OSC 52 读被拒、路径越界） |

`berth pane wait` 在命中目标状态时返回 0，在 pane 先退出时返回 0 并在 JSON 里写明 `reason: "exit"`，超时返回 6。

## 5. 与 agent 的集成

- agent 可以用 `berth pane new/send/wait/capture` 编排别的 agent（coordinator/worker 的做法参考 Orca，设计层面兼容，不引入其代码）。
- `berth pane capture --redact` 走脱敏（[02](02-protocols.md) 第 7 节）；`--logical-lines` 把折行合并成逻辑行，适合喂给 agent。
- 权限：CLI 只能操作自己用户的 daemon（OS 对端凭据校验，[03](03-daemon.md)）；在 pane 内运行的 `berth` 默认只能操作**同一 worktree** 的 pane，跨 worktree 需要 `--allow-cross-worktree`（设计，防止 agent 误伤别的任务）。
- hook：Claude Code、Codex 等 agent 的 hook 可以调用 `berth status --set …` 上报状态（OSC 7501 的另一条通道，细节待与各 agent 的 hook 机制核对，待验证）。

## 6. 实现要点（设计）

- crate `berth-cli`，只依赖 `term-proto`；启动时若 daemon 不在则按需拉起（`berth daemon start --if-needed`）。
- 所有命令是一次 RPC 或一个流；没有本地状态。
- 版本检查：CLI 与 daemon 主版本不一致返回退出码 5 并说明如何升级。
