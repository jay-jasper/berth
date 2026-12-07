# S1 计划 1：term-proto 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 新建 `term-proto` crate：daemon ↔ 客户端协议的消息类型、帧编解码、版本检查，以及守住兼容性的 schema 快照测试与黄金字节测试。

**Architecture:** 消息直接在 Rust 类型上 `#[derive(prost::Message)]` / `#[derive(prost::Oneof)]`，不写 `.proto`。帧是 `len:u32 | kind:u8 | flags:u8 | payload`；编解码是纯函数加一个增量解析器 `FrameReader`，不依赖 tokio（berthd 在异步层外包一层）。兼容性靠两道测试：把每种消息的「完整样本」编码后扫描出（标签号, 线类型）表，与仓库基准比对，只允许新增；S1 版本编码的样本存成文件，以后的版本都必须能解码。

**Tech Stack:** Rust 2024；prost 0.14；thiserror。

**Spec:** [docs/superpowers/specs/2026-12-07-s1-daemon-core-design.md](../specs/2026-12-07-s1-daemon-core-design.md)（第 5.4、5.5、5.1 节）；帧格式与消息原形见 [docs/08](../../08-protocol-transport.md) 第 1–3 节；演进规则见 ADR-0010。

S1 共 5 个计划，按顺序执行：**1 term-proto（本计划）** → 2 berthd 核心（状态、持久化、IPC、pane 运行时、发现）→ 3 term-core 模式跟踪与 attach 画面生成 → 4 berth CLI 与 attach → 5 S1 必修项（安全、回收）。

## Global Constraints

- 载荷用 prost，直接 derive，**不写 `.proto`、不做代码生成**，CI 不需要 `protoc`（ADR-0010）。
- 标签号只增不减、永不复用；删除字段时把标签号记为 reserved（ADR-0010）。
- 帧：`len: u32`（小端，不含自身）`| kind: u8 | flags: u8 | payload`；flags bit0 = zstd，其余保留；单帧上限 16 MiB（docs/08 第 1.1 节）。S1 不压缩：收到 bit0 置位的帧报错。
- 未知的 `kind` 跳过整帧（不是错误）；`Command` 的 oneof 解成 `None` 时由 daemon 回 `Rejected { Unsupported }`（ADR-0010）。
- 协议主版本不同拒绝连接，次版本差异靠 caps（docs/08 第 2 节）。S1：`PROTO_MAJOR = 1`、`PROTO_MINOR = 0`。
- `term-proto` 不依赖 tokio、不依赖 term-core（daemon 负责转换）。
- 数据流消息（输入、尺寸、attach 输出）与状态消息（命令、补丁、快照）在类型上可区分（ADR-0008：后续计划据此保证数据流不进持久化路径）。

## Review Focus

1. **半个帧与粘连的帧**：一次 `read` 只拿到帧头的前 3 字节，或一次拿到两帧半。预期 `FrameReader` 按完整帧逐个吐出，不丢不错位。→ Task 1 `split_and_coalesced_frames`。
2. **恶意或损坏的长度**：长度字段是 `0xFFFF_FFFF` 或小于 2（装不下 kind + flags）。预期立即报错，不分配 4 GiB 内存。→ Task 1 `oversized_length_is_rejected_before_allocating`、`length_too_short_for_header`。
3. **新版 daemon 发来旧客户端不认识的帧种类或 oneof 变体**：预期旧客户端跳过该帧 / 把 oneof 视为 `None`，连接不断。→ Task 1 `unknown_kind_is_reported_not_fatal`；Task 2 `unknown_command_variant_decodes_to_none`。
4. **含非 UTF-8 的输出字节**：attach 输出与 `Raw` 输入是任意字节（二进制、截断的 UTF-8）。预期用 `bytes` 字段原样往返。→ Task 2 `arbitrary_bytes_survive_round_trip`。
5. **改了已有字段的标签号或类型**：开发者把某字段从 `uint32` 改成 `string`，或复用了旧标签。预期 schema 快照测试失败并指出是哪个字段。→ Task 3 `schema_matches_baseline` 的失败信息测试 `changed_wire_type_is_reported`。

