# 规划审核记录：2026-12-06

- 审核对象：[实施规划与 P0a spike 设计](../superpowers/specs/2026-12-06-berth-plan-and-p0a-spike-design.md)（提交 `c123e54`）与 [P0a 计划 1](../superpowers/plans/2026-12-06-p0a-plan1-skeleton-core.md)（提交 `c84094f`）
- 日期：2026-12-06（迪拜时间）
- 方式：通读 docs/00–16 与全部 ADR；把计划 1 的代码原样物化成工程，在 macOS 上编译、跑测试并加探测；Windows 部分只做交叉类型检查与资料核对，未在 Windows 上运行
- 结果：修订规格与计划 1（Task 1–11 全部重写）；更新 docs/06、12、13、14、15 与 ADR-0003

## 规格层面的决定

| # | 问题 | 结论 | 落地位置 |
|---|---|---|---|
| 1 | 计划顺序与「风险先行」相反：G1 的嵌入验证排在确定性高的 term-core、PTY 之后 | Task 1 完成后立即开始三平台嵌入 spike（计划 2）；计划 1 其余 Task 交给 agent 作后台线 | 规格 2.5.1、计划 1 头部 |
| 2 | 没写 CPU 架构：虚拟机是 ARM64，CI 是 x64 | Windows 虚拟机统一跑 x64 构建（仿真），与 CI 一致，第三方输入法才可测 | 规格第 0 节、2.9 |
| 3 | GUI 客户端骨架（`berth-app` 连 daemon、`berth-ui-model`、侧栏）没有归属 | 新增子项目 S1b | 规格第 1 部分 |
| 4 | 工期沿用 2 人口径；「并行线」没有第二个人 | 写明并行上限；G1 后用实测重估 | 规格第 0 节、docs/13 R14 |
| 5 | P0b 没有最晚期限 | 最晚在 S5 开始前完成 | 规格第 0 节 |
| 6 | `berth attach` 直连持有进程还是经 daemon 转发未定，影响协议的单客户端假设 | S1 规格定案，倾向经 daemon 转发 | 规格第 1 部分 |
| 7 | nsh 许可证被当成需要上游答复的阻塞项 | 已核对为 Apache-2.0（`Cargo.toml` 与 `LICENSE-APACHE`；GitHub 显示 NOASSERTION 很可能是识别问题），不再阻塞 | docs/13 Q6、docs/06、ADR-0003、规格 2.4 |
| 8 | 信号调研只在一种外层终端下录制，结果受外层终端应答影响 | 每个 agent 在支持与不支持 OSC 7501 的两种终端下各录一遍；扫描同时列出查询与应答 | docs/15 第 2 节、计划 1 Task 9–10 |

## 计划 1 原样代码的实测结论

原样可编译，自带测试全过，clippy 无警告；`cargo fmt --check` 不通过。测试没有覆盖到的缺陷（均已在重写中修正，除非注明）：

| 范围 | 缺陷 |
|---|---|
| Windows（未运行，依据微软资料与 Windows Terminal / Alacritty 源码） | 启动 shell 时未设 `STARTF_USESTDHANDLES`，shell 接不到伪终端；相对路径的 `argv[0]` 会先在持有进程目录里找；环境用 `set_var` 混入；旧版 conhost 上 `ClosePseudoConsole` 可能一直等待；`BERTH_CONPTY_DIR` 无条件加载 DLL |
| 持有进程 | 第一个客户端连上前的输出全部丢失（50 次里 47 次）；不读的客户端、或往不读输入的程序灌大段输入，会卡住整个持有进程；1 MiB 以上的输入断开连接；根进程退出后永不退出、套接字不清理；启动失败的原因不可见；同路径的第二个持有进程顶掉第一个 |
| Unix PTY | `kill_tree` 只杀根进程组，带作业控制的后台作业、`nohup` 作业留下；子进程继承被忽略的信号；套接字目录跟随符号链接 |
| 协议 v0 | 握手单向、版本必须相等、未知帧致命；输出没有字节偏移；启动规格（含环境变量）走命令行 |
| term-core | 粘贴结束标记可绕过；SGR 冒号写法与 58 解析错误；宽字符只清一半；常见 emoji 按窄字符算；零宽字符被丢弃；中间字节无上限；若干与 docs/01 相悖的解析细节 |
| berth-rec | 被信号结束时录制文件为 0 字节、终端留在 raw 模式；扫描遇到未终止的 OSC 后整份文件无结果 |
| CI | `actions/checkout@v4` 基于 Node 20，GitHub 已于 2026-09-23 移除 Node 20 |

对上一轮口头结论的更正：「Windows 上同一条 Named Pipe 读写会互相卡死」不成立（interprocess 2.4.11 的管道两端都是 overlapped 打开）。

## 重写后的验证状态

- Task 1–4（term-core）：从文本物化的工程在 macOS 上 fmt、clippy、85 个测试通过。
- Task 5、6、8（协议、Unix PTY、持有进程）：macOS 上 fmt、clippy、58 个测试通过（1 个按设计忽略）；21 轮重复运行（含负载下）无失败；Windows 目标通过类型检查。
- Task 7（Windows ConPTY）：Windows 目标类型检查与 clippy 通过；平台无关的 9 个测试在 macOS 上通过；**未在 Windows 上运行**。
- Task 9（berth-rec）：macOS 上 23 个测试通过，并用真实 pty 驱动验证了信号、退出码、全屏程序。
- **Linux 与 Windows 上均未运行**，以首次 CI 为准；各步骤已逐条标注。
- 拼装后的整体验证：从计划全文物化整个工程（按各 Task 的追加片段拼出根 `Cargo.toml`、`crates/berth-pty/Cargo.toml`），macOS 上 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings` 通过，`cargo test --workspace` 共 175 个测试通过（1 个按设计忽略）；Windows 目标（含 Task 7 与 Task 8 合在一起）`cargo clippy -D warnings` 通过；`ci.yml` 解析通过。

## 仍然待办

- 首次三平台 CI：Linux 与 Windows 上的实际运行结果回填到计划 1 对应步骤。
- 已知缺口（留到 S1，已写进各 Task 的 Interfaces）：`setsid` 逃逸的进程回收、根进程退出后仍存活的后代、Unix 对端 uid 校验、Windows 管道 DACL、OpenConsole 是否进 Job Object。
