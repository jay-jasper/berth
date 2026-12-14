# 对照工具

把同一段录制（`.berthrec`）喂给 term-core 和一个现成的终端内核（`alacritty_terminal`），在同一组检查点上比对屏幕。
设计见 [docs/11](../../docs/11-testing-perf.md) 第 1.2 节。

这是一个**独立的 cargo 工程**：不是工作区成员，有自己的 `Cargo.lock`。产品的 crate 不依赖别人的终端内核
（[ADR-0002](../../docs/decisions/)，工作区的 `cargo deny` 禁用清单管着），对照内核只在这里出现。

```sh
cd tools/oracle
cargo run -- compare ../../corpus            # 逐段比对；有没看过的差异时非零退出
cargo run -- compare ../../corpus --verbose  # 连同已有结论的差异一起列出
cargo run -- ../../corpus/raw/01-sgr.berthrec   # 只看对照内核回放出来的屏幕
```

两边不一致时，以规范（xterm 的 ctlseqs、各协议的文档）和人的判断定是谁错，结论写进
[`corpus/verdicts.toml`](../../corpus/verdicts.toml)。对照内核不是标准答案：它不支持的东西（比如模式 47）、
它自己的选择（比如把制表符存在单元格里）都会造成差异。

适配层做的归一化（不算差异）：

- 单元格里的制表符当空格（alacritty 把制表符本身存在格子里，供复制用）。
- 看屏幕、改尺寸之前先结束 alacritty 的同步输出缓冲（DEC 2026）：它在同步期间把字节攒着不处理，
  term-core 是边收边改网格的，两边要在同样多的字节已经生效的状态下比。
- 表头的模式里 `mok=`（modifyOtherKeys）、`mouse-enc=urxvt`、`reverse`（整屏反显）、`blink`（`?12` 的光标闪烁）
  从 term-core 一边去掉：alacritty 没有这几个概念。
- 单元格属性里的 `blink`（闪烁）与 `overline`（上划线）从 term-core 一边去掉：alacritty 不记这两个。
  去掉发生在合并属性区间之前，所以两边的区间划分仍然可比。

## 结论怎么写

`compare` 报出一处没有结论的差异时，会打印那个检查点的指纹，例如 `写进 diffs："3:a80a523a"`。看过、
判断了谁对之后，在 `corpus/verdicts.toml` 里加一条（或者把这一项加进同一个原因的那条的 `diffs`）。
指纹是差异内容的摘要：同一个检查点上的差异以后变了——多一处、少一处、内容不同——指纹就对不上，
`compare` 会当成没有结论的差异重新报出来。这样一条旧结论盖不住新出现的问题。

## 依赖变了之后

这个工程有自己的 `Cargo.lock`。工作区里 `berth-rec`、`term-core`、`berth-pty` 的依赖变了之后，CI 里带
`--locked` 的步骤会失败；在这个目录下跑一次 `cargo update --workspace`，把锁文件一起提交（`fuzz/` 同理）。