---

### Task 1: crate 骨架与帧编解码

**Files:**
- Create: `crates/term-proto/Cargo.toml`、`crates/term-proto/src/lib.rs`、`crates/term-proto/src/frame.rs`
- Modify: 根 `Cargo.toml`（`[workspace.dependencies]` 加 `prost = "0.14"`）
- Test: `crates/term-proto/tests/frame.rs`

**Interfaces:**
- Produces（`term_proto::frame`）：
  - `pub const MAX_FRAME: u32 = 16 * 1024 * 1024;`（载荷 + kind + flags 的总长上限）
  - `pub const FLAG_ZSTD: u8 = 0x01;`
  - `#[repr(u8)] pub enum FrameKind`：`Hello = 0, HelloAck = 1, Command = 2, CommandReply = 3, StatePatch = 4, Snapshot = 5, ScreenDelta = 6, ScreenSnapshot = 7, FetchRows = 8, Rows = 9, ReverseReq = 10, ReverseResp = 11, Ping = 12, Bye = 13, PaneInput = 14, PaneResize = 15, Subscribe = 16, Request = 17, Response = 18, Attach = 19, AttachReply = 20, AttachOutput = 21, Detach = 22, Detached = 23, Pong = 24`；`FrameKind::from_u8(u8) -> Option<FrameKind>`；`FrameKind::is_data_stream(self) -> bool`（`PaneInput`、`PaneResize`、`AttachOutput`、`ScreenDelta`、`ScreenSnapshot`、`Rows` 为 true）。0–16 与 docs/08 第 1.1 节一致（docs/08 的 `12 Ping/Pong` 拆成 12 Ping、24 Pong）；17–23 是 S1 新增
  - `pub struct RawFrame { pub kind: u8, pub flags: u8, pub payload: Vec<u8> }`（kind 用原始 `u8`，未知值也能表示）
  - `pub fn encode_raw(kind: u8, flags: u8, payload: &[u8]) -> Result<Vec<u8>, FrameError>`
  - `pub struct FrameReader`：`new() -> Self`、`push(&mut self, bytes: &[u8])`、`next_frame(&mut self) -> Result<Option<RawFrame>, FrameError>`
  - `#[derive(Debug, thiserror::Error)] pub enum FrameError { TooLarge(u32), TooShort(u32), Compressed, Decode(String), UnexpectedKind(u8) }`

- [ ] **Step 1: 写失败的测试** `crates/term-proto/tests/frame.rs`：

