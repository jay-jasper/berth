# 13 风险与待决项

状态：设计。严重度和概率是主观判断（估算）。

## 1. 风险登记表

| # | 风险 | 为什么 | 缓解 | 严重度 |
|---|---|---|---|---|
| R1 | 全自研：兼容性长尾拖垮进度 | Unicode 宽度、重排、查询应答、各种 TUI 怪癖；Ghostty 从开工到 1.0 约两年（已确认） | P0 起建回放语料库，按真实频率排序实现序列；用现成内核做离线差分 oracle；严格执行砍掉清单 | 高 |
| R2 | 全自研：IME 和文本输入出错 | 中文用户每天要用，出一次错就会弃用；三个平台是三套完全不同的输入法接口 | P0 三平台 spike 先打通 IME；真正的文本编辑交给 nsh 的 Input；三平台 IME 手测矩阵 | 高 |
| R3 | 全自研：渲染质量 | 字体回退、emoji、gamma、字形对齐，用户一眼就能看出差别 | 各平台走系统字体栈；三后端渲染金样；与各平台主流终端截图并排对比 | 中 |
| R4 | 全自研：无障碍缺失 | 自绘画布默认对 VoiceOver、讲述人、Orca 读屏器不可见 | P0 给出最小无障碍文本，P3 三平台补齐（AX、UIA、GtkAccessibleText） | 中 |
| R5 | 全自研：安全 | OSC 7577 恢复、OSC 52 读剪贴板、粘贴注入；不做 token MAC 校验时，`cat` 一个恶意日志就可能让终端在重启后执行任意命令（已确认，原方案审核） | 7577 严格按规范做 MAC 与 trust 校验（[02](02-protocols.md)）；52 默认只写；bracketed paste 强制 | 高 |
| R6 | nsh 太年轻 | 建仓约 7 周，API 每周在变；非 mac 后端的焦点、按键、resize 边界情况更可能有 bug；许可证字段不一致（README Apache-2.0，GitHub 显示 NOASSERTION） | 锁定 rev 并 vendor；`ShellHost` 接口；准备 fork；问题提上游 PR；向上游确认许可证 | 高 |
| R7 | 跨平台：Wayland / X11 碎片化 | GNOME、KDE、sway、Hyprland 行为不一；weston 不支持 text-input-v3（已确认）；分数缩放、dmabuf 格式修饰符、NVIDIA 驱动各有坑；GraphicsOffload 只在 Wayland 生效（已确认） | CI 跑 X11 + 无头 Wayland；手测固定 GNOME Wayland、KDE Wayland、X11 三档；dmabuf 不行自动退回回读；只承诺主流发行版 | 高 |
| R8 | 跨平台：Windows IME 和 ConPTY | IMM32 与 TSF 两套接口，新版微软拼音走 TSF；系统 conpty 版本参差；win32-input-mode、resize 重绘、Kitty 键盘协议能否穿透都要验证 | 随包带 ConPTY；spike 用 IMM32、v1 换 TSF；ConPTY 回放语料；Windows 手测矩阵 | 高 |
| R9 | 跨平台：nsh 非 mac 后端不成熟 | Windows 子 HWND 有 airspace，外壳快捷键看不到子窗口的按键；Linux 没有组合让路，GPU 内容只能纹理交接；文档列出 UIA、AT-SPI 缺口 | `ShellHost` 契约测试三平台都跑；问题优先提上游 PR；每个平台留纯原生外壳替换预案 | 高 |
| R10 | 跨平台：打包与沙箱 | macOS 公证、Windows 签名与 SmartScreen、Linux 多种包格式；Flatpak 沙箱里不能直接起宿主 shell | P3 再做签名；Linux 先出 deb、rpm、AppImage，Flatpak 往后放 | 中 |
| R11 | 与现成产品同质化 | herdr-app、Rex、cmux、Orca 都在做 agent 状态加复用器；herdr-app 已是 Rust + GPUI + 守护进程 | 集中做 Last-Turn Diff、原生 Review、回传 agent 的闭环，以及自研内核为 agent 做的定制（语义块、状态、脱敏 capture）；兼容 hooks 与 OSC 7501 | 中 |
| R12 | Git 基线和进程回收的数据安全 | 游离对象两周后被 prune；密钥写进 `.git/objects`；macOS 孤儿进程（已确认） | 影子仓库 + ref 钉住；排除规则；进程树轮询加环境变量标签（[03](03-daemon.md)、[04](04-git-engine.md)） | 高 |
| R13 | OSC 7501/7577 是新近的厂商协议 | 2026 年 10–12 月连续修订（7577 已到 0.6，7501 到 0.4），可能继续变；不属于 ECMA 或 xterm 标准（已确认） | 实现按版本号隔离，跟踪修订历史；`need` 机制与未知 key 忽略保证向前兼容；协议层加兼容测试 | 中 |
| R14 | 人力与工期 | 1–3 人做全自研三平台，任何一项卡住都会拖慢全局 | 每阶段可测的验收门槛；卡住超过两周就砍功能，不砍质量；里程碑检查点（[12](12-roadmap.md)） | 高 |
| R15 | 性能口径被误读 | 光子延迟、解析吞吐、内存目标之前被混用 | 红线表只用软件内指标并分开定义（[11](11-testing-perf.md)）；每个数字带标注 | 低 |

