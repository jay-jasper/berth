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

适配层做的归一化（不算差异）：单元格里的制表符当空格。
