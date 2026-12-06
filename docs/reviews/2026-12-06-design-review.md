# 设计评审记录：2026-12-06

- 评审对象：技术方案初稿（提交 `aa93be0`，README、docs/00–14、ADR-0001 至 ADR-0007）
- 日期：2026-12-06（迪拜时间）
- 方式：通读全部文档后逐条讨论；每条的结论由项目负责人确认
- 结果：新增 ADR-0008 至 ADR-0012 与 [15](../15-agent-signals.md)；修改 README、00–14、ADR-0001 至 ADR-0005

## 总体判断

初稿的严谨程度高：外部事实都标了依据，原方案的错误已经纠正。但有三类结构性问题：工期与人力不匹配，且产品价值交付最晚；daemon 是单点故障且没有升级路径，与「agent 永不中断」的承诺矛盾；协议层有几处设计互相矛盾或不成立。

## 决定一览

| # | 问题 | 结论 | 落地位置 |
|---|---|---|---|
| 1 | 按键、粘贴、尺寸、拖动、状态更新都走 `Command` → SQLite WAL：输入路径有磁盘 IO，密码会落盘 | 状态分三层（持久 / 易失 / 数据流）；去掉 WAL 补丁日志，改为状态快照表 + 7577 记录表；客户端追平靠内存补丁环；分屏比例拖动时易失、松手时持久 | [ADR-0008](../decisions/ADR-0008-state-layers.md)、[03](../03-daemon.md) 第 3 节、[08](../08-protocol-transport.md) |
| 2 | PTY 由 daemon 持有：daemon 崩溃或升级会杀掉全部 agent | 每个 pane 一个 PTY 持有进程 `berth-pty`；进程回收以它为锚点；daemon 重启后重连；P2「空屏 + 重绘」恢复，P3 检查点 + 字节重放 | [ADR-0009](../decisions/ADR-0009-pty-holder-process.md)、[03](../03-daemon.md) 第 4、5 节 |
| 3 | `ssh host berthd --stdio` 每次连接起新 daemon，远端会话不持久 | 远端用 `berth daemon proxy --stdio`；systemd linger 或 `setsid` 保活；v1 远端手动安装 + 严格版本检查，P4 自动上传；v1 一棵分屏树只属于一个 daemon，侧栏汇总，客户端 ID 带 `DaemonId` | [08](../08-protocol-transport.md) 第 4 节 |
| 4 | 键盘编码在客户端，用的是可能过期的模式镜像 | 客户端只发语义事件 `PaneInput`，daemon 按权威模式编码；模式镜像只用于界面判断；CLI 共用编码器并保留 `--raw` | [08](../08-protocol-transport.md) 第 3.2 节、[07](../07-input-ime-a11y.md)、[10](../10-agent-cli.md) |
| 5 | postcard 做不到「只追加」的协议演进 | 改用 prost，直接在 Rust 类型上 derive，不写 `.proto`；标签号只增不减；schema 快照测试 + 黄金字节测试 | [ADR-0010](../decisions/ADR-0010-protocol-encoding-prost.md)、[08](../08-protocol-transport.md) 第 7 节 |
| 6 | `ScreenDelta` 的 Run 表达不了逐字素格宽；样式表无限增长；超链接表没有下发通道 | `RunLayout`（`Narrow` 快路径 / 显式 `Clusters`），格宽由 daemon 决定；`RowPatch` 整行替换并带 `wrapped`；样式与超链接按订阅建字典，有上限，满了或发快照时清零 | [08](../08-protocol-transport.md) 第 3.4 节 |
| 7、9 | 状态与回合边界依赖的信号全是「待验证」，P0 未覆盖；OSC 7501 不受信却驱动 baseline | P0 加 agent 信号调研，产出 [15](../15-agent-signals.md)；信号按可信度分级，回合边界默认只认 hook（校验调用方 pid 属于 pane 进程树），7501 只作参考；hook 安装不侵入用户配置；新增风险 R16 | [ADR-0011](../decisions/ADR-0011-agent-signal-trust.md)、[15](../15-agent-signals.md)、[02](../02-protocols.md) |
| 8 | Last-Turn Diff 捕获有竞态、代价高、归属不准 | 同步 hook 时在 hook 内捕获，否则用静止快照作 baseline；增量捕获，文件监听只做加速，正确性靠 stat 缓存与读 index；文案「本轮期间工作区的变化」，重叠回合加标注 | [04](../04-git-engine.md) 第 3.3、6 节、[09](../09-ui-blocks.md) |
| 10 | 工期偏乐观，差异化功能排在最后 | 加入 passthrough 模式的 `berth attach` 作为 P1 自用通道并长期可选；路线图改为 P0–P4，约 10–13 个月到 MVP，约第 4 个月开始自用；首个对外版本错开发布 | [ADR-0012](../decisions/ADR-0012-passthrough-attach-value-first.md)、[12](../12-roadmap.md) |
| 11 | `ShellHost` 换外壳的成本被低估；Windows 上 nsh Input 不是系统控件 | 拆出 `berth-ui-model`，nsh 只做薄视图；明确放弃 nsh 的触发条件；nsh 许可证确认挪到 P0 第一周；Windows 输入框不通过时退到 RichEdit | [06](../06-shell-nsh.md) 第 4、5 节、[ADR-0003](../decisions/ADR-0003-nsh-as-shell.md) |
| M1 | 重连缺 daemon 实例标识 | `Hello` 带 `(instance, epoch)`，实例不同发 `Snapshot` | [03](../03-daemon.md)、[08](../08-protocol-transport.md) 第 2 节 |
| M2 | CLI 的同 worktree 限制靠可伪造的环境变量 | 改为对端 pid + 进程树归属；环境变量只推断默认对象 | [03](../03-daemon.md) 第 6 节、[10](../10-agent-cli.md) |
| M3 | OSC 7577 恢复流程前后不一致 | 机器重启后排队，首个客户端连上时一次性确认；不因超时丢弃；可按 app 自动恢复 | [02](../02-protocols.md) 第 3.4 节 |
| M4 | Linux dmabuf 塞进 P0 | P0 回读；P2 评估 dmabuf 与 `GtkGLArea` | [05](../05-renderer.md) 第 6 节 |
| M5 | 无 GPU 环境 | 自动回退软件后端；新增风险 R17 | [05](../05-renderer.md)、[13](../13-risks.md) |
| M6 | Kitty 键盘协议与 ConPTY | 按「穿不过」设计快捷键，spike 证明能通再放开 | [03](../03-daemon.md) 第 4.3 节、[06](../06-shell-nsh.md) 第 6 节 |
| M7 | Windows 最低版本 | Windows 10 22H2 与 Windows 11 | [ADR-0005](../decisions/ADR-0005-three-platforms-equal.md)、[13](../13-risks.md) Q9 |
| M8 | 离线 oracle（原 Q4） | 允许，隔离在 `tools/oracle`，`cargo deny` 把关 | [11](../11-testing-perf.md) 第 1.2 节、[13](../13-risks.md) Q4 |
| M9 | 内存口径前后矛盾 | 硬目标只约束滚动区（≤ 160 MB）；进程基线 P1 后定相对目标 | [11](../11-testing-perf.md) 第 4、5 节、[12](../12-roadmap.md) |
| L1 | ADR 状态用法不一致 | ADR-0003、0004 改为「待验证」 | [decisions/README](../decisions/README.md) |
| L2 | 以「原方案审核」作为依据，无从查证 | 改为直接引用来源，或降为「设计」「待验证」 | 01、02、04、08、13 |
| L3 | OSC 8 链接安全 | 协议白名单 | [02](../02-protocols.md) 第 6 节 |
| L4 | ACP `fs/*` 越界 | 先规范化路径再查前缀 | [03](../03-daemon.md) 第 7 节 |
| L5 | Linux 字体后端未定 | v1 用 FreeType | [05](../05-renderer.md) 第 4 节 |

## 修订时顺带补充的细节（未单独讨论，属于上面结论的直接推论，可再议）

- `berth pane wait` 等待期间 pane 先退出改为退出码 8（原为 0，调用方无法区分）；`berth attach` 默认脱离键 `Ctrl+\` 两次（[10](../10-agent-cli.md)）。
- 多端尺寸所有权切换加 1 s 滞后，避免两端交替输入时 PTY 尺寸抖动（[08](../08-protocol-transport.md) 第 6 节）。
- 新增风险 R18：`berth-pty` 与 daemon 之间的协议稳定性（[13](../13-risks.md)）。
- 影子仓库目录权限 0700（[04](../04-git-engine.md) 第 3.1 节）。

## 仍然待决

Q1（Windows airspace）、Q2（Linux 支持范围）、Q5（7577 argv 存储）、Q6（Berth 许可证）、Q7（快捷键前缀）、Q8（名称），见 [13](../13-risks.md)。