## 2. 待决项（需要项目负责人拍板）

| # | 问题 | 影响 | 倾向（设计建议） |
|---|---|---|---|
| Q1 | **Windows 的 airspace 怎么处理？** v1 接受子 HWND 的 airspace（用独立 popup 窗口规避），还是投入给 nsh 上游做 DComp visual 的键盘/IME/UIA 支持，还是 Windows 一开始就用纯 Win32 外壳？ | 决定 Windows 体验上限和工期（上游 PR 的节奏不受我们控制） | 先接受 airspace 进 P0 spike 实测遮挡范围，同时向上游提 issue/PR；`ShellHost` 保证可换 |
| Q2 | **Linux 的「一等公民」范围**：Wayland 与 X11 都承诺吗？哪些发行版和桌面环境？NVIDIA 专有驱动是否在支持范围？Flatpak 何时做？ | 决定测试矩阵和 dmabuf/回读的取舍 | 承诺 GNOME Wayland、KDE Wayland、X11 三档；NVIDIA 专有驱动纳入 spike；Flatpak 之后 |
| Q3 | **三平台是同时发布，还是错峰（先 macOS + Windows，Linux 稍后）？** 「同等」是指设计同等还是发布同时？ | 直接决定 8–11 个月估算是否成立，以及团队规模 | 设计与 CI 三平台同时进行，首个对外版本可按 spike 结果错峰 |
| Q4 | 是否允许**测试期的差分对照**使用现成内核（alacritty_terminal、libghostty-vt）作为离线 oracle，且不进产品依赖图？ | 影响 term-core 的验证效率 | 允许，隔离在 `tools/oracle`，用依赖检查把关 |
| Q5 | OSC 7577 恢复记录里的 **argv 可能含秘密**：明文存 SQLite（0600/ACL）还是接入系统钥匙串？ | 安全与实现复杂度 | 首版 0600 + 可选「不保存含疑似秘密的命令」；钥匙串之后 |
| Q6 | **许可证**：本仓库暂无 LICENSE；nsh 的许可证字段需向上游确认。是否开源、用什么许可证？ | 依赖和分发策略 | 由项目负责人决定后补 LICENSE |
| Q7 | Windows/Linux 的**外壳快捷键前缀**用 Ctrl+Shift 还是 tmux 式前缀键？ | 与用 Kitty 协议的程序是否冲突 | 默认 Ctrl+Shift，可配置，前缀键作可选项 |
| Q8 | **名称冲突**：crates.io 已有 `berth` crate，GitHub 有同名的 `xinghelee/Berth`（macOS SSH/终端应用）；是否需要副标题、改名或做正式的商标与域名检索？（[ADR-0006](decisions/ADR-0006-project-name-berth.md)） | 影响发布渠道与品牌 | 开发期不受影响；对外发布前做正式检索 |
