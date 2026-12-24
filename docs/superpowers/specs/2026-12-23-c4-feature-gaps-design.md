# C4 功能补全：设计

状态：已批准（2026-12-24）。上游：`2026-12-22-commercial-readiness-plan.md` 的 C4。代码里有 19 处 `shortcut:` 记着已知的简化。

## 为什么

这些都是「能用但不完整」的地方。按用户碰到的概率排，先做常碰到的、不需要实机的；要 Windows 实机才能验证的写好代码、靠 CI 编过与单元测试，
等你有机器再验收。

## 第一批（常碰到，能在 macOS / CI 上验证）

1. `berth cp` 被 Ctrl-C 打断留下 `.berth-cp-*` 临时文件：收到中断时删掉，下次运行也清理超过一天的残留。
2. `task wait`、`chat --wait` 每 300 ms 轮询：改成订阅 daemon 的状态推送。
3. tmux 兼容层的 `capture-pane` 没有历史行：带上滚动历史（`-S`/`-E`）。
4. 大图片在界面线程上上传、没有 mipmap：上传挪到后台，缩小显示时用 mipmap。
5. 主题背景图「平铺」现在是居中：真的平铺。
6. 「之后才 `git init` 的目录」要重启才认、`linger` 只在启动时查一次、「已退出」标记重启后不清：各自改成按需重查。
7. 指向本机的域名（DNS 解析到 127.0.0.1）在远端窗口里没认出来：打开前解析一次。
8. ssh ControlPersist 主连接占着 stderr 时读 stderr 的线程挂住：不再阻塞地读。

## 第二批（Chat 与浏览器）

9. Chat 的卡片视图：现在画在 pane 里，改成 nsh 的列表（消息、工具调用、权限卡片）。
10. Chat 交接：`session/load` 后在终端里继续同一个会话；`berth attach` 能接上 Chat。
11. ACP 的 `elicitation/create`（agent 问用户要信息）。
12. 浏览器 Design Mode 带源码位置（source map 反查到文件与行）。

## 第三批（Windows，要实机验收）

13. `berth browser`：用 `--remote-debugging-io-pipes` 传句柄。
14. 快捷命令带参数（现在 Windows 上不支持）。
15. `gh` 的子进程放进 Job 对象，daemon 退出时一起收掉。
16. ReFS 上 worktree 的文件克隆（block clone）。
17. 图片协议在 Windows 上打开（现在整个关着）。

## 不做的（P4 里按需再说）

Windows 输入法换 TSF、完整读屏、Linux dmabuf、Windows airspace、Flatpak、手机伴侣端、QUIC。

## 测试

每项先写复现的测试；Windows 那批写单元测试与 CI 编译，标「待实机」。