```rust
use term_proto::frame::{encode_raw, FrameError, FrameKind, FrameReader, MAX_FRAME};

#[test]
fn header_layout_is_len_kind_flags() {
    let bytes = encode_raw(FrameKind::Ping as u8, 0, &[0xAA, 0xBB]).unwrap();
    assert_eq!(bytes, vec![4, 0, 0, 0, 12, 0, 0xAA, 0xBB]);
}

#[test]
fn split_and_coalesced_frames() {
    let a = encode_raw(FrameKind::Ping as u8, 0, b"one").unwrap();
    let b = encode_raw(FrameKind::Bye as u8, 0, b"").unwrap();
    let c = encode_raw(FrameKind::Pong as u8, 0, b"three").unwrap();
    let all: Vec<u8> = [a, b, c].concat();
    let mut r = FrameReader::new();
    let mut got = Vec::new();
    for chunk in all.chunks(3) {
        r.push(chunk);
        while let Some(f) = r.next_frame().unwrap() {
            got.push((f.kind, f.payload));
        }
    }
    assert_eq!(got, vec![(12, b"one".to_vec()), (13, vec![]), (24, b"three".to_vec())]);
}

#[test]
fn oversized_length_is_rejected_before_allocating() {
    let mut r = FrameReader::new();
    r.push(&[0xFF, 0xFF, 0xFF, 0xFF]);
    assert!(matches!(r.next_frame(), Err(FrameError::TooLarge(0xFFFF_FFFF))));
    assert!(matches!(encode_raw(0, 0, &vec![0; MAX_FRAME as usize]), Err(FrameError::TooLarge(_))));
}

#[test]
fn length_too_short_for_header() {
    let mut r = FrameReader::new();
    r.push(&[1, 0, 0, 0, 12]);
    assert!(matches!(r.next_frame(), Err(FrameError::TooShort(1))));
}

#[test]
fn compressed_frames_are_rejected_in_s1() {
    let bytes = encode_raw(FrameKind::Ping as u8, 0x01, b"x").unwrap();
    let mut r = FrameReader::new();
    r.push(&bytes);
    assert!(matches!(r.next_frame(), Err(FrameError::Compressed)));
}

#[test]
fn unknown_kind_is_reported_not_fatal() {
    let mut bytes = encode_raw(200, 0, b"future").unwrap();
    bytes.extend(encode_raw(FrameKind::Ping as u8, 0, b"").unwrap());
    let mut r = FrameReader::new();
    r.push(&bytes);
    let f = r.next_frame().unwrap().unwrap();
    assert_eq!((f.kind, FrameKind::from_u8(f.kind)), (200, None));
    assert_eq!(r.next_frame().unwrap().unwrap().kind, 12);
}

#[test]
fn data_stream_kinds_are_marked() {
    assert!(FrameKind::PaneInput.is_data_stream());
    assert!(FrameKind::AttachOutput.is_data_stream());
    assert!(!FrameKind::Command.is_data_stream());
    assert!(!FrameKind::StatePatch.is_data_stream());
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-proto --test frame`
Expected: 编译失败（`term_proto` 不存在）。

