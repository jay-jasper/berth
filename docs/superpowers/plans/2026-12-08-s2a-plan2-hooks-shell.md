# S2a 计划 2：包装脚本、shell 集成与 `berth hook` 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Berth 开的 zsh / bash pane 里直接敲 `claude` / `codex` 就带 hook（不改用户任何文件）；hook 经 `berth hook` 上报给 daemon 并归属到 pane；`berth inbox read|unread`、`berth skill install`、`berth ls` 显示状态。

**Architecture:** daemon 在数据目录生成三类文件：`shims/`（`claude`、`codex` 两个一行的脚本，调用 `berth shim <agent> -- "$@"`）、`hooks/claude-settings.json`、`shell/`（zsh 的 `ZDOTDIR` 目录与 bash 的 rcfile）。新建 pane 时 daemon 改写环境（`PATH` 前置 shim 目录等）与 zsh / bash 的启动参数。所有判断（找真命令、是否注入、合并 `--settings`、嵌套会话）放在 Rust 的 `berth shim` 里，能单元测试。`berth hook` 读事件 JSON（stdin 或最后一个参数）发 `Command::Hook`，任何失败都静默退出 0。

**Tech Stack:** Rust 2024；berth-cli（clap）、berthd、serde_json。

**Spec:** [docs/superpowers/specs/2026-12-08-s2-agent-attention-design.md](../specs/2026-12-08-s2-agent-attention-design.md) 第 2 节目标 1、4，第 4.1–4.3、5.2、5.3 节；计划 1 的 `Command::Hook` / `MarkSeen` / `Ack.output`。

S2a 共 3 个计划：1 状态信号与仲裁（已完成）→ **2 包装脚本、shell 集成、`berth hook`（本计划）** → 3 侧栏状态环与未读切换。

## Global Constraints

- 不写用户的任何文件（`berth skill install` 是用户主动执行的命令，例外，见 Task 4）；生成的文件都在 `data_dir` 下。
- 包装脚本：`BERTH_NO_HOOKS` 非空 → 直接执行真命令；`BERTH_AGENT_HOOKED` 非空（嵌套会话）→ 直接执行；非会话子命令直接执行（claude：`mcp`、`update`、`config`、`doctor`、`install`、`migrate-installer`、`setup-token`、`plugin`；codex：`login`、`logout`、`mcp`、`completion`、`debug`、`apply`、`app-server`）；否则注入并设 `BERTH_AGENT_HOOKED=1`。
- Claude 注入：`--settings <data_dir/hooks/claude-settings.json>`；用户自己也传了 `--settings X` 时，把 X（文件路径或 JSON 文本）与 Berth 的 hooks 合并写到 `data_dir/hooks/merged-<pid>.json` 后只传这一份（Berth 的 hook 追加在用户同名事件的 hook 之后）。hook 事件：`SessionStart`、`SessionEnd`（计划 1 审查 I4：会话退出回到空闲）、`UserPromptSubmit`、`PostToolUse`、`Stop`、`StopFailure`、`PermissionRequest`、`PreToolUse`（matcher `ExitPlanMode|AskUserQuestion`）、`Notification`（matcher `idle_prompt|agent_needs_input`），命令都是 `<berth> hook <事件> --agent claude`。
- Codex 注入：只 `-c 'notify=["<berth>","hook","notify","--agent","codex"]'`；不加 `--enable hooks`、`--dangerously-bypass-hook-trust`。
- 找真命令：从 `PATH` 去掉 shim 目录后逐个目录找同名可执行文件（Windows 依次试 `PATHEXT`）；找不到打印 `berth: 找不到 claude`（或 codex）到 stderr，退出码 127。Unix 用 `exec` 替换进程；Windows 起子进程、等待、原样返回退出码。
- `berth hook <事件> --agent <claude|codex> [PAYLOAD]`：payload 取最后一个参数（Codex 的 `notify` 这样传），没有就读 stdin（stdin 是终端时不读）；连 daemon **不自动拉起**；总耗时上限 2 秒；任何失败退出码 0、stdout 为空；成功时把 `Ack.output` 原样写到 stdout。
- shell 集成：zsh 用 `ZDOTDIR=data_dir/shell/zsh`，其 `.zshenv` 先恢复用户的 `ZDOTDIR`（`BERTH_USER_ZDOTDIR`，原来没有就 `$HOME`）并 `source` 用户的 `.zshenv`，交互式时用 `add-zsh-hook precmd` 注册一个函数：`BERTH_SHIM_DIR` 不在 `PATH` 最前面就把它挪到最前面（之后 zsh 按用户的 `ZDOTDIR` 读其余文件，Berth 不再介入）。bash：交互式（没有 `-c`、没有脚本参数）时 argv 改成 `bash --rcfile data_dir/shell/bash/rc -i`（原来带 `-l` / `--login` 时设 `BERTH_BASH_LOGIN=1`），rc 在登录模式下依次 source `/etc/profile` 与 `~/.bash_profile` / `~/.bash_login` / `~/.profile` 中第一个存在的，否则 source `~/.bashrc`，最后把同样的前置函数加进 `PROMPT_COMMAND` 并立即执行一次。其他 shell 不改。
- `berth` 可执行文件的位置：`BERTH_CLI_EXE`，否则与 `berthd` 同目录的 `berth`（Windows `berth.exe`）。找不到时不生成 shim、不改环境（pane 照常启动，日志记一条）。

