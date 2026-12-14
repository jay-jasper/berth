# 回放语料

真实程序的终端录制（`.berthrec`，格式见 [docs/11](../docs/11-testing-perf.md) 第 1.1 节）与期望的屏幕（`.snap`，格式见
`tools/berth-rec/src/snapshot.rs`）。`cargo test -p berth-rec --test corpus` 把每一段回放进 term-core，与 `.snap` 逐字比对。

| 目录 | 内容 |
|---|---|
| `nvim/`、`vim/` | 打开、编辑、分屏、搜索、帮助、语法高亮、折叠、补全…… |
| `less/` | 翻页、搜索、行号、带颜色的文本 |
| `git/` | 合成仓库上的 `log --graph`、`diff`、`show`、带分页器的 `log -p`、`status` |
| `raw/` | 直接打印转义序列的脚本（SGR、光标、擦除、滚动区域、宽字符、备用屏、字符集、查询） |
| `scripts/` | 录制脚本：`<app>/<name>.script` 是一段的按键，`fixtures.sh` 生成输入，`record.sh` 重录 |
| `verdicts.toml` | 与对照内核不一致的地方，逐条的结论 |

## 这里只能放什么

仓库是公开的。入库的录制只能来自**显示合成内容**的程序：输入是 `fixtures.sh` 编出来的文件与仓库，程序不读用户的配置，
环境只有固定的 `TERM` 与 `LANG`。会显示本机信息的程序（`htop` 的进程列表、带用户名与主机名的提示符、agent 的真实会话）
录成 `*.berthrec.local`（已在 `.gitignore`），留在本地用。

重录之后、提交之前，对每个 `.berthrec` 搜一遍自己的用户名、主机名、家目录：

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

录制里有时间与分块，重录的字节不会逐字相同；回放的结果（`.snap`）应该基本一致，有差别就看一眼是不是程序的版本变了。
term-core 在录制时充当终端回答程序的查询，所以它的能力变了之后（比如支持了 Kitty 键盘），想让程序走新的路径就要重录。