- [ ] **Step 3: 实现** `crates/term-proto/Cargo.toml`（`prost.workspace = true`、`thiserror.workspace = true`；`[lints] workspace = true`）、`src/lib.rs`（`pub mod frame;`）、`src/frame.rs`。`FrameReader` 用一个 `Vec<u8>` 缓冲：先看够 4 字节读长度，长度 `> MAX_FRAME` 立刻 `TooLarge`、`< 2` 立刻 `TooShort`，不预分配；够一整帧才切出。`flags & FLAG_ZSTD != 0` → `Compressed`；其他保留位忽略。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-proto --test frame`
Expected: 7 个测试全部通过。

- [ ] **Step 5: 提交**

```bash
git add Cargo.toml Cargo.lock crates/term-proto
git commit -m "feat(proto): term-proto 骨架与帧编解码"
```

---

### Task 2: 消息类型

**Files:**
- Create: `crates/term-proto/src/msg.rs`（握手、命令、状态、数据流、请求、attach）、`crates/term-proto/src/frame_msg.rs`（`Frame` 枚举 ↔ 帧）
- Test: `crates/term-proto/tests/msg.rs`

**Interfaces:**
- Consumes: Task 1 的 `FrameKind`、`RawFrame`、`encode_raw`、`FrameError`
- Produces（`term_proto::msg`，全部 `#[derive(Clone, PartialEq, prost::Message)]`，字段与标签号如下，后续计划只能追加）：
  - `pub const PROTO_MAJOR: u32 = 1; pub const PROTO_MINOR: u32 = 0;`
  - `Hello { 1 proto_major: u32, 2 proto_minor: u32, 3 client_id: string, 4 resume: Option<Resume>, 5 client_kind: enum ClientKind { Unknown=0, Cli=1, App=2, Attach=3 }, 6 platform: enum Platform { Unknown=0, MacOs=1, Linux=2, Windows=3 } }`
  - `Resume { 1 instance: string, 2 epoch: u64 }`
  - `HelloAck { 1 instance: string, 2 epoch: u64, 3 daemon_version: string, 4 proto_minor: u32, 5 rejected: string }`（`rejected` 非空表示拒绝，附原因；客户端据此退出）
  - `CommandEnvelope { 1 cmd_id: u64, 2 base_epoch: u64, command: Option<command_envelope::Command> }`，oneof `command_envelope::Command`：`NewPane(NewPane) = 10`、`ClosePane(ClosePane) = 11`、`SetTitle(SetTitle) = 12`、`ClaimSizeOwner(ClaimSizeOwner) = 13`（oneof 标签从 10 起，与普通字段错开；docs/08 其余命令以后从 14 起追加）
  - `NewPane { 1 argv: repeated string, 2 cwd: string, 3 cols: u32, 4 rows: u32, 5 env: repeated EnvVar }`；`EnvVar { 1 key: bytes, 2 value: bytes }`（环境变量不保证 UTF-8，Windows 上 daemon 按 UTF-16 处理由计划 2 定）
  - `ClosePane { 1 pane: string, 2 grace_ms: u32 }`；`SetTitle { 1 pane: string, 2 title: string }`；`ClaimSizeOwner { 1 pane: string, 2 take: bool }`
  - 顶层消息 `Ack { 1 cmd_id: u64, 2 epoch: u64, 3 pane: string }`（`pane` 给 `NewPane` 返回新 pane id）、`Rejected { 1 cmd_id: u64, 2 reason: Reason, 3 message: string, 4 epoch: u64 }`；`enum Reason { Unknown=0, Unsupported=1, NotFound=2, Invalid=3, Busy=4, Internal=5, SpawnFailed=6 }`
  - `CommandReply { reply: Option<command_reply::Reply> }`，oneof：`Ack(Ack) = 1`、`Rejected(Rejected) = 2`
  - `PaneState { 1 id: string, 2 argv: repeated string, 3 cwd: string, 4 cols: u32, 5 rows: u32, 6 title: string, 7 exit_code: Option<i32>（`int32, optional`）, 8 attached: bool, 9 created_unix_ms: u64, 10 holder: string, 11 alive: bool }`
  - `Snapshot { 1 instance: string, 2 epoch: u64, 3 panes: repeated PaneState }`
  - `StatePatch { 1 epoch: u64, 2 ops: repeated StateOp }`；`StateOp { op: Option<state_op::Op> }`，oneof：`UpsertPane(PaneState) = 1`、`RemovePane(RemovePane { 1 id: string }) = 2`
  - `PaneInput { 1 pane: string, event: Option<pane_input::Event> }`，oneof：`Key(KeyInput) = 10`、`Text(String) = 11`、`Raw(Vec<u8>) = 12`（`Paste`、`Mouse`、`Focus` 以后从 13 起追加）；`KeyInput { 1 key: enum NamedKey, 2 ch: u32, 3 f: u32, 4 shift: bool, 5 alt: bool, 6 ctrl: bool }`；`enum NamedKey { Char=0, Enter=1, Tab=2, Escape=3, Backspace=4, Up=5, Down=6, Left=7, Right=8, Home=9, End=10, PageUp=11, PageDown=12, Insert=13, Delete=14, F=15 }`（与 `term_core::keys::Key` 一一对应；`ch` 在 `Char` 时有效，`f` 在 `F` 时有效）
  - `PaneResize { 1 pane: string, 2 cols: u32, 3 rows: u32 }`
  - `Request { 1 req_id: u64, req: Option<request::Req> }`，oneof：`Capture(Capture { 1 pane: string, 2 lines: u32 }) = 10`；`Response { 1 req_id: u64, resp: Option<response::Resp> }`，oneof：`CaptureText(String) = 10`、`Error(Rejected) = 11`
  - `Attach { 1 pane: string, 2 cols: u32, 3 rows: u32, 4 force: bool }`；`AttachReply { 1 accepted: bool, 2 reason: Reason, 3 message: string }`；`AttachOutput { 1 bytes: bytes }`；`Detach {}`；`Detached { 1 reason: enum DetachReason { Unknown=0, ClientRequest=1, TakenOver=2, PaneExited=3, DaemonStopping=4 } }`
  - `Ping { 1 nonce: u64 }`、`Pong { 1 nonce: u64 }`、`Bye {}`
  - `pub fn check_version(hello: &Hello) -> Result<(), String>`：主版本不同返回含两边版本的中文提示
