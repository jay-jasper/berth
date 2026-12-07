# S1 计划 5：必修项（身份校验、DACL、进程回收、ConPTY）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 完成 S1 规格第 7 节的必修项 1–4：其他本机用户连不上 daemon 与持有进程；`setsid` 另立会话的后代进程在关闭 pane 时也被结束；查明 ConPTY 的 OpenConsole 是否随 pane 一起结束并写进 docs/03。

**Architecture:** 身份校验放在 `berth-pty::socket`（daemon 与持有进程共用）：Unix 上接受连接后取对端凭据（interprocess 的 `peer_creds`，macOS 为 `getpeereid`、Linux 为 `SO_PEERCRED`），uid 不同就断开；Windows 上创建管道时设只允许当前用户 SID 的 DACL（interprocess 的 `SecurityDescriptor::deserialize` + SDDL），远程客户端本来就被拒绝（interprocess 默认 `PIPE_REJECT_REMOTE_CLIENTS`）。进程回收：持有进程给根进程的环境加标签 `BERTH_HOLDER=<套接字 id>`；Linux 上持有进程另设 `PR_SET_CHILD_SUBREAPER`；`kill_tree` 在「同会话」之外再找「以持有进程为祖先」（Linux）与「环境带同一标签」（Linux 读 `/proc/<pid>/environ`、macOS 用 `sysctl KERN_PROCARGS2`）的进程。

**Tech Stack:** Rust 2024；interprocess 2.4（`peer_creds`、`ListenerOptionsExt::security_descriptor`）；rustix / libc；windows-sys（Security、Authorization、Threading）。

**Spec:** [docs/superpowers/specs/2026-12-07-s1-daemon-core-design.md](../specs/2026-12-07-s1-daemon-core-design.md) 第 7 节；docs/03 第 5、6 节；spike-report「已知问题与 S1 必修」。

S1 共 5 个计划：1–4 已完成 → **5 必修项（本计划）**。

## Global Constraints

- 身份校验失败的连接立即断开、记一条 `warn` 日志，不影响其他连接。
- Windows DACL：只给当前用户 SID 完全访问（SDDL `D:P(A;;GA;;;<SID>)`），daemon 管道与持有进程管道都用。
- 环境标签名固定为 `BERTH_HOLDER`，值为持有进程的套接字 id（已是唯一的）。标签可以被进程自己清掉（`env -i`）：这是已知限制，Linux 上由 subreaper + 祖先扫描兜底。
- `kill_tree` 的语义不变：先 SIGHUP（+ SIGCONT）给找到的进程组，宽限后 SIGKILL；只给扫描到的进程发信号。
- P0a 的 `#[ignore]` 测试（`pty_unix.rs` 第 273 行，`setsid()` 逃逸）转正。

## Review Focus

1. **标签被继承到无关进程**：pane 里的用户从 shell 启动了一个会长期运行、并且想脱离 pane 的服务（`nohup … &`、`setsid …`）。预期关闭 pane 时它也被结束（这正是要修的问题），文档写明。→ Task 3 `setsid_escapee_is_killed`（即转正的测试）。
2. **PID 复用**：扫描时一个已退出进程的 pid 被无关进程复用。预期只按「当前仍带同一标签 / 仍以持有进程为祖先」判定，不按记住的 pid 发信号。→ Task 3 的实现约束；`kill_tree` 只用一次扫描的结果。
3. **读不到别人的 `/proc/<pid>/environ`**（权限）：预期跳过，不报错、不中断扫描。→ Task 3 `unreadable_environ_is_skipped`（扫描自己读不到的 pid 1 不 panic、返回空）。
4. **对端凭据取不到**（平台不支持、连接已断）：预期当作校验失败断开，不 panic。→ Task 1 `peer_check_errors_are_rejections`。
5. **Windows 上 SID 取不到**：预期创建监听失败并给出错误，而不是退回默认（所有人可连）的安全描述符。→ Task 2 的实现约束（`pipe_security()` 返回 `Result`，调用方不吞错误）。

---

### Task 1: Unix 对端 uid 校验

**Files:**
- Modify: `crates/berth-pty/src/socket.rs`（`check_peer`）、`crates/berth-pty/src/holder.rs`（接受连接后校验）、`crates/berthd/src/server.rs`（同上）
- Test: `crates/berth-pty/tests/socket.rs`

**Interfaces:**
- Produces（`berth_pty::socket`）：
  - `#[cfg(unix)] pub fn peer_uid_ok(creds: io::Result<interprocess::local_socket::PeerCreds>) -> bool`：`Ok` 且 `euid() == Some(当前进程 euid)` 为 true，其余（错误、取不到 uid、uid 不同）为 false
  - holder 与 daemon 在 accept 之后、读任何帧之前调用；false 时丢弃连接并 `log::warn!("rejected connection from uid …")`
- Windows 上这一 Task 不做（Task 2 的 DACL 在系统层面拒绝）

