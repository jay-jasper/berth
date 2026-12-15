# S4c 计划 2：图片的 daemon 与协议 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** daemon 实现 `ImageHost`（解压、核对、读文件、按 pane 存字节），屏幕帧带放置表，窗口能把图片字节取回去，PTY 的窗口大小带像素。结束时端到端测试能从 pane 里的 `printf` 一路取到图；真实窗口还不声明能画图（计划 3），所以用户看不出变化。

**Spec:** `docs/superpowers/specs/2026-12-14-s4c-kitty-graphics-design.md` 5.4、5.5、5.7、第 6 节「daemon」「协议」「端到端」。

## 与规格不同的两处（理由）

1. **开关的条件**：规格写「这个 pane 有一个声明能画图的订阅者」。窗口切到别的 pane 就退订，照写的做，切走再切回来图全没了，yazi 一类程序不会重画。改成「**有一个声明过能画图的客户端连着**（不管它现在看哪个 pane）并且知道单元格大小」。单元格大小没上报过的 pane 用最近一次别的 pane 上报的。
2. **取图**：规格写 daemon 分块推、队列紧张时停发。改成窗口逐块拉：`ImageFetch { pane, handle, offset }` → 一条 `ImageData`（不超过 1 MiB）。daemon 不记发送进度，背压由窗口自己控制。

## Global Constraints

- 协议只加不改；旧窗口、旧 daemon、旧持有进程都照常工作。新帧种类 26、27，旧的一端跳过。
- **Windows 上不打开**（ConPTY 会不会透传 APC 没有验证过）：`images` 的开关在 Windows 恒为关，写进已知限制。
- **文件传输默认关**：`berthd` 的环境变量 `BERTH_IMAGE_FILES=1` 才开（设置界面在 S5）。规则照规格 5.4；失败统一是 `ImageError::File`，原因只进日志。
- 单张图解压后不超过 64 MiB；PNG 按 `宽 × 高 × 4` 算（窗口解码要用这么多）。解压边解边限。
- daemon 不解码 PNG。新依赖只有 `miniz_oxide`（已在锁文件里）。

## Review Focus

1. 读文件：符号链接、竞态（检查后被换成管道 / 设备）、敏感目录、临时文件的删除条件、应答与日志。
2. 解压炸弹、尺寸溢出、截断的数据。
3. 开关的时机：客户端断开、daemon 重启、attach 期间、pane 还没连上持有进程。
4. 帧的大小与重发：放置表不变时不重发；取图的越界偏移、不存在的图。
5. 新旧版本的每种组合。

### Task 1: `berthd/src/images.rs`：ImageHost
- [ ] 存储（句柄 → 格式、宽高、字节），解 zlib、核对、PNG 头、读文件。单元测试。
### Task 2: PTY 的像素尺寸
- [ ] 持有进程协议加一种帧（单元格像素）；Unix 的 `TIOCSWINSZ` 带 `ws_xpixel / ws_ypixel`。旧持有进程忽略。
### Task 3: 协议与镜像
- [ ] `Subscribe.images`、快照 / 增量的放置表、`ImageFetch` / `ImageData`；schema 基准；`ScreenMirror::images()`。
### Task 4: daemon 接线
- [ ] 开关、取图、单元格大小；端到端测试。
### Task 5: 收尾
- [ ] docs/01、02（安全约束）、08；全量测试；推送、CI、opus 终审。