## Review Focus

1. **用户的 rc 把 `~/.local/bin` 放到 PATH 最前面**（Claude Code 安装器的默认行为）：在 Berth 的 zsh / bash pane 里 `command -v claude` 仍是 shim。→ Task 4 `shim_stays_first_after_user_rc`（zsh、bash 各一）。
2. **daemon 不在时 agent 调 hook**：`berth hook` 2 秒内退出 0、无输出，agent 不受影响。→ Task 3 `hook_without_daemon_is_silent`。
3. **用户在 pane 里显式用 `env -i` 或改 PATH 后找不到真命令**：shim 给出清楚的错误与 127，不进入无限递归。→ Task 2 `missing_real_command_is_127_and_no_recursion`。
4. **用户自己传了 `--settings` 且其中已有同名 hook**：两边的 hook 都在，用户的在前。→ Task 2 `user_settings_are_merged`。
5. **hook 在 agent 的子进程里、经 `setsid` 脱离**（Codex 0.155+ 的做法）：仍按父进程链归属到 pane（setsid 不改父进程）。→ Task 3 `hook_from_a_setsid_child_is_attributed`。

---

### Task 1: daemon 生成 shim / hook 配置 / shell 集成文件，并改写 pane 的环境与 argv

**Files:**
- Create: `crates/berthd/src/shims.rs`；Modify: `crates/berthd/src/lib.rs`、`crates/berthd/src/pane.rs`（`build_env` 接收集成信息）、`crates/berthd/src/daemon.rs`（新建 pane 时调用）、`crates/berthd/src/server.rs`（启动时生成一次）
- Test: `shims.rs` 内单元测试

**Interfaces:**
- Produces（`berthd::shims`）：
  - `pub struct Integration { pub shim_dir: PathBuf, pub claude_settings: PathBuf, pub zsh_dir: PathBuf, pub bash_rc: PathBuf, pub berth: PathBuf }`
  - `pub fn locate_cli() -> Option<PathBuf>`（Global Constraints 的查找规则）
  - `pub fn install(data_dir: &Path, berth: &Path) -> io::Result<Integration>`：写全部文件（Unix 脚本 0755），内容确定（同样输入写出同样字节），已存在且相同就不重写
  - `pub fn claude_settings_json(berth: &Path) -> serde_json::Value`
  - `pub fn rewrite(argv: &[String], env: &mut Vec<(OsString, OsString)>, it: &Integration) -> Vec<String>`：`PATH` 前置 `shim_dir`，设 `BERTH_SHIM_DIR`、`BERTH_CLI`；argv[0] 文件名是 `zsh` 时设 `ZDOTDIR` 与 `BERTH_USER_ZDOTDIR`（取 env 里原来的 `ZDOTDIR`，没有则不设，由 `.zshenv` 回退到 `$HOME`）；是 `bash` 且交互式时按 Global Constraints 改 argv；其他 argv 原样返回