- Produces（`term_proto::frame_msg`）：
  - `pub enum Frame { Hello(Hello), HelloAck(HelloAck), Command(CommandEnvelope), CommandReply(CommandReply), StatePatch(StatePatch), Snapshot(Snapshot), Ping(Ping), Pong(Pong), Bye(Bye), PaneInput(PaneInput), PaneResize(PaneResize), Request(Request), Response(Response), Attach(Attach), AttachReply(AttachReply), AttachOutput(AttachOutput), Detach(Detach), Detached(Detached) }`
  - `impl Frame { pub fn kind(&self) -> FrameKind; pub fn encode(&self) -> Result<Vec<u8>, FrameError>; pub fn decode(raw: &RawFrame) -> Result<Option<Frame>, FrameError> }`：`decode` 对未知 kind 与 S1 未实现的保留 kind（6–11、16）返回 `Ok(None)`；载荷解不开返回 `FrameError::Decode`

- [ ] **Step 1: 写失败的测试** `crates/term-proto/tests/msg.rs`：

```rust
use prost::Message;
use term_proto::frame::{FrameKind, FrameReader, RawFrame};
use term_proto::frame_msg::Frame;
use term_proto::msg::*;

fn round_trip(f: Frame) -> Frame {
    let bytes = f.encode().unwrap();
    let mut r = FrameReader::new();
    r.push(&bytes);
    Frame::decode(&r.next_frame().unwrap().unwrap()).unwrap().unwrap()
}

#[test]
fn new_pane_round_trip() {
    let cmd = CommandEnvelope {
        cmd_id: 7,
        base_epoch: 41,
        command: Some(command_envelope::Command::NewPane(NewPane {
            argv: vec!["zsh".into(), "-l".into()],
            cwd: "/tmp".into(),
            cols: 120,
            rows: 40,
            env: vec![EnvVar { key: b"LANG".to_vec(), value: b"zh_CN.UTF-8".to_vec() }],
        })),
    };
    assert_eq!(round_trip(Frame::Command(cmd.clone())), Frame::Command(cmd));
}

#[test]
fn arbitrary_bytes_survive_round_trip() {
    let raw: Vec<u8> = vec![0x1b, b'[', 0xff, 0xfe, 0x00, 0xe4, 0xb8]; // 截断的 UTF-8
    let out = Frame::AttachOutput(AttachOutput { bytes: raw.clone() });
    assert_eq!(round_trip(out.clone()), out);
    let input = Frame::PaneInput(PaneInput { pane: "p1".into(), event: Some(pane_input::Event::Raw(raw)) });
    assert_eq!(round_trip(input.clone()), input);
}

#[test]
fn unknown_command_variant_decodes_to_none() {
    // 手工编码：CommandEnvelope{cmd_id=1} 加一个未来的 oneof 字段 tag 99（长度分隔，空消息）
    let mut payload = CommandEnvelope { cmd_id: 1, base_epoch: 0, command: None }.encode_to_vec();
    payload.extend([0x9a, 0x06, 0x00]); // key = 99 << 3 | 2 的 varint，长度 0
    let raw = RawFrame { kind: FrameKind::Command as u8, flags: 0, payload };
    match Frame::decode(&raw).unwrap().unwrap() {
        Frame::Command(c) => assert_eq!((c.cmd_id, c.command), (1, None)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reserved_kinds_decode_to_none() {
    let raw = RawFrame { kind: FrameKind::ScreenDelta as u8, flags: 0, payload: vec![] };
    assert!(Frame::decode(&raw).unwrap().is_none());
}

#[test]
fn garbage_payload_is_a_decode_error() {
    let raw = RawFrame { kind: FrameKind::Hello as u8, flags: 0, payload: vec![0xff, 0xff, 0xff] };
    assert!(Frame::decode(&raw).is_err());
}

#[test]
fn major_version_mismatch_is_rejected() {
    let ok = Hello { proto_major: PROTO_MAJOR, ..Default::default() };
    assert!(check_version(&ok).is_ok());
    let old = Hello { proto_major: PROTO_MAJOR + 1, ..Default::default() };
    let msg = check_version(&old).unwrap_err();
    assert!(msg.contains(&(PROTO_MAJOR + 1).to_string()) && msg.contains(&PROTO_MAJOR.to_string()));
}

#[test]
fn every_frame_variant_maps_to_its_kind() {
    assert_eq!(Frame::Pong(Pong { nonce: 1 }).kind(), FrameKind::Pong);
    assert_eq!(Frame::Detached(Detached::default()).kind(), FrameKind::Detached);
    assert_eq!(Frame::Request(Request::default()).kind(), FrameKind::Request);
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-proto --test msg`
Expected: 编译失败（`msg`、`frame_msg` 不存在）。

