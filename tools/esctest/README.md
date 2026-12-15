# esctest2

[esctest2](https://github.com/ThomasDickey/esctest2) 是一套自动判定的终端一致性用例：它发转义序列，再用查询把终端的状态读回来比对
（光标位置、文字区大小、一块矩形区域的校验和……），以「没有 bug 的 xterm」为准。设计见 [docs/11](../../docs/11-testing-perf.md) 第 1 节。

```sh
tools/esctest/run.sh                    # 全部用例，与基线比
tools/esctest/run.sh --update           # 把新通过的写进基线
tools/esctest/run.sh --include 'CUP'    # 只跑一类，看日志：target/esctest/log.txt
ESCTEST_LOG=target/esctest/log.txt tools/esctest/run.sh   # 不重跑，只把已有的日志再评判一遍
```

环境变量：`ESCTEST_TIMEOUT`（等一个应答的秒数，默认 0.2；CI 用 0.5）、`ESCTEST_LIMIT`（整轮的时限，默认 1500 秒）、
`BERTH_REC`（用哪个 `berth-rec`，默认现编一个）。

- esctest2 不入库（GPL，也不是我们的代码）：按 `run.sh` 里固定的提交拉到 `target/esctest2`，需要 `git` 与 `python3`。
- 「终端」是 `berth-rec serve`：程序跑在 PTY 里，输出喂给 term-core，应答只来自 term-core 的 `take_replies`。
- `baseline.txt` 是棘轮：里面的用例以后不许再失败。通过率按 esctest2 自己的全部用例算（包括它标成「xterm 自己也不过」
  和「跳过」的），不排除任何用例。

## 以什么为准，哪里是盲区

- `run.sh` 把 `--expected-terminal=xterm --xterm-version=413` 写死：期望按这个版本及以后的 xterm 来
  （矩形校验和把空格与没写过的格都算成空格、不取负；反向折行用新的模式；边距的光标规则是新的）。
  这个数定下来就不随便动。
- esctest2 里有 26 个用例标着「xterm 自己有 bug」（`knownBug(terminal="xterm")`）、18 个要 xterm 打开某个选项才跑
  （`optionRequired`）。前一种，term-core 做对了反而被记成失败（「本该失败」），做错了记成「按预期失败」，
  两种都进不了基线——这 44 个用例对我们是盲区，通过率的分母里有它们，分子里永远没有。它们测的行为靠
  回放语料和单元测试来管。
- 会动窗口的操作（`CSI t` 里的移动、缩放、最小化）term-core 不做；等支持了「报告类」的窗口查询之后，
  看要不要加 `--options xtermWinopsEnabled` 把那一批用例打开。

## 有意不做的类别

这些类别的用例不会通过，是决定，不是遗漏（改了决定就从这里划掉）：

| 类别 | 用例数（约） | 为什么 |
|---|---|---|
| 矩形与列操作（DECFRA / DECCRA / DECERA / DECSERA / DECCARA / DECRARA / DECIC / DECDC / DECFI / DECBI） | 87 | S4 规格写的范围之外 |
| 左右边距（DECLRMM / DECSLRM），以及各种操作在左右边距下的行为 | 53 | 同上 |
| 会动窗口的窗口操作（移动、缩放、最小化、全屏） | 20 多 | 窗口归窗口层管，程序不能动它 |
| 反向折行（模式 45 / 1045） | 9 | 极少用 |
| 80 / 132 列切换（DECCOLM、模式 40）、一致性级别的模拟（DECSCL 的级别） | 5 | 尺寸由窗口定；现代终端都不模拟级别 |
| DECRQM 里要求「可切换」而我们没实现的模式（KAM、SRM、DECSCLM、DECPFF、DECPEX、DECNRCM……） | 9 | 没实现的模式不报成可切换 |
| 设备身份（DATests、DA2Tests）：期望 xterm 的 VT525 全套属性（132 列、打印机、定位器、矩形编辑……）与类别 64 | 4 | 没有的能力不声称；DA2 报 `>1;277;0` |
| DECRQSS 里没实现的设置（左右边距、每页行数、状态行等），以及期望一致性级别报 65 | 6 | 答「无效」；级别报的和 DA1 一致（62） |
| 标题报告（`CSI 20 t` / `21 t`）与靠它读回的标题栈用例 | 10 | 把程序写进来的文字送回输入是注入面，不答 |

## 从基线里删掉过的用例

基线只增不减，只有一种例外：一个用例以前通过是因为我们**缺**某个功能，补上功能之后它如实地不过了，
而让它重新通过的办法是我们决定不做的事。这种用例从基线里手工删掉，并记在这里（脚本不会自动删）。

| 用例 | 什么时候 | 为什么 |
|---|---|---|
| `DECSCLTests.test_DECSCL_Level2DoesntSupportDECRQM` | S4a 计划 2（实现 DECRQM 时） | 它把终端切到 VT200 级别（DECSCL），期望 DECRQM 不被应答。以前通过只是因为我们根本不答 DECRQM。要它通过得模拟 VT 的一致性级别、在低级别下故意装作不认识新序列——现代终端都不做，没有程序依赖它 |
| `DECSCLTests.test_DSCSCL_Level3_SupportsDECRQMDoesntSupportDECSLRM` | S4a 计划 6（实现左右边距时） | 同上一条的道理：它把终端切到 VT300 级别，期望 DECSLRM（VT400 才有）不起作用。以前通过只是因为我们根本没有左右边距。不模拟一致性级别 |

## 它依赖哪些查询

几乎每个用例都要先问终端：文字区多大（`CSI 18 t`）、光标在哪（`CSI 6 n`）、某块区域的内容是什么
（DECRQCRA，`CSI … * y` 的矩形校验和）。这几个查询答不上，用例在起步就超时——所以它们要先于别的屏幕操作实现。