- daemon：启动时 `locate_cli()` + `install`（失败记日志、之后不改写）；`NewPane` 时在 `build_env` 之后调用 `rewrite`。

- [ ] **Step 1: 写失败的测试**（`shims.rs`）：

```rust
#[test]
fn install_writes_scripts_and_settings() {
    // 临时目录；install 之后 shims/claude、shims/codex 存在且（Unix）可执行，内容包含 `shim claude --`；
    // hooks/claude-settings.json 解析后 hooks.Stop[0].hooks[0].command 以 "<berth> hook Stop --agent claude" 结尾；
    // 再 install 一次文件的修改时间不变
}

#[test]
fn rewrite_prepends_shims_and_sets_zdotdir_for_zsh() {
    // env 里 PATH=/usr/bin、ZDOTDIR=/u/z；argv ["/bin/zsh"] → PATH 以 shim_dir 开头、ZDOTDIR = zsh_dir、BERTH_USER_ZDOTDIR=/u/z
}

#[test]
fn rewrite_uses_rcfile_for_interactive_bash_only() {
    // ["/bin/bash"] → ["/bin/bash","--rcfile",<rc>,"-i"]；["/bin/bash","-l"] → 同上且 BERTH_BASH_LOGIN=1；
    // ["/bin/bash","-c","echo hi"] → 原样；["/usr/bin/fish"] → 原样（只改 PATH）
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berthd --lib shims`
Expected: 编译失败。

- [ ] **Step 3: 实现**（zsh `.zshenv`、bash rc 的内容按 Global Constraints；`precmd` / `PROMPT_COMMAND` 里的前置函数名 `__berth_shim_first`）。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berthd`
Expected: 全部通过（已有 pane 测试不受影响：测试里没有 berth CLI 时不改写）。

- [ ] **Step 5: 提交**

```bash
git add crates/berthd
git commit -m "feat(berthd): 生成 agent 包装脚本、hook 配置与 shell 集成，新建 pane 时接上"
```

---

### Task 2: `berth shim`（包装脚本的判断逻辑）

**Files:**
- Create: `crates/berth-cli/src/shim.rs`；Modify: `crates/berth-cli/src/cli.rs`（隐藏子命令 `shim <agent> -- <args>...`）、`crates/berth-cli/src/main.rs`
- Test: `crates/berth-cli/tests/shim.rs`

**Interfaces:**
- Produces（`berth-cli` 内部）：
  - `pub fn plan(agent: &str, args: &[String], env: &Env) -> Plan`（纯函数；`Env` 提供 `BERTH_NO_HOOKS`、`BERTH_AGENT_HOOKED`、`BERTH_SHIM_DIR`、`BERTH_CLI`、data_dir 下 settings 路径）；`pub enum Plan { Passthrough, Inject { extra_args: Vec<String>, merged_settings: Option<(PathBuf, serde_json::Value)> } }`
  - `pub fn find_real(name: &str, path: &OsStr, shim_dir: &Path) -> Option<PathBuf>`
  - `berth shim <agent> -- <args>`：`plan` + `find_real` + exec（Global Constraints）
- 测试用假的 `claude` / `codex`：一个把 argv 与 `BERTH_AGENT_HOOKED` 打印到 stdout 的脚本（Unix `sh`、Windows `.cmd`）。

- [ ] **Step 1: 写失败的测试**（`tests/shim.rs`，用 `env!("CARGO_BIN_EXE_berth")`；帮手建一个临时目录放假 `claude` / `codex` 与一个 shim 目录）：

```rust
#[test]
fn claude_gets_settings_and_marker() {
    // berth shim claude -- --resume abc（PATH = 假命令目录）→ 输出的 argv 以 "--settings <settings>" 开头、后面是 "--resume abc"，BERTH_AGENT_HOOKED=1
}