- [ ] **Step 1: 写失败的测试**（追加到 `crates/berth-pty/tests/socket.rs`，`#[cfg(unix)]`）：

```rust
#[cfg(unix)]
#[test]
fn same_user_peer_is_accepted() {
    // 一对本进程内的 local socket：对端就是自己。
    let dir = std::env::temp_dir().join(format!("bp-peer-{}", std::process::id()));
    let sock = berth_pty::socket::socket_in(&dir, "peer").unwrap();
    let listener = interprocess::local_socket::ListenerOptions::new()
        .name(berth_pty::socket::to_name(&sock).unwrap())
        .create_sync()
        .unwrap();
    let client = interprocess::local_socket::Stream::connect(berth_pty::socket::to_name(&sock).unwrap()).unwrap();
    let server = interprocess::local_socket::traits::Listener::accept(&listener).unwrap();
    use interprocess::local_socket::traits::Stream as _;
    assert!(berth_pty::socket::peer_uid_ok(server.peer_creds()));
    drop(client);
}

#[cfg(unix)]
#[test]
fn peer_check_errors_are_rejections() {
    let err = Err(std::io::Error::other("no creds"));
    assert!(!berth_pty::socket::peer_uid_ok(err));
}
```

（uid 不同的路径无法在单用户 CI 上构造；由 `peer_uid_ok` 的比较逻辑与代码审查保证。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-pty --test socket`
Expected: 编译失败（`peer_uid_ok` 不存在）。

- [ ] **Step 3: 实现** `peer_uid_ok`，并在 `holder.rs` 的 accept 循环与 `berthd/src/server.rs` 的 `connection` 开头调用。tokio 版 `Stream` 若没有 `peer_creds`，在 accept 后用 `match` 取出内部的 Unix 流（`Stream::UdSocket`）调用其 `peer_creds()`；记 Ruling。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-pty --test socket && cargo build -p berth-pty -p berthd && cargo test -p berthd`
Expected: socket 新增 2 个通过；berthd 全部通过（同用户连接不受影响）。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-pty crates/berthd
git commit -m "feat(security): Unix 上校验对端 uid（daemon 与持有进程）"
```

---

### Task 2: Windows 命名管道的 DACL

**Files:**
- Modify: `crates/berth-pty/src/socket.rs`（`pipe_security`）、`crates/berth-pty/src/holder.rs`、`crates/berthd/src/server.rs`、`crates/berth-pty/Cargo.toml`（windows-sys 加 `Win32_Security`、`Win32_Security_Authorization`、`Win32_System_Threading`）
- Test: `crates/berth-pty/tests/socket.rs`（`#[cfg(windows)]`）

**Interfaces:**
- Produces（`berth_pty::socket`，`#[cfg(windows)]`）：
  - `pub fn current_user_sid() -> io::Result<String>`：`OpenProcessToken` + `GetTokenInformation(TokenUser)` + `ConvertSidToStringSidW`
  - `pub fn pipe_sddl() -> io::Result<String>` = `format!("D:P(A;;GA;;;{sid})")`
  - `pub fn pipe_security() -> io::Result<interprocess::os::windows::security_descriptor::SecurityDescriptor>`：`SecurityDescriptor::deserialize(&U16CString::from_str(sddl))`
  - holder 与 daemon 创建监听时 `.security_descriptor(pipe_security()?)`；失败时启动失败（不退回默认描述符）

- [ ] **Step 1: 写失败的测试**（`#[cfg(windows)]`）：

```rust
#[cfg(windows)]
#[test]
fn pipe_sddl_grants_only_the_current_user() {
    let sid = berth_pty::socket::current_user_sid().unwrap();
    assert!(sid.starts_with("S-1-"), "{sid}");
    assert_eq!(berth_pty::socket::pipe_sddl().unwrap(), format!("D:P(A;;GA;;;{sid})"));
}

#[cfg(windows)]
#[test]
fn secured_pipe_still_accepts_the_owner() {
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    let name = format!("berth-pty-dacl-{}", std::process::id());
    let listener = interprocess::local_socket::ListenerOptions::new()
        .name(berth_pty::socket::to_name(&name).unwrap())
        .security_descriptor(berth_pty::socket::pipe_security().unwrap())
        .create_sync()
        .unwrap();
    let _client = interprocess::local_socket::Stream::connect(berth_pty::socket::to_name(&name).unwrap()).unwrap();
    let _server = interprocess::local_socket::traits::Listener::accept(&listener).unwrap();
}
```

- [ ] **Step 2: 运行确认失败**（只能在 Windows 上：交叉 clippy 确认编译失败即可）