- [ ] **Step 3: 实现** `src/msg.rs`、`src/frame_msg.rs`，`lib.rs` 加 `pub mod msg; pub mod frame_msg;`。oneof 用 prost 的约定：字段 `#[prost(oneof = "command_envelope::Command", tags = "10, 11, 12, 13")] pub command: Option<command_envelope::Command>`，模块 `command_envelope` 里 `#[derive(Clone, PartialEq, prost::Oneof)] pub enum Command`。枚举字段用 `#[prost(enumeration = "Reason", tag = "2")] pub reason: i32`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test -p term-proto`
Expected: frame 7 个、msg 7 个全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/term-proto
git commit -m "feat(proto): S1 消息类型与帧映射"
```

---

### Task 3: schema 快照与黄金字节测试

**Files:**
- Create: `crates/term-proto/src/schema.rs`（线格式扫描与表格生成）、`crates/term-proto/src/samples.rs`（每种消息的完整样本）、`crates/term-proto/schema/baseline.txt`、`crates/term-proto/golden/v1/*.bin`
- Test: `crates/term-proto/tests/compat.rs`

**Interfaces:**
- Consumes: Task 2 的全部消息类型、`Frame`
- Produces：
  - `term_proto::samples::all() -> Vec<(&'static str, Frame)>`：每个 `Frame` 变体至少一个样本；含 oneof 的消息每个变体各一个样本（名字形如 `"Command.NewPane"`）。样本用**不带 `..Default::default()` 的结构体字面量**写全所有字段，这样以后加字段时这里编译不过、逼着补样本
  - `term_proto::schema::wire_table(name: &str, payload: &[u8]) -> Vec<String>`：递归扫描 protobuf 线格式，输出 `"{name} {tag} {wire_type}"` 行；长度分隔字段若能作为嵌套消息完整解析，就以 `"{name}.{tag}"` 为前缀递归（扫描失败则视为 bytes / string），重复的行去重。wire_type 记为 `varint|i64|len|i32`
  - `term_proto::schema::current_table() -> BTreeSet<String>`：对 `samples::all()` 的每个载荷求 `wire_table` 并合并
  - `term_proto::schema::diff(baseline: &BTreeSet<String>, current: &BTreeSet<String>) -> Vec<String>`：baseline 中有、current 中没有的行（= 删除或改动），带「可能是改了标签号或类型」的提示
  - `term_proto::samples::golden_v1() -> Vec<(&'static str, Frame)>`：**冻结**的 S1 样本副本（以后只允许在加字段时补 `..Default::default()`，不改已有值）

