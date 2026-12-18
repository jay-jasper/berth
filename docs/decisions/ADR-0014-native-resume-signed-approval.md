# ADR-0014 原生 resume：hook 上报 session id，签名的命令前缀批准

- 状态：已采纳（P3）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（竞品调研后采纳，见 [research/2026-12-06](../research/2026-12-06-competitive-research.md)）

## 背景

初稿的恢复只依赖 OSC 7577。调研发现（已确认）：Rex 内置 7 个 agent 的 trust rule，但真正上报 7577 的只有 Claude Code（靠 hook 代发）和 Pi 1.6.1+；herdr（18 种 agent）、cmux、Orca 实际都走「hook 上报 session id → 执行 agent 原生的 resume 命令（如 `claude --resume <id>`）」。cmux 用 HMAC 签名的「命令前缀批准」防止被伪造的恢复命令自动执行；Rex 另有 `detect` 规则覆盖 ssh、htop、`npm run dev` 这类不会上报的程序。

## 决定

恢复来源有三条，按优先级：

1. **OSC 7577**（[02](../02-protocols.md) 第 3 节，不变）；
2. **hook 上报的 session id**：agent 适配器（[15](../15-agent-signals.md)）把 `(agent, session_id, cwd)` 交给 daemon，恢复时由适配器生成该 agent 的原生 resume argv；
3. **detect 规则**：按前台进程的 argv 匹配（如 `ssh host`、`npm run dev`），恢复时重新执行；默认只内置少量安全的规则，其余由用户添加。

都没有时，在原工作目录开一个 shell。

自动执行前的批准（设计）：

- 批准记录 = 命令前缀（token 数组）+ cwd + 允许的环境变量 + 来源 + 策略（手动 / 询问 / 自动）+ 时间戳，用 HMAC-SHA256 签名；密钥存系统钥匙串（macOS Keychain、Windows DPAPI/Credential Manager、Linux Secret Service，不可用时退到 0600 文件并在 `berth doctor` 提示）。
- 只有命令以已批准前缀开头、cwd 一致、环境变量一致时才自动执行；否则进入 [02](../02-protocols.md) 第 3.4 节的批量确认。
- 经 socket 或 CLI 提出的恢复绑定**不能自己批准**，只会返回 `approval_required`；批准只能在客户端界面完成。
- 敏感环境变量（名字含 token、password、secret、key 等）在保存前丢弃；argv 里的 prompt 与凭据参数由适配器剥掉。
- 恢复时可选在新进程上方显示丢失前的最后一屏（参考 herdr-core `restore_screen`）。

**Agent 休眠**（依赖本 ADR）：后台空闲且可 resume 的 agent 超过阈值（默认 12，设计值）时，结束最久未用的那个，pane 显示占位符；用户回到该 pane 时按上面的路径拉起。默认关闭。

## 修订（2026-12-18，S6c，负责人批准）

- **只用 hook 报的 session id**（Claude Code 的 `session_id`、Codex `notify` 的 `thread-id`）。OSC 7577 与 detect 规则移到 P4。
- **不做 HMAC 签名与钥匙串**：恢复的命令完全由 Berth 拼（`claude --resume <id>`、`codex resume <id>`），程序能影响的只有 id，而 id 只认
  `[A-Za-z0-9_-]`、最长 128，没有可伪造的命令行。「以后自动恢复」按 agent 记，只认窗口连接发来的。同一用户的程序能冒充窗口、也能直接写记录文件：
  这和它能改 `.zshrc` 一样，不在防的范围里。
- 恢复时在新的 shell 里把那一行当作用户打的送进去，不直接执行：用的是用户自己的环境，agent 退出后回到 shell。
- agent 休眠移到 P4。

## 理由

- 覆盖主流 agent 的真实恢复能力，不等待它们实现 7577；
- 签名批准把「谁能让 Berth 在重启后自动执行命令」收紧到用户本人。

## 后果（含代价）

- 每个 agent 的 resume 命令格式要在适配器里维护，随 agent 版本变化（[13](../13-risks.md) R16）。
- 恢复的进程丢失原来的环境变量（与 Rex 相同的限制）。

## 考虑过的备选

- 只做 7577：覆盖面太窄。
- 不签名、只存明文批准列表：本机同用户进程可篡改，让 Berth 在重启后执行任意命令。

相关：[02](../02-protocols.md)、[03](../03-daemon.md)、[15](../15-agent-signals.md)
