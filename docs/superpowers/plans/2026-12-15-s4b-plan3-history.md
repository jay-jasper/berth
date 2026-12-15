# S4b 计划 3：成块的滚动历史 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 滚动平摊下来不分配；5 万行 × 120 列 ≤ 16 MiB；按实际字节封顶。行为不变（除了：默认上限 16 MiB，超了整块丢）。

**Spec:** `docs/superpowers/specs/2026-12-15-s4b-data-structures-design.md` 5.3、5.4、5.6。

## 与规格的出入

不做 Page / PageList：历史改成成块的紧凑行就达到全部数字目标，`Grid` 与它的使用者一行不用动。见规格 5.4 的「落地」。

## Review Focus

1. 存进去再取出来逐格相同：宽字符、簇、行尾带背景的空白、长度表省掉的判断。
2. 字节的账：关块、取回、淘汰、清空之后 `bytes()` 等于各块之和，任何时候不超上限；很小的上限、比上限还大的一行。
3. 编号与偏移的范围：画笔 16 位、偏移 32 位、一行最多 1024 格。
4. 取回（窗口变高）之后接着写；`first` 的连续性。
5. 图片裁剪：反复滚动、上下同时裁、源矩形的舍入、没编号的图在裁没之后的回收。

### Task 1: `history.rs` 换成块
### Task 2: 局部滚动里图片的裁剪
### Task 3: 基准、对照、文档、终审