- [ ] **Step 1: 写失败的测试** `crates/term-proto/tests/compat.rs`：

```rust
use std::collections::BTreeSet;
use std::path::PathBuf;
use term_proto::frame::FrameReader;
use term_proto::frame_msg::Frame;
use term_proto::{samples, schema};

fn dir(sub: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(sub)
}

/// 设 BERTH_UPDATE_SCHEMA=1 时重写基准与黄金文件（只在有意新增字段或消息时用）。
fn updating() -> bool {
    std::env::var_os("BERTH_UPDATE_SCHEMA").is_some()
}

#[test]
fn schema_matches_baseline() {
    let path = dir("schema/baseline.txt");
    let current = schema::current_table();
    if updating() {
        std::fs::write(&path, current.iter().cloned().collect::<Vec<_>>().join("\n") + "\n").unwrap();
    }
    let baseline: BTreeSet<String> = std::fs::read_to_string(&path).unwrap().lines().map(str::to_owned).collect();
    let missing = schema::diff(&baseline, &current);
    assert!(missing.is_empty(), "协议不兼容的改动（ADR-0010 只允许新增）：\n{}", missing.join("\n"));
}

#[test]
fn changed_wire_type_is_reported() {
    let baseline: BTreeSet<String> = ["PaneResize 2 varint".to_string()].into();
    let current: BTreeSet<String> = ["PaneResize 2 len".to_string()].into();
    let d = schema::diff(&baseline, &current);
    assert_eq!(d.len(), 1);
    assert!(d[0].contains("PaneResize 2 varint"));
}

#[test]
fn every_sample_round_trips() {
    for (name, f) in samples::all() {
        let bytes = f.encode().unwrap();
        let mut r = FrameReader::new();
        r.push(&bytes);
        let back = Frame::decode(&r.next_frame().unwrap().unwrap()).unwrap().unwrap();
        assert_eq!(back, f, "{name}");
    }
}

#[test]
fn golden_v1_bytes_still_decode() {
    for (name, f) in samples::golden_v1() {
        let path = dir("golden/v1").join(format!("{name}.bin"));
        if updating() && !path.exists() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, f.encode().unwrap()).unwrap();
        }
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut r = FrameReader::new();
        r.push(&bytes);
        let back = Frame::decode(&r.next_frame().unwrap().unwrap()).unwrap().unwrap();
        assert_eq!(back, f, "{name}：旧版本编码的样本必须仍能解成同样的值");
    }
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-proto --test compat`
Expected: 编译失败（`samples`、`schema` 不存在）。

- [ ] **Step 3: 实现** `src/schema.rs`、`src/samples.rs`（`lib.rs` 里 `pub mod schema; pub mod samples;`，不加 `cfg(test)`：计划 2 的 daemon 测试也用样本）。线格式扫描只需 varint、64 位、长度分隔、32 位四种线类型（group 视为扫描失败）。

- [ ] **Step 4: 生成基准与黄金文件，再验证**

Run: `BERTH_UPDATE_SCHEMA=1 cargo test -p term-proto --test compat && cargo test -p term-proto`
Expected: 全部通过；`schema/baseline.txt` 每行形如 `Command.10 3 varint`；`golden/v1/` 下每个样本一个 `.bin`。人工看一眼 baseline：每个消息的每个标签都在（样本漏了字段这里会少行）。

- [ ] **Step 5: 证明测试能抓到不兼容的改动**（不提交这个改动）

把 `PaneResize.cols` 的类型临时改成 `string`，运行 `cargo test -p term-proto --test compat`。
Expected: `schema_matches_baseline` 与 `golden_v1_bytes_still_decode` 失败，信息里有 `PaneResize 2 varint`。然后 `git checkout crates/term-proto/src`。

- [ ] **Step 6: 提交**

```bash
git add crates/term-proto
git commit -m "test(proto): schema 快照与黄金字节兼容性测试"
```

---

