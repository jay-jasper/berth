# 回放语料

真实程序的终端录制（`.berthrec`，格式见 [docs/11](../docs/11-testing-perf.md) 第 1.1 节）与期望的屏幕（`.snap`，格式见
`tools/berth-rec/src/snapshot.rs`）。`cargo test -p berth-rec --test corpus` 把每一段回放进 term-core，与 `.snap` 逐字比对。

| 目录 | 内容 |
|---|---|
| `nvim/`、`vim/` | 打开、编辑、分屏、搜索、帮助、语法高亮、折叠、补全…… |
| `less/` | 翻页、搜索、行号、带颜色的文本 |
| `git/` | 合成仓库上的 `log --graph`、`diff`、`show`、带分页器的 `log -p`、`status` |
| `tmux/` | 分屏、缩放、复制模式（不读用户配置，状态栏右边清空：默认是主机名） |
| `fzf/` | 全屏与 `--height` 内嵌两种模式（内嵌要先问光标位置） |
| `bat/` | 语法高亮（`--theme=ansi`）、带分页器 |
| `nano/` | 移动、输入中文、搜索、不存退出 |
| `raw/` | 直接打印转义序列的脚本（SGR、光标、擦除、滚动区域、宽字符、备用屏、字符集、查询、待换行）；分阶段跑，阶段之间有检查点 |
| `scripts/` | 录制脚本：`<app>/<name>.script` 是一段的按键，`fixtures.sh` 生成输入，`record.sh` 重录 |
| `verdicts.toml` | 与对照内核不一致的地方，逐条的结论 |

## 这里只能放什么

仓库是公开的。入库的录制只能来自**显示合成内容**的程序：输入是 `fixtures.sh` 编出来的文件与仓库，程序不读用户的配置，
环境是 `berth-rec script` 给的固定一份（`PATH` 只有系统目录与两个常见的安装位置、`HOME` 指向临时目录、`TERM`、`LANG`、`TZ=UTC`）。录制脚本里 `send` 的字符串先由 `berth-rec` 转义（`\e` 是 ESC 键、`\n` 是换行），要让程序收到反斜杠本身写 `\\`；
程序要正常退出（退出码 0：tmux 在每个 pane 里 `exit`、fzf 用回车选中），不然录制算失败。
会显示本机信息的程序（`htop` 的进程列表、带用户名与主机名的提示符、agent 的真实会话）
录成 `*.berthrec.local`（已在 `.gitignore`），留在本地用。

测试会扫每段录制里有没有本机的路径（`/Users/`、`/home/`、`/private/`、临时目录……）；用户名与主机名测试查不了，
重录之后、提交之前，对每个 `.berthrec` 自己搜一遍：

```sh
for f in $(find corpus -name '*.berthrec'); do
  for pat in "$USER" "$(hostname -s)" "$HOME"; do grep -qaF -- "$pat" "$f" && echo "LEAK: $f ($pat)"; done
done
```

## 重录

```sh
cargo build -p berth-rec
sh corpus/scripts/record.sh          # 或 record.sh nvim 只录一类
BERTH_UPDATE_CORPUS=1 cargo test -p berth-rec --test corpus
```

录制里有时间与分块，重录的字节不会逐字相同；回放的结果（`.snap`）应该基本一致。已知会变的：vim 启动页随机挑的那句标语、
nvim 的「N seconds ago」、检查点的时间与个数（应答到得早晚会改变检查点落在哪）。别的差别就看一眼是不是程序的版本变了。
重录之后跑一次 `cd tools/oracle && cargo run -- compare ../../corpus`：结论的指纹不含时间，内容没变就还对得上。

## 加一段 raw 脚本

`scripts/raw-sh/<name>.sh` 里在每个阶段之间调一次 `p`（等一次回车），`scripts/raw/NN-<name>.script` 里对应地
`send \r`、`until-quiet 250`。一个阶段做一类事——这样出了差异，从检查点的序号就知道是哪一类操作。
`fixtures.sh` 会把它建的目录整个删掉重建，所以只认自己建的目录（里面有 `.berth-corpus-fixtures`）。
term-core 在录制时充当终端回答程序的查询，所以它的能力变了之后（比如支持了 Kitty 键盘），想让程序走新的路径就要重录。