Run: `cargo clippy -p berth-pty --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 编译失败（函数不存在）。

- [ ] **Step 3: 实现**，并在两处监听创建时使用。

- [ ] **Step 4: 交叉检查 + CI**

Run: `cargo clippy -p berth-pty --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 无警告。Windows CI 上两个新测试与全部 berthd / berth-cli 测试通过（证明所有者仍能连接）。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-pty crates/berthd
git commit -m "feat(security): Windows 命名管道只允许当前用户（DACL）"
```

---

### Task 3: 进程回收：`setsid` 逃逸与子进程收养

**Files:**
- Modify: `crates/berth-pty/src/pty/unix.rs`（环境标签、subreaper、扫描）、`crates/berth-pty/src/holder.rs`（把套接字 id 传给 PTY）、`crates/berth-pty/src/spawn.rs`（如需要）
- Test: `crates/berth-pty/tests/pty_unix.rs`（转正 `#[ignore]` 测试，加 `unreadable_environ_is_skipped`）

**Interfaces:**
- `Pty::spawn` 在根进程环境追加 `BERTH_HOLDER=<tag>`；`tag` 由 `SpawnSpec` 新增的可选字段 `holder_tag: Option<String>` 给出（持有进程用自己的套接字 id；`spawn` 编码格式版本 `SPEC_FORMAT_VERSION` 加 1，旧格式仍能解码）
- Linux：持有进程启动时 `prctl(PR_SET_CHILD_SUBREAPER, 1)`；回收循环（`waitpid(-1, WNOHANG)`）收掉被收养的孤儿，不影响根进程的退出码逻辑
- `kill_tree` 的扫描：会话成员 ∪（Linux）以持有进程为祖先的进程 ∪ 环境带 `BERTH_HOLDER=<tag>` 的进程；读不到的条目跳过
- macOS 读环境：`sysctl([CTL_KERN, KERN_PROCARGS2, pid])`，跳过 argc 与参数，解析之后的 `KEY=VALUE`

- [ ] **Step 1: 转正测试**：去掉 `pty_unix.rs` 第 273 行的 `#[ignore]`，并追加：

```rust
#[test]
fn unreadable_environ_is_skipped() {
    // pid 1 的环境本进程读不到（或没有标签）：扫描不报错、不把它算进来。
    assert!(!berth_pty::pty::process_has_tag(1, "berth-nonexistent-tag"));
}
```

（`berth_pty::pty::process_has_tag(pid: u32, tag: &str) -> bool` 公开供测试。）

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p berth-pty --test pty_unix`
Expected: 转正的 setsid 逃逸测试失败（逃逸的进程仍在）；新测试编译失败。

- [ ] **Step 3: 实现**。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p berth-pty && cargo build -p berth-pty -p berthd && cargo test -p berthd -p berth-cli`
Expected: 全部通过（macOS 本机；Linux 由 CI）。

- [ ] **Step 5: 提交**

```bash
git add crates/berth-pty
git commit -m "feat(pty): setsid 逃逸的后代进程也随 pane 结束（环境标签 + Linux subreaper）"
```

---

### Task 4: ConPTY 的 OpenConsole 与文档

**Files:**
- Test: `crates/berth-pty/tests/pty_windows.rs`（新增 `openconsole_exits_with_the_pane`）
- Modify: `docs/03-daemon.md` 第 5.3 节（结论）、`docs/spike-report.md`（S1 必修项状态）

**Interfaces:**
- 测试：在 Windows 上用随包 ConPTY 起 `cmd.exe`；用 `CreateToolhelp32Snapshot` 找出父进程为当前测试进程、名为 `OpenConsole.exe` 的进程 pid；`kill_tree(3 s)`；断言 5 秒内这些 pid 都已退出（`OpenProcess` + `WaitForSingleObject`）。若 OpenConsole 的父进程不是测试进程（随包 ConPTY 的实现细节），改为按「创建时间在 spawn 之后、名为 OpenConsole.exe」查找，记 Ruling。

- [ ] **Step 1: 写测试**（`#[cfg(windows)]`），交叉 clippy 编译通过。

- [ ] **Step 2: 跑 CI**

```bash
git add crates/berth-pty
git commit -m "test(pty): ConPTY 关闭后 OpenConsole 随之结束"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿；若该测试失败，说明 OpenConsole 不随 Job 结束：在持有进程里把它加进 Job（按 pid 打开后 `AssignProcessToJobObject`），重跑直到通过。

- [ ] **Step 3: 写结论并提交**：docs/03 第 5.3 节写明 OpenConsole 的归属与结束方式（以 CI 结果为据），spike-report 的「S1 必修」各项标注完成情况（第 5 项留给 S1b）。

```bash
git add docs/03-daemon.md docs/spike-report.md
git commit -m "docs: S1 必修项结论（ConPTY / OpenConsole、身份校验、进程回收）"
git push
```

---

## 计划 5 完成标准

- Unix：其他 uid 的连接被拒（逻辑 + 同用户正路径测试）；Windows：管道 DACL 只允许当前用户，所有者仍能连接（CI）。
- `setsid` 逃逸测试转正并通过（macOS、Linux）。
- OpenConsole 随 pane 结束（Windows CI），docs/03 第 5.3 节有结论。
