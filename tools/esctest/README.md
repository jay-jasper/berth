# esctest2

[esctest2](https://github.com/ThomasDickey/esctest2) 是一套自动判定的终端一致性用例：它发转义序列，再用查询把终端的状态读回来比对
（光标位置、文字区大小、一块矩形区域的校验和……），以「没有 bug 的 xterm」为准。设计见 [docs/11](../../docs/11-testing-perf.md) 第 1 节。

```sh
tools/esctest/run.sh                    # 全部用例，与基线比
tools/esctest/run.sh --update           # 把新通过的写进基线
tools/esctest/run.sh --include 'CUP'    # 只跑一类，看日志：target/esctest/log.txt
```

- esctest2 不入库（GPL，也不是我们的代码）：按 `run.sh` 里固定的提交拉到 `target/esctest2`，需要 `git` 与 `python3`。
- 「终端」是 `berth-rec serve`：程序跑在 PTY 里，输出喂给 term-core，应答只来自 term-core 的 `take_replies`。
- `baseline.txt` 是棘轮：里面的用例以后不许再失败。通过率按 esctest2 自己的全部用例算（包括它标成「xterm 自己也不过」
  和「跳过」的），不排除任何用例。

## 它依赖哪些查询

几乎每个用例都要先问终端：文字区多大（`CSI 18 t`）、光标在哪（`CSI 6 n`）、某块区域的内容是什么
（DECRQCRA，`CSI … * y` 的矩形校验和）。这几个查询答不上，用例在起步就超时——所以它们要先于别的屏幕操作实现。