#[test]
fn codex_gets_notify_only() {
    // argv 含 `-c` 与 `notify=["<berth>","hook","notify","--agent","codex"]`，不含 "--enable" 与 "--dangerously-bypass-hook-trust"
}

#[test]
fn opt_out_nested_and_subcommands_pass_through() {
    // BERTH_NO_HOOKS=1、BERTH_AGENT_HOOKED=1、`claude mcp list`、`codex login`：argv 原样
}

#[test]
fn user_settings_are_merged() {
    // 用户 --settings 一个文件，里面 hooks.Stop 有一条用户自己的命令 → 只传一个 --settings，指向 merged 文件；
    // merged 的 hooks.Stop 先是用户的、再是 Berth 的；其他用户字段保留
}

#[test]
fn missing_real_command_is_127_and_no_recursion() {
    // PATH 只含 shim 目录（里面的 claude 就是调用 berth shim 的脚本）→ 退出码 127，stderr 含「找不到 claude」，没有递归调用
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-cli --test shim`
Expected: 编译失败或子命令不存在。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-cli`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-cli
git commit -m "feat(cli): berth shim：找真命令、注入 hook、嵌套与退出口"
```

---

### Task 3: `berth hook`、`berth inbox read|unread`、`berth ls` 显示状态

**Files:**
- Create: `crates/berth-cli/src/hook.rs`；Modify: `crates/berth-cli/src/cli.rs`、`crates/berth-cli/src/commands.rs`（`ls`、`inbox`）、`crates/berth-cli/src/main.rs`
- Test: `crates/berth-cli/tests/hook.rs`（新建；起 daemon 的方式同 `tests/daemon.rs`）

**Interfaces:**
- Consumes：计划 1 的 `Command::Hook`、`Command::MarkSeen`、`Ack.output`、`PaneState.status`。
- Produces：
  - `berth hook <EVENT> --agent <AGENT> [PAYLOAD]`（Global Constraints）
  - `berth inbox read <PANE>` / `berth inbox unread <PANE>` → `MarkSeen`；找不到 pane 退出码 4
  - `berth ls`：人读输出多一列状态（`working`、`blocked:permission`、`done •`（未读）…，没有 agent 为空）；`--json` 每个 pane 带 `status` 对象（`state`、`kind`、`msg`、`app`、`source`、`turn`、`seen_turn`、`unread`）

- [ ] **Step 1: 写失败的测试**：

```rust
#[test]
fn hook_from_inside_a_pane_sets_its_status() {
    // pane：`<berth> hook UserPromptSubmit --agent claude </dev/null; sleep 30`（Windows：cmd 等价）
    // berth ls --json 里该 pane 的 status.state == "working"、source == "hook"
}

#[cfg(unix)]
#[test]
fn hook_from_a_setsid_child_is_attributed() {
    // pane：`setsid sh -c '<berth> hook UserPromptSubmit --agent claude </dev/null' ; sleep 30`（Linux 有 setsid 命令；macOS 用 perl -e 'use POSIX; setsid(); exec @ARGV' 代替）→ 同样 working
}

#[test]
fn session_start_prints_context() {
    // pane：`<berth> hook SessionStart --agent claude <<< '{"session_id":"s1"}' > out.txt` 后 cat out.txt → 含 pane id
}

#[test]
fn codex_notify_payload_from_argument() {
    // pane：`<berth> hook notify --agent codex '{"type":"agent-turn-complete"}'` → state done
}

#[test]
fn hook_without_daemon_is_silent() {
    // 没有 daemon 的路径：berth hook Stop --agent claude（stdin 空）→ 退出码 0、stdout 空、用时 < 3 秒
}

#[test]
fn inbox_read_and_unread() {
    // pane 里两次 hook（UserPromptSubmit、Stop）→ turn 1；berth inbox read P → seen_turn 1；unread → 0；
    // berth inbox read nope → 退出码 4
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo build -p berth-pty -p berthd && cargo test -p berth-cli --test hook`
Expected: 失败（子命令不存在）。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-cli`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-cli
git commit -m "feat(cli): berth hook、inbox read|unread，ls 显示 agent 状态"
```

---

### Task 4: shell 集成的端到端验证与 `berth skill install`

**Files:**
- Create: `crates/berth-cli/src/skill.rs`；Modify: `crates/berth-cli/src/cli.rs`
- Test: `crates/berth-cli/tests/shell.rs`（新建）、`crates/berth-cli/tests/skill.rs`（新建）

**Interfaces:**
- `berth skill install [--agent claude|codex]`（默认两个都装）：写 `~/.claude/skills/berth/SKILL.md`；`~/.codex` 存在时写 `~/.codex/skills/berth/SKILL.md`（Codex 的 skill 位置实现时按其文档核对，Ruling 记入）。SKILL.md 内容：一段说明（何时用 berth）+ `berth pane ls|new|send|capture`、`berth ls --json`、`berth inbox read` 的用法示例。重复安装覆盖同一个文件；`HOME` 由环境决定（测试里指向临时目录）。

- [ ] **Step 1: 写失败的测试**

```rust
// tests/shell.rs（zsh / bash 不存在时跳过并打印原因）
#[test]
fn shim_stays_first_after_user_rc_zsh() {
    // 临时 HOME：.zshrc 里 `export PATH="$HOME/.local/bin:$PATH"`、$HOME/.local/bin/claude 是一个假命令；
    // 起 daemon（BERTH_CLI_EXE 指向测试构建的 berth）；pane = 交互式 zsh；send "command -v claude; echo $FOO\n"（.zshrc 里设 FOO=user-rc）；
    // capture 里 command -v 的结果是 shim 目录下的 claude，且看到 user-rc
}

#[test]
fn shim_stays_first_after_user_rc_bash() { /* 同上，bash 与 .bashrc */ }

// tests/skill.rs
#[test]
fn skill_install_writes_claude_skill() {
    // HOME=临时目录；berth skill install --agent claude → $HOME/.claude/skills/berth/SKILL.md 存在、含 "berth pane send"；再装一次仍是同一个文件
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-cli --test shell --test skill`
Expected: shell 测试失败（Task 1 的集成若已正确，此处可能直接通过——那就记 Ruling 说明 Task 1 已覆盖，并确认测试确实在 Berth 的 shim 被挪走时会失败：临时把 `__berth_shim_first` 改成空函数跑一次）；skill 测试编译失败。

- [ ] **Step 3: 实现** `skill.rs`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-cli`
Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-cli
git commit -m "feat(cli): berth skill install；shell 集成的端到端测试"
```

---

### Task 5: 文档与 CI

- [ ] **Step 1: 文档**：docs/15 第 4 节写明实际做法（shim + `berth shim` + shell 集成，Codex 只用 `notify`，嵌套与退出口）；docs/10 标出 S2a 已实现的 `hook`、`inbox read|unread`、`skill install`。

- [ ] **Step 2: 本地全量检查；CI（账单恢复后）**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --exclude berthd --exclude berth-cli --exclude berth-app --all-targets --target x86_64-pc-windows-msvc -- -D warnings && cargo test --workspace`；CI：`gh workflow run ci --ref main -R jay-jasper/berth`
Expected: 本地全部通过；CI 若因账单无法运行，记 Ruling。

- [ ] **Step 3: 提交**

```bash
git add docs/15-agent-signals.md docs/10-agent-cli.md
git commit -m "docs: S2a 的 hook 注入与 CLI"
```

---

## 计划 2 完成标准

- 在 Berth 的 zsh / bash pane 里，`claude` / `codex` 经 shim 启动并带上 Berth 的 hook / notify；用户 rc 改 PATH 也不受影响。
- `berth hook` 从 pane 里调用能更新该 pane 的状态，daemon 不在时静默；`berth inbox read|unread`、`berth skill install`、`berth ls` 的状态列可用。
