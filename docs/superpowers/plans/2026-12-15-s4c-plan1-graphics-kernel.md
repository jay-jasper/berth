# S4c 计划 1：图片协议的内核 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** term-core 认得 Kitty 图形协议：解析命令、拼分块、管图片与放置的账本、动光标、跟着滚动、该清的时候清、生成应答。像素不进内核——载入交给宿主实现的 `ImageHost`。没有宿主时（默认）图形命令整条忽略、不应答，程序看不出变化。

**Architecture:** `crates/term-core/src/graphics/{mod.rs,command.rs}`。`command.rs` 是纯解析：`G` 之后的控制键 → `Command`（键 → 数值的小表，字符值存成它的 ASCII 码）与 base64 解码后的数据。`mod.rs` 是账本：`Graphics { host, quota, loading, stores: [Store; 2] }`（主屏、备用屏各一份图片与放置），放置的行号相对屏幕顶（负的 = 已经滚进历史）。`Screen` 在 APC 分派、滚动、清屏、切屏、改尺寸、复位这几处调它。

**Spec:** `docs/superpowers/specs/2026-12-14-s4c-kitty-graphics-design.md` 5.2、5.3、5.7、第 6 节「内核」「模糊测试」。行为拿不准时以 kitty 的实测 / 源码行为为准（只看行为，不抄代码：它是 GPL）。

## Global Constraints

- term-core 仍然没有依赖、不做 IO、不 panic。不引入图片解码；zlib、PNG 头、读文件都在宿主里。
- **没有宿主 = 一个字都不答、什么都不存**。
- 应答只有我们自己的固定字符串与程序给的编号（数字），路径、键值不回显。没有 `i` 也没有 `I` 的命令不应答；`q=1` 不答成功，`q=2` 都不答。
- 有上限的东西：一条 `G` 命令 1 MiB（别的 APC 仍是 4096）；一张图拼起来的数据 64 MiB；图片总字节数（宿主报的占用，另加每张 1 KiB 的账）256 MiB；图片 4096 张、放置 1024 个；一个放置占的行、列各不超过 1024。
- 没做的（动画、共享内存、占位符、相对放置、索引色）答 `EINVAL`，特性查询里不出现。特性查询报的与实际接受的一致，由测试逐键核对。
- 文件传输按宿主说的开不开（默认关）：关着时 `t=f` / `t=t` 答 `EBADF:Failed to read image file`，与读不到一样。

## Review Focus

1. 宿主手里的图与账本一致：每次 `load` 成功的句柄最后都恰好 `free` 一次（替换、删除、淘汰、清屏、复位、关掉宿主、查询、载入后放置失败）。
2. 分块：被别的命令打断、被删除打断、每块带 `=`、重复全部键的客户端、超限。
3. 放置跟着滚动：整屏、上下边距、左右边距、IL / DL、RI、历史淘汰、resize、备用屏。
4. CPU 与内存放大：很多小图、很多放置配大量换行、巨大的 `r`。
5. 应答有没有可能把程序给的字节带回去；该答的是否当场答（排在后面的 DA1 之前）。

---

### Task 1: 解析器放宽 `G` 命令的上限、命令解析
- [ ] `MAX_APC_GRAPHICS = 1 MiB`；超限时 `Perform::apc_overflow()`（默认不做事）；长字符串用完把缓冲收小。
- [ ] `command.rs`：控制键表、base64（从 `osc.rs` 挪出来共用）、应答的格式化。表驱动测试取规范里的例子。

### Task 2: 载入、查询、编号、配额
- [ ] `ImageHost` trait、`LoadRequest`、`ImageError`；`t` / `T` / `q` / 特性查询；分块；同编号替换；`I` 分配编号；淘汰顺序。测试用假宿主（`tests/graphics.rs`）。

### Task 3: 放置、光标、删除
- [ ] 占格计算、源矩形、偏移、z、`C=1`、放不下时上滚；`a=d` 的全部变体。

### Task 4: 与屏幕的其他操作
- [ ] 滚动、局部滚动、ED 2 / 3、RIS、切屏、resize、历史淘汰；`TermEngine::images()` 给出可见的放置。

### Task 5: 模糊测试、文档、终审
- [ ] 终端目标接上假宿主（载入结果由输入决定），不变量加「放置都指向存在的图、账本 = 宿主手里的」；10 分钟。docs/01 标出内核已有、还没接上；推送、CI、opus 终审。
