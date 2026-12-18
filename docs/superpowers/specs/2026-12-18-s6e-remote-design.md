# S6e：远端 设计

- 日期：2026-12-18
- 状态：已批准（2026-12-18，第 7 节四项都按建议）
- 上游：[S6 总规格](2026-12-18-s6-mvp-design.md)；[docs/08](../../08-protocol-transport.md) 第 4.1 节（proxy 模式）、第 2 节（断线追平）、第 5 节（多个 daemon）。

## 1. 现状（2026-12-18 核对代码）

- 只连本机：窗口、`berth` 命令都经本机的 Unix socket / 命名管道连本机 daemon（`berth-client` 的 `Client::connect`）。
- 断线追平已经有：`Client::connect_resume` 带着上次的快照重连，daemon 按 `(instance, epoch)` 补发差的部分（S1b）。窗口在本机 daemon 重启后用它。
- 协议本身与传输无关：帧格式一样，换一条字节流就能跑。
- 窗口只有一个模型（`AppModel`），所有窗口共用一个 daemon。
- 远端（SSH）在 docs/08 第 4.1 节有设计，没有代码。

## 2. 目标

1. 在一台远端机器（开发机、云主机）上跑着的 pane，能在本机的 Berth 窗口里用：看、打字、选区、查找、交给 agent，和本机的一样。
2. 连法：`ssh <host> berth daemon proxy --stdio`。proxy 不存状态，只把 stdin/stdout 和远端本机的 daemon 接起来；远端 daemon 没在跑就先拉起来。
3. 断线（网断、合上笔记本）后自动重连，接着用：pane 一直在远端跑，回来时画面追平，不重放。
4. 认证、加密全交给 SSH：远端 daemon 不开端口、不做自己的鉴权。

## 3. 不做

- 端口转发（`berth forward`）、远端 pane 的端口点开（P4）：远端窗口里端口照样列出，点了只提示「这是远端机器上的端口」。
- 自动往远端装 Berth：v1 由用户自己在远端装好同一个主版本；主版本不同拒绝连接并说清楚（已有）。
- 一个窗口里混着本机和远端的 pane、跨机器的分屏。
- 远端的帧压缩（zstd）：先用 SSH 自己的压缩。
- 手机伴侣端、QUIC。

## 4. 反目标

- 不改协议的语义：远端连接和本机连接说的是同一套帧（docs/08）。
- 不在本机或远端保存密码、密钥：全用用户的 `ssh` 配置（`~/.ssh/config`、agent、已知主机）。
- 不默默降级：连不上、版本不对、远端没装 Berth，都在窗口里说清楚原因与下一步。

## 5. 做法

### 5.1 proxy（远端那一侧）

- `berth daemon proxy --stdio`：确保本机（对远端来说）daemon 在跑（已有的自动拉起），连上它的 socket，然后在 stdin/stdout 与 socket 之间双向搬字节，任何一边关了就退出。不解析帧。
- 远端 daemon 怎么活下去：
  - 拉起时脱离会话（已有的 `spawn_detached`），SSH 断了 daemon 与各 pane 照常跑。
  - Linux 上 systemd 的 `KillUserProcesses` 在用户全部退出登录后会清掉用户进程：proxy 检查 `loginctl show-user` 的 `Linger`，没开的话在握手后告诉窗口，窗口显示「远端没开 linger：退出登录后 pane 会被清掉，可以运行 `loginctl enable-linger`」（决定 3）。

### 5.2 传输（本机那一侧）

- `berth-client` 的连接从「一条本机 socket」改成「一条字节流」：本机 socket，或一个子进程的 stdin/stdout。握手、帧、快照、追平都不变。
- 远端写在配置里（用户自己写，Berth 不改用户的配置）：

  ```toml
  [[remote]]
  name = "dev"
  ssh = "me@devbox"          # 交给 ssh 的目标（可以是 ~/.ssh/config 里的别名）
  # 或者自定义传输：stdin/stdout 就是帧通道（fly、WSL、容器）
  # command = ["fly", "ssh", "console", "-C", "berth daemon proxy --stdio"]
  ```

  `ssh` 的命令行：`ssh -T -o BatchMode=yes -o ServerAliveInterval=15 -o Compression=yes <ssh> berth daemon proxy --stdio`。`BatchMode`：要输密码的连不上，提示用户先配好密钥或 agent（窗口里没有地方输密码）。

### 5.3 窗口（决定 1）

- **一个窗口连一个 daemon**：本机窗口和现在一样；「连接远端…」（命令与快捷键）列出配置里的远端，选一个就开一个新窗口连它。窗口标题与侧栏顶上写着是哪台机器。
- 窗口这边每个 daemon 一份模型（现在的 `AppModel` 原样用），窗口记着自己属于哪一份；新建 pane、交给 agent、Compose、恢复这些都只在同一个 daemon 里。
- 断线：窗口保留最后的画面，顶上一条「与 dev 断开，正在重连…（第 N 次）」，输入不发出去（提示一下）；按 1、2、4、8…最多 30 秒重试；连上后用 `connect_resume` 追平。认证失败、主版本不对、远端没装 Berth 这几种不重试，直接说原因。
- 远端 pane 里的 `berth open`：远端 daemon 把 `OpenUrl` 发给这个窗口，本机按链接的规矩打开；`localhost` / `127.0.0.1` 的地址不开，提示「远端机器上的地址」。远端剪贴板写入（OSC 52）按本机的设置走（和本机 pane 一样）。
- 图片、历史、查找这些大块数据照常一块一块要；远端慢时 daemon 已有的节流照样起作用。

### 5.4 重启后恢复（S6c）、端口（S6d）、PR（S6d）

- 都在 daemon 里，远端 daemon 自己做；窗口只显示。远端的「要不要恢复」在连上远端时问一次。

## 6. 测试

- proxy：测试里起一个 daemon，用「自定义传输」跑本机的 `berth daemon proxy --stdio`（不经 SSH），窗口模型与 `berth-client` 经它连上：新建 pane、打字、截屏都对。三个平台在 CI 上都跑。
- 断线：杀掉 proxy 进程，客户端重连，画面追平、pane 没断；杀掉 daemon 后重连拿到新 instance，按已有的规矩重来。
- 不重试的几种：传输命令马上退出并在 stderr 说了什么（认证失败、找不到 berth）、主版本不对。
- 真的 SSH 到 Linux 机器、linger、合盖断网：实机验收（等有 Linux 机器时）。

## 7. 负责人的决定（2026-12-18：全部按建议）

1. **一个窗口连一个 daemon**（建议），还是一个窗口的侧栏里混着本机与远端（docs/08 第 5 节原设计，ID 加 daemon 前缀）。前者窗口模型基本不动；后者要把模型里所有 pane、worktree、请求都按 daemon 分开，量大很多，放到 P4。
2. **`ssh` 用 `BatchMode=yes`**（建议：要输密码的连不上，提示先配密钥或 agent），还是弹一个终端让用户输密码。窗口里没有安全的输密码的地方。
3. **linger 只检测、提示**（建议），还是 proxy 用 `systemd-run --user` 拉起 daemon 并要求 linger。后者更稳但每个发行版不一样，没有 Linux 机器验证。
4. **压缩交给 SSH**（建议，`-o Compression=yes`），还是协议里做 zstd（docs/08 原设计）。后者要改握手与帧，等实测流量再说。
