# S4b 计划 4：整串 ASCII 的快路径 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `Terminal::feed` 纯 ASCII ≥ 150 MiB/s；整屏重画不低于 S4b 之前的 98；解析器不退。行为一点不变。

**Spec:** `docs/superpowers/specs/2026-12-15-s4b-data-structures-design.md` 5.5。

## 做法

- 解析器在 Ground、没有半个 UTF-8 时，把一串可打印 ASCII 整个交给 `Perform::print_ascii`（默认实现逐个调 `print`）。
- `Screen::print_ascii`：不在插入模式、模式 2027 关、字符集是 ASCII 时，按「到行尾为止」一段一段写。**只有一个字符的串走原来的
  `print`**：所以逐字节喂就是慢路径，等价性测试拿它当对照，不用另外的开关。
- 再按剖析结果处理剩下的热点（编码进历史那一段）。

## Review Focus

1. 两条路径逐项相同：网格、光标、待换行、应答、事件、脏行、历史、REP 的「上一个字符」、attach 的残余字节。
2. 段的两头切到宽字符；左右边距、光标在边距外；关了自动换行。
3. 中途状态切换：单次切换字符集（SS2 / SS3）只管第一个字符。

### Task 1: 解析器与 `Screen` 的整串写入，性质测试与新的模糊目标
### Task 2: 剖析，处理剩下的热点
### Task 3: 基准、文档、终审