### Task 4: 同步读写助手与文档

**Files:**
- Create: `crates/term-proto/src/io.rs`
- Modify: `docs/08-protocol-transport.md`（第 1.1 节的 kind 表加 17–24，Ping / Pong 拆分；第 6 节第 5 条与 docs/10 第 2.1 节：attach 改为「经 daemon 转发原始字节」，引用 S1 规格第 5.5 节）、`docs/10-agent-cli.md`
- Test: `crates/term-proto/tests/io.rs`

**Interfaces:**
- Consumes: Task 1、2
- Produces（`term_proto::io`，供 CLI 与测试用的阻塞接口）：
  - `pub fn write_frame<W: std::io::Write>(w: &mut W, f: &Frame) -> Result<(), FrameError>`
  - `pub struct FrameStream<R> { .. }`：`new(r: R) -> Self`、`read(&mut self) -> Result<Option<Frame>, FrameError>`（`Ok(None)` = 对端正常关闭；跳过未知 / 保留 kind 的帧，继续读下一帧；读到半帧时 EOF 报 `FrameError::Decode("truncated")`）
  - `FrameError` 增加 `Io(#[from] std::io::Error)`

- [ ] **Step 1: 写失败的测试** `crates/term-proto/tests/io.rs`：

```rust
use std::io::Cursor;
use term_proto::frame::{encode_raw, FrameError};
use term_proto::frame_msg::Frame;
use term_proto::io::{write_frame, FrameStream};
use term_proto::msg::{Ping, Pong};

#[test]
fn write_then_read_skips_unknown_kinds() {
    let mut buf = Vec::new();
    write_frame(&mut buf, &Frame::Ping(Ping { nonce: 1 })).unwrap();
    buf.extend(encode_raw(250, 0, b"future").unwrap());
    write_frame(&mut buf, &Frame::Pong(Pong { nonce: 2 })).unwrap();
    let mut s = FrameStream::new(Cursor::new(buf));
    assert_eq!(s.read().unwrap(), Some(Frame::Ping(Ping { nonce: 1 })));
    assert_eq!(s.read().unwrap(), Some(Frame::Pong(Pong { nonce: 2 })));
    assert_eq!(s.read().unwrap(), None);
}

#[test]
fn eof_inside_a_frame_is_an_error() {
    let mut buf = Vec::new();
    write_frame(&mut buf, &Frame::Ping(Ping { nonce: 1 })).unwrap();
    buf.truncate(buf.len() - 1);
    let mut s = FrameStream::new(Cursor::new(buf));
    assert!(matches!(s.read(), Err(FrameError::Decode(_))));
}
```

- [ ] **Step 2: 运行确认失败**

Run: `cargo test -p term-proto --test io`
Expected: 编译失败（`io` 模块不存在）。

- [ ] **Step 3: 实现** `src/io.rs`（`FrameStream` 内部用 Task 1 的 `FrameReader`，每次 `read` 8 KiB），更新两份文档。

- [ ] **Step 4: 全量验证**

Run: `cargo test -p term-proto && cargo clippy --workspace --all-targets -- -D warnings && cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
Expected: 测试全部通过，两个目标 clippy 无警告。

- [ ] **Step 5: 提交并跑 CI**

```bash
git add crates/term-proto docs/08-protocol-transport.md docs/10-agent-cli.md
git commit -m "feat(proto): 阻塞读写助手；文档改为 attach 经 daemon 转发"
git push && gh workflow run ci --ref main
```

Expected: 四个作业全绿（`cargo deny` 接受 prost 及其依赖）。

---

## 计划 1 完成标准

- `cargo test -p term-proto` 全绿：帧 7、消息 7、兼容性 4、读写 2。
- `schema/baseline.txt` 与 `golden/v1/` 已提交；Task 3 Step 5 证明它们能抓到不兼容的改动。
- docs/08、docs/10 与 S1 规格一致；CI 三平台全绿。
