# 远端自动安装 Berth（P4）

状态：已批准（2026-12-20，三项都按推荐）

## 1. 要解决的事

S6e 的远端要求用户先在远端手动装好同一个主版本的 Berth（[08](../../08-protocol-transport.md) 第 283 行、S6e 规格第 25 行）。
S6f 之后每个 Release 都带着 Linux 远端包，手动装就是「下载、解压、放进 PATH」三步，每次升级还要再来一遍。
目标：在 Mac 上一条命令把同版本的远端包装到远端，以后连它时优先用装好的那份。

## 2. 范围

做：

- `berth remote install <name>`：对一个 `ssh = "…"` 的远端，查它的系统与架构，把匹配的远端包经同一条 SSH 传过去，
  装到 `~/.local/share/berth/bin/<版本>/`（三个可执行文件），跑一次 `--version` 确认。
- 连远端时（窗口与 `berth` 命令都一样）优先跑 `~/.local/share/berth/bin/<本机版本>/berth`，没有时退回 PATH 里的 `berth`。
- 窗口里「远端没装 Berth」「主版本不对」的提示，多一句下一步：`berth remote install dev`。
- dmg 里带上远端包（`Berth.app/Contents/Resources/remote/`），装命令从那里取；开发构建用 `--from <tar.gz>`。
- Release 多出一个 Linux aarch64 musl 远端包（ARM 服务器常见）。

不做：

- `command = [...]` 的远端（不知道怎么经它传文件）：照旧手动装，提示里说清楚。
- 远端是 macOS / Windows：不装，说「只支持 Linux 远端」。
- 连接时不问就自动装：往别人的机器上放可执行文件要用户明确发起。
- 清理远端的旧版本目录、改远端的 PATH 或 shell 启动文件。
- 从网上下载远端包（要处理代理、校验、离线）。

## 3. 设计

### 3.1 装

`berth remote install <name> [--from <tar.gz>]`：

1. 读配置里的 `[[remote]]`；不是 `ssh` 的直接报错。
2. `ssh <同样的选项> <target> uname -sm`：`Linux x86_64` / `Linux aarch64`（`arm64` 也算）之外的报「只支持 Linux 远端」。
3. 找包：`--from` 给的，否则 `<berth 所在目录>/../Resources/remote/berth-<版本>-<arch>-linux.tar.gz`；没有就报错并提示 `--from`。
4. 一条 SSH 把包从 stdin 传过去，远端用 `sh -c` 执行固定脚本：
   在 `~/.local/share/berth/bin/` 下建临时目录、`tar xzf -`、跑 `./berth --version` 必须等于本机版本、`mv` 成 `<版本>/`（已有就先删）。
   失败时删掉临时目录，把远端 stderr 原样给用户。
5. 打印装到了哪里；远端没开 linger 的提示照旧由连接时的握手给。

用的 SSH 选项与连接时相同（`BatchMode=yes` 等），要密码的照旧连不上，先配密钥或 agent。

### 3.2 连

`Remote::argv` 的远端命令从 `berth daemon proxy --stdio` 改成一段固定的 `sh -c '…'`：

```sh
p="$HOME/.local/share/berth/bin/<本机版本>/berth"
[ -x "$p" ] && exec "$p" daemon proxy --stdio
exec berth daemon proxy --stdio
```

用 `sh -c` 包住，远端登录 shell 是 fish 也能跑。只认和本机完全相同版本的那份：升级 Mac 端之后自然退回 PATH 或提示重装。

### 3.3 打包

- `release.yml`：`linux-remote` 改成矩阵（x86_64 与 aarch64，aarch64 用 `ubuntu-24.04-arm` 运行器原生编），
  `macos` job 依赖它，下载两个远端包放进 app 的 `Contents/Resources/remote/` 再签名、做 dmg。
- dmg 大约多出两个远端包的大小（实测后写进 docs/12）。
- `scripts/bundle-macos.sh` 加 `--remote-dir DIR`：把目录里的 `*.tar.gz` 拷进 Resources。

## 4. 测试

- `Remote::argv` 的远端命令：单元测试（版本号嵌进去、引号正确）。
- 装命令：用 `command`-风格的假 ssh（一个脚本把 `ssh … target <cmd>` 改成在本机临时 HOME 下执行），
  端到端跑 `uname`、传包、解包、`--version` 校验、`mv`，以及「包不对版本」「uname 不是 Linux」两个失败。不碰真的 ssh。
- 连接走装好的那份：同样用假 ssh，临时 HOME 下装好后连，确认用的是 `bin/<版本>/berth`。
- Release 试跑一次，dmg 里能看到两个远端包。

## 5. 要你定的

1. **远端包从哪里来**：放进 dmg（推荐，离线可用，app 签名保证包没被换）／ 从 GitHub Release 下载 ／ 只支持 `--from`。
2. **触发方式**：只有 `berth remote install` 命令，窗口里提示这条命令（推荐）／ 窗口里再加一个「装到 dev」按钮。
3. **加不加 Linux aarch64**：加（推荐）／ 先不加。
