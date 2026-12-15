# S5a 计划 4：配置文件与字号 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一个只读的配置文件管字体、字号、颜色、历史上限与 S5a 的几项策略；快捷键放大、缩小、复位字号。

**Spec:** `docs/superpowers/specs/2026-12-15-s5-daily-terminal-design.md` 6.8。

## 定下的细节

- 解析在 `berth-client::config`（窗口与 daemon 共用）。某一项不合法只丢那一项；整个文件不是合法的 TOML 时全用默认值。每个问题一条
  警告，写明是哪一项（语法错误写行号），窗口显示在侧栏状态行，daemon 记日志。文件最多读 1 MiB。
- `BERTH_CONFIG` 环境变量可以指定别的文件：测试与冒烟用它，不读用户的配置。`serve` 的默认选项不读配置，只有 `berthd` 的 `main` 读。
- 配的字体排在平台默认字体前面：写错了名字也有字可画。
- 窗口：启动时读；每次窗口得到焦点时看修改时间与大小，变了才重读。daemon：启动时读；每次新建 pane 时重读。
- 字号快捷键改的是这个窗口的增量（每次 1 pt），不落盘；总字号夹在 6–72。
- 换了颜色后重新订阅，程序查询颜色（OSC 10 / 11）答的才是新的。

## Review Focus

1. 坏配置：类型不对、越界、超大文件、不是 UTF-8、目录、没有权限、符号链接；警告里不带文件内容。
2. 绝不写这个文件。
3. 热更新：字体、颜色、策略分别在什么时候生效；两个窗口；重读失败时保持什么。
4. 历史上限为 0、很大；daemon 重启后恢复的 pane。
5. 字号变化后的行列数、单元格像素、图片。

### Task 1: 解析
### Task 2: daemon：历史上限、图片文件
### Task 3: 窗口：颜色、字体、策略、字号快捷键
### Task 4: 测试、文档、S5a 收尾与终审
