# S4c 计划 3：图片的窗口与渲染 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 窗口把图片画出来：订阅时声明能画，按需取字节，后台解码，上传纹理，按三层画。结束时 `kitten icat`、`chafa -f kitty`、`timg -pk`、`yazi` 在 macOS / Linux 的 Berth 窗口里能用（真机由负责人验收）。

**Spec:** `docs/superpowers/specs/2026-12-14-s4c-kitty-graphics-design.md` 5.6、第 6 节「渲染」「手动验收」。

## 做法

- **取图**（`berth-ui-model/src/images.rs`，纯逻辑）：`ImageLoader` 记着每个句柄在哪一步。`want(pane, 句柄们)` 给出要发的 `ImageFetch`，同时最多取两张；`data(ImageData)` 给出下一块的请求、或者取完的整张。连接断开时全部作废。
- **解码**（`berth-app/src/images.rs`）：后台线程里把 PNG / RGB / RGBA 变成预乘 alpha 的 RGBA8；边长超过设备纹理上限的按整数倍缩小。解不开的记日志，画占位（带边框的灰块）。
- **纹理**（`berth-render/src/images.rs`）：`ImageTextures` 各窗口共用一份，总量 256 MiB；超了先丢最久没画的，**屏幕上正看得见的不丢**（否则取了丢、丢了取）；全都看得见还放不下的，新来的画成占位。
- **画**：复用网格的管线与着色器——图片的绑定组把「彩色图集」换成图片纹理、采样器换成线性的，实例种类就是彩色字形那一种。一帧分三段画：`z < -2³⁰` 的图、背景、`-2³⁰ ≤ z < 0` 的图、光标与文字与线、`z ≥ 0` 的图、预编辑。裁剪在 CPU 上算（矩形与纹理坐标一起裁），限在网格区域里。

## Global Constraints

- 图片数据不可信：解码有内存上限（解码后 64 MiB），不 panic；解码不在 UI 线程。
- 不引入新依赖（`png` 已有）。没有图片时一帧的开销不变。
- 重连后全部重来：句柄只在一个 daemon 进程里不重复。

## Review Focus

1. 取图状态机：断线、图在途中消失、总长度变了、块乱序、看不见了还在取。
2. 纹理的淘汰与占用；取了丢、丢了取的循环。
3. 层次、裁剪、两个窗口字号不同、HiDPI。
4. UI 线程上的大块工作（拷贝、上传）。
5. 解码：各种颜色类型、16 位、隔行、坏文件、超大尺寸。

### Task 1: 取图状态机
### Task 2: 解码
### Task 3: 纹理与三层绘制（GPU 像素测试）
### Task 4: 接线（声明能力、取、解、画）；smoke 里画一张图
### Task 5: 收尾：文档、验收清单、终审
