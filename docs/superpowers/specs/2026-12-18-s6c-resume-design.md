# S6c：重启后恢复 设计

- 日期：2026-12-18
- 状态：已批准（2026-12-18，第 7 节四项都按建议）
- 上游：[S6 总规格](2026-12-18-s6-mvp-design.md)（决定 3：默认「问一次」）；[ADR-0014](../../decisions/ADR-0014-native-resume-signed-approval.md)；[docs/02](../../02-protocols.md) 第 3 节；[docs/15](../../15-agent-signals.md)。

## 1. 现状（2026-12-18 核对代码）

- daemon 重启时能接回还活着的持有进程，进程不停（ADR-0009）。
- **机器重启后**持有进程都没了：pane 在列表里显示「已退出」，里面是空的。用户得自己一个个新建 pane、`cd`、找回 agent 的会话。
- 已经记下的：pane 的命令行、新建时的目录（SQLite）；shell 报的当前目录（只在内存里）；Claude Code 的 session id（`SessionStart` hook 报的，只在内存里）。
- Codex 的 `notify` 带 `thread-id`。核实过（2026-12-18，openai/codex 源码）：它就是 `codex resume` 认的会话号，两边都是 `ThreadId`。`notify` 里还有用户的提示词，**不存**。

## 2. 目标

1. 机器重启后第一次打开 Berth，列出能恢复的 pane：agent 会话（接着原来的对话）和普通 shell（回到原来的目录）。用户勾选后才恢复。
2. 对某种 agent 选过「以后自动恢复」的，之后不再问。
3. 恢复出来的 pane 在原来的 worktree、原来的目录、原来的名字下。

## 3. 不做（移到 P4）

- **OSC 7577**：现在真正发它的只有 Claude Code（靠 hook）和 Pi。Claude Code 用 hook 报的 session id 已经够了。
- **detect 规则**（重新跑 `npm run dev`、`ssh host` 这类命令）：要判断哪些命令重跑安全，默认又只能内置很少几条。这次只把普通 pane 恢复成原目录里的 shell。
- **agent 休眠**（决定 4）。
- 恢复前一屏的内容：历史在持有进程的内存里，机器重启就没了。

## 4. 反目标

- 恢复执行的命令**完全由 Berth 拼出来**：`claude --resume <id>`、`codex resume <id>`。id 只能是 `[A-Za-z0-9_-]`，最长 128 字符，否则丢掉。绝不执行程序报上来的任意命令行。
- 不经过用户就不执行：第一次一定问；「自动恢复」只能在窗口里选，不能经 socket 或 CLI 打开。
- 不恢复 root 的会话、不恢复目录已经不在了的。

## 5. 做法

### 5.1 记下什么

- 新表 `resume`：pane id、agent（`claude` / `codex`）、session id、目录、记下的时间。来自 hook：Claude Code 的 `SessionStart`（以及别的 hook 载荷里的 `session_id`），Codex 的 `notify`。
- pane 记录里加上「最后的目录」：shell 报的当前目录，变了就存（复用 S5c 那条每 200 毫秒最多一次的通道）。
- agent 正常退出（`SessionEnd`、进程退出）时删掉那条 `resume`：退出了的会话不该被拉回来。关 pane（过了撤销期）时也删。

### 5.2 什么时候算「要恢复」

- daemon 启动接回持有进程时，确认不在了（socket 没人听）的 pane 才算。只是一时没有回音的不算（S5d 的重连会接着试）。
- 这些 pane 先不从列表里删，标为「可恢复」。

### 5.3 问一次

- 窗口连上后，有「可恢复」的 pane 时弹出表单：

  ```
  Berth 上次关闭后，这些 pane 的进程已经不在了：
  [x] claude · berth/feat-x · 接着上次的会话
  [x] codex  · berth/main   · 接着上次的会话
  [x] zsh    · ~/src/app    · 在原来的目录打开
  [ ] 以后自动恢复 claude 的会话
  [ 恢复 ]  [ 都不要 ]
  ```

- 「都不要」：这些 pane 删掉，`resume` 记录也删。关掉表单不选：留着，下次打开再问。
- 自动恢复的选择按 agent 记在配置目录的一个小文件里（不在用户的配置文件里，不碰 `config.toml`）。

### 5.4 怎么恢复

- 新建一个 pane：同一个 worktree、同一个目录、同一个名字。里面先起用户的默认 shell（带 Berth 的 shell 集成）。
- agent 的：等 shell 的第一个提示符（OSC 133 A；没有集成的 shell 等 1 秒），再把 `claude --resume <id>` 当作用户打的一行送进去。这样用的是用户自己的
  环境（PATH、nvm、别名），agent 退出后回到 shell，和平时一样（决定 3）。
- 旧的那条 pane 记录删掉。

## 6. 测试

- 用假的持有进程模拟「机器重启」（杀掉持有进程再起 daemon）：可恢复的 pane 出现、表单内容、勾选后新 pane 的目录与 worktree、送进去的那一行。
- id 带空格、分号、`$(...)`、超长：丢掉，不恢复。
- `SessionEnd` 之后不再列出；目录不在了的不列出。
- 「自动恢复」只能经窗口打开；CLI 的请求被拒绝。
- 真的 Claude Code、Codex 恢复：要用户的账号，进手动验收清单。

## 7. 负责人的决定（2026-12-18：全部按建议）

1. **只用 hook 报的 session id；OSC 7577 与 detect 规则移到 P4**（建议）。理由见第 3 节。
2. **不做 HMAC 签名与钥匙串**（建议；要改 ADR-0014）。ADR-0014 的签名防的是「伪造的恢复命令被自动执行」。现在命令完全由 Berth 拼，程序能控制的只有一个只含字母数字的 id，没有可伪造的命令行；「自动恢复」又只能在窗口里打开。签名和钥匙串要三个平台各接一套系统 API，换来的保护在这个设计下已经没有对象了。
3. **在新 shell 里打这条命令，而不是直接执行它**（建议）。直接执行拿不到用户 shell 里的环境（nvm、别名、`.zshrc` 里加的 PATH），agent 退出后 pane 也跟着结束。代价：用户的 shell 启动时有交互提示（比如问要不要更新）的话，送进去的那一行可能被它吃掉。
4. **agent 休眠移到 P4**（建议）。它要先有可靠的恢复，等这一段用一阵再说。
