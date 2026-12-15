# S4b 计划 1：先量 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一个可重复的基准程序，量出吞吐、分配、内存与热点；按结果定后面三个计划的顺序与目标。没有行为变化。

**Spec:** `docs/superpowers/specs/2026-12-15-s4b-data-structures-design.md` 5.1。

**与规格的一处出入：** 全屏重画的流用合成的（光标定位 + SGR 的整屏），不读 `corpus/` 的录制：读录制要让 term-core 反过来依赖 berth-rec，而它是没有依赖的 crate。

## Global Constraints

- 不加依赖、不改 `src/` 的行为；数字不做 CI 门槛。

### Task 1: 基准程序（`crates/term-core/benches/throughput.rs`）
### Task 2: 剖析，结果写进台账
### Task 3: 按结果改规格（目标、顺序），docs/11 换成实测；CI 上跑一次留个数
