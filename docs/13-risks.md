# 13 风险与待决项

状态：设计。严重度和概率是主观判断（估算）。2026-12-06 设计评审后更新（[reviews/2026-12-06](reviews/2026-12-06-design-review.md)）。

## 1. 风险登记表

| # | 风险 | 为什么 | 缓解 | 严重度 |
|---|---|---|---|---|
| R1 | 全自研：兼容性长尾拖垮进度 | Unicode 宽度、重排、查询应答、各种 TUI 怪癖；Ghostty 从开工到 1.0 约两年（已确认） | P0 起建回放语料库，P1 起 `berth attach` 自用持续产出真实语料；离线差分 oracle（已允许）；按真实频率排序实现序列；严格执行砍掉清单；自研终端成熟前用 attach 过渡（[ADR-0012](decisions/ADR-0012-passthrough-attach-value-first.md)） | 高 |
| R2 | 全自研：IME 和文本输入出错 | 中文用户每天要用，出一次错就会弃用；三个平台是三套完全不同的输入法接口；Windows 上 nsh 的 Input 也是 IMM32 自研编辑器，不是系统控件 | P0 三平台 spike 先打通 IME（终端画布与 nsh Input 都测）；真正的文本编辑交给 nsh 的 Input，Windows 不通过时退到 RichEdit；三平台 IME 手测矩阵 | 高 |
| R3 | 全自研：渲染质量 | 字体回退、emoji、gamma、字形对齐，用户一眼就能看出差别 | 各平台走系统字体栈；三后端渲染金样；与各平台主流终端截图并排对比 | 中 |
| R4 | 全自研：无障碍缺失 | 自绘画布默认对 VoiceOver、讲述人、Orca 读屏器不可见 | P0 给出最小无障碍文本，P3 三平台基础支持，P4 补齐（AX、UIA、GtkAccessibleText） | 中 |
| R5 | 全自研：安全 | OSC 7577 恢复、OSC 52 读剪贴板、OSC 8 链接、粘贴注入；不做 token MAC 校验时，`cat` 一个恶意日志就可能让终端在重启后执行任意命令（已确认，OSC 7577 规范的威胁模型，见 [02](02-protocols.md) 第 3.3 节） | 7577 严格按规范做 MAC 与 trust 校验，恢复前用户确认（[02](02-protocols.md)）；52 默认只写；OSC 8 协议白名单；bracketed paste 强制；输入类消息永不落盘（[ADR-0008](decisions/ADR-0008-state-layers.md)） | 高 |
| R6 | nsh 太年轻 | 建仓约 7 周，API 每周在变；非 mac 后端的焦点、按键、resize 边界情况更可能有 bug；许可证已核对为 Apache-2.0（Q6） | 锁定 rev 并 vendor；业务 UI 拆成 `berth-ui-model` + 薄视图，换外壳只重写视图层；明确的放弃触发条件（[06](06-shell-nsh.md) 第 4.1 节）；问题提上游 PR | 高 |
| R7 | 跨平台：Wayland / X11 碎片化 | GNOME、KDE、sway、Hyprland 行为不一；weston 不支持 text-input-v3（已确认）；分数缩放、dmabuf 格式修饰符、NVIDIA 驱动各有坑；GraphicsOffload 只在 Wayland 生效（已确认） | CI 跑 X11 + 无头 Wayland；手测固定 GNOME Wayland、KDE Wayland、X11 三档；P0–P1 先用回读，dmabuf / `GtkGLArea` 在 P2 按实测再定；只承诺主流发行版 | 高 |
| R8 | 跨平台：Windows IME 和 ConPTY | IMM32 与 TSF 两套接口，新版微软拼音走 TSF；系统 conpty 版本参差；win32-input-mode、resize 重绘要验证；Kitty 键盘协议预计穿不过 ConPTY | 最低版本提到 Windows 10 22H2 / Windows 11；随包带 ConPTY；spike 用 IMM32、P4 换 TSF；快捷键不依赖 Kitty 协议；ConPTY 回放语料；Windows 手测矩阵 | 高 |
| R9 | 跨平台：nsh 非 mac 后端不成熟 | Windows 子 HWND 有 airspace，外壳快捷键看不到子窗口的按键；Linux 没有组合让路，GPU 内容只能纹理交接；文档列出 UIA、AT-SPI 缺口 | `ShellHost` 契约测试三平台都跑；问题优先提上游 PR；按触发条件启用原生外壳，只重写视图层 | 高 |
| R10 | 跨平台：打包与沙箱 | macOS 公证、Windows 签名与 SmartScreen、Linux 多种包格式；Flatpak 沙箱里不能直接起宿主 shell | P3 再做签名；Linux 先出 deb、rpm、AppImage，Flatpak 往后放 | 中 |
| R11 | 与现成产品同质化 | herdr-app、Rex、cmux、Orca 都在做 agent 状态加复用器；herdr-app 已是 Rust + GPUI + 守护进程；`berth attach` 也可能把定位拉向 herdr 式「跑在现有终端里」 | 集中做 Last-Turn Diff、原生 Review、回传 agent 的闭环，加上注意力管理（收件箱、Feed），P1 就交付并自用验证（竞品逐项对照见 [research](research/2026-12-06-competitive-research.md)）；attach 明确为过渡与可选，主体验是 Berth 窗口；兼容 hooks 与 OSC 7501 | 中 |
| R12 | Git 基线和进程回收的数据安全 | 游离对象两周后被 prune；密钥写进 `.git/objects`；macOS 孤儿进程（已确认） | 影子仓库（0700）+ ref 钉住；排除规则；以 `berth-pty` 为根的进程树轮询加环境变量标签（[03](03-daemon.md)、[04](04-git-engine.md)） | 高 |
| R13 | OSC 7501/7577 是新近的厂商协议 | 2026 年 10–12 月连续修订（7577 已到 0.6，7501 到 0.4），可能继续变；不属于 ECMA 或 xterm 标准（已确认） | 实现按版本号隔离，跟踪修订历史；`need` 机制与未知 key 忽略保证向前兼容；协议层加兼容测试 | 中 |
| R14 | 人力与工期 | 2 人做全自研三平台，任何一项卡住都会拖慢全局；初稿 8–11 个月偏乐观。实施规划改为 1 人主导 + AI agent（[规格](superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md) 第 0 节），本表与 [12](12-roadmap.md) 的工期不再适用，G1 后用实测重估 | 重估为约 11–14 个月到 MVP（竞品调研后纳入注意力管理等功能），P1 结束（约第 4–5 个月）先自用验证价值；工期吃紧时 P3 的 AI attribution、agent 休眠、声明式布局、PR 状态整体移到 P4；每阶段可测的验收门槛；卡住超过两周就砍功能，不砍质量；里程碑检查点（[12](12-roadmap.md)） | 高 |
| R15 | 性能口径被误读 | 光子延迟、解析吞吐、内存目标之前被混用 | 红线表只用软件内指标并分开定义；内存硬目标只约束滚动区（[11](11-testing-perf.md)）；每个数字带标注 | 低 |
| R16 | agent 信号不可得或会变 | 主流 agent 可能不发 OSC 7501；hook 机制与事件名随 agent 版本变化；状态环与回合 diff 依赖这些信号 | P0 信号调研（[15](15-agent-signals.md)）；回合边界默认只认 hook，7501 只作参考（[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)）；每个 agent 一个适配器并跟踪版本；无 hook 时如实标注「精度低」 | 高 |
| R17 | 无 GPU 或驱动异常的环境 | 虚拟机、远程桌面、没有 Vulkan 驱动的 Linux；wgpu 后端初始化失败就没有画面 | 自动回退到软件后端（WARP、llvmpipe、wgpu GL）；`berth doctor` 报告；软件后端下不承诺延迟目标；`berth attach` 作为最后退路 | 中 |
| R18 | daemon 与持有进程的协议稳定性 | `berth-pty` 要长期运行、跨 daemon 版本；协议一旦不兼容，升级 daemon 会连不上老 pane | `berth-pty` 协议单独版本化、保持极小；daemon 同时支持近几个持有进程协议版本；存活测试进 CI（[11](11-testing-perf.md)） | 中 |
| R19 | Feed 依赖的阻塞 hook 不可得 | 「在侧栏批准权限」要求 agent 的 hook 能阻塞并接受外部决定；cmux 的调研显示 Claude Code 可以、Codex 的计划与提问进不了 Feed（已确认）；agent 改版可能破坏 | P0 信号调研逐个确认；不支持的 agent 只进收件箱、不显示回应按钮；Feed 永远带超时、超时交还 agent 自己的提示（[ADR-0013](decisions/ADR-0013-attention-inbox-feed.md)） | 中 |
| R20 | 恢复与自动执行的安全 | 原生 resume、detect 规则、仓库 `berth.toml` 命令都会让 Berth 自动执行命令；被篡改的记录或仓库配置可能导致任意命令执行 | 签名的命令前缀批准（绑定 cwd 与环境变量，密钥放系统钥匙串），socket 侧不能自行批准（[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）；仓库命令按哈希审批（[04](04-git-engine.md) 第 2.1 节）；敏感环境变量不保存 | 高 |
| R21 | 功能面扩大拖慢核心 | 竞品调研后纳入了注意力、审查增强、恢复、端口、PR、布局等 20 多项，P1–P3 工期增加约 1–2 个月 | 分档执行，P3 的非核心项可整体移到 P4（[12](12-roadmap.md)）；里程碑检查点按自用反馈收缩范围 | 中 |

## 2. 待决项与已决项

| # | 问题 | 影响 | 状态 / 结论 |
|---|---|---|---|
| Q1 | **Windows 的 airspace 怎么处理？** v1 接受子 HWND 的 airspace（用独立 popup 窗口规避），还是投入给 nsh 上游做 DComp visual 的键盘/IME/UIA 支持，还是 Windows 一开始就用纯 Win32 外壳？ | 决定 Windows 体验上限和工期（上游 PR 的节奏不受我们控制） | 待决。倾向：先接受 airspace 进 P0 spike 实测遮挡范围，同时向上游提 issue/PR；按 [06](06-shell-nsh.md) 第 4.1 节的触发条件判断 |
| Q2 | **Linux 的「一等公民」范围**：Wayland 与 X11 都承诺吗？哪些发行版和桌面环境？NVIDIA 专有驱动是否在支持范围？Flatpak 何时做？ | 决定测试矩阵 | 待决。倾向：承诺 GNOME Wayland、KDE Wayland、X11 三档；NVIDIA 专有驱动纳入 spike；Flatpak 之后 |
| Q3 | **三平台是同时发布，还是错峰？** | 工期与团队规模 | **已决（2026-12-06）**：设计与 CI 三平台同时进行；首个对外版本按 P0 与 P3 结果错开发布平台 |
| Q4 | 是否允许**测试期的差分对照**使用现成内核作为离线 oracle？ | term-core 的验证效率；回放测试的正确性基准 | **已决（2026-12-06）**：允许，隔离在 `tools/oracle`，`cargo deny` 把关，不进产品依赖图 |
| Q5 | OSC 7577 恢复记录里的 **argv 可能含秘密**：明文存 SQLite（0600/ACL）还是接入系统钥匙串？ | 安全与实现复杂度 | 待决。倾向：首版 0600 + 可选「不保存含疑似秘密的命令」；钥匙串之后 |
| Q6 | **许可证**：本仓库暂无 LICENSE；是否开源、用什么许可证？ | 依赖和分发策略 | Berth 自己的许可证待项目负责人决定。nsh：已核对（2026-12-06）：仓库根 `Cargo.toml` 写明 `license = "Apache-2.0"`，根目录有 `LICENSE-APACHE`；GitHub 的许可证字段显示 NOASSERTION，很可能只是因为该文件在标准文本之前多了一段版权声明、自动识别不出来。结论：按 Apache-2.0 使用，vendor 时逐 crate 复核；向上游提 issue 是可选项，不阻塞里程碑 |
| Q7 | Windows/Linux 的**外壳快捷键前缀**用 Ctrl+Shift 还是 tmux 式前缀键？ | 与用 Kitty 协议的程序是否冲突 | 待决。倾向：默认 Ctrl+Shift，可配置，前缀键作可选项 |
| Q8 | **名称冲突**：crates.io 已有 `berth` crate，GitHub 有同名的 `xinghelee/Berth`；是否需要副标题、改名或正式检索？（[ADR-0006](decisions/ADR-0006-project-name-berth.md)） | 影响发布渠道与品牌 | 待决。倾向：开发期不受影响；对外发布前做正式检索 |
| Q9 | **Windows 最低版本** | ConPTY、TSF、Job Object 的测试矩阵 | **已决（2026-12-06）**：Windows 10 22H2（build 19045）与 Windows 11 |
