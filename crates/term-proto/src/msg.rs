//! S1 的消息类型（docs/08 第 2–3 节的 S1 子集）。字段与标签号只增不减、永不复用（ADR-0010）。

pub const PROTO_MAJOR: u32 = 1;
pub const PROTO_MINOR: u32 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum ClientKind {
    Unknown = 0,
    Cli = 1,
    App = 2,
    Attach = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum Platform {
    Unknown = 0,
    MacOs = 1,
    Linux = 2,
    Windows = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum Reason {
    Unknown = 0,
    Unsupported = 1,
    NotFound = 2,
    Invalid = 3,
    Busy = 4,
    Internal = 5,
    SpawnFailed = 6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum NamedKey {
    Char = 0,
    Enter = 1,
    Tab = 2,
    Escape = 3,
    Backspace = 4,
    Up = 5,
    Down = 6,
    Left = 7,
    Right = 8,
    Home = 9,
    End = 10,
    PageUp = 11,
    PageDown = 12,
    Insert = 13,
    Delete = 14,
    F = 15,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum DetachReason {
    Unknown = 0,
    ClientRequest = 1,
    TakenOver = 2,
    PaneExited = 3,
    DaemonStopping = 4,
}

// ---- 握手 ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct Resume {
    #[prost(string, tag = "1")]
    pub instance: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Hello {
    #[prost(uint32, tag = "1")]
    pub proto_major: u32,
    #[prost(uint32, tag = "2")]
    pub proto_minor: u32,
    #[prost(string, tag = "3")]
    pub client_id: String,
    #[prost(message, optional, tag = "4")]
    pub resume: Option<Resume>,
    #[prost(enumeration = "ClientKind", tag = "5")]
    pub client_kind: i32,
    #[prost(enumeration = "Platform", tag = "6")]
    pub platform: i32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct HelloAck {
    #[prost(string, tag = "1")]
    pub instance: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(string, tag = "3")]
    pub daemon_version: String,
    #[prost(uint32, tag = "4")]
    pub proto_minor: u32,
    /// 非空表示拒绝连接，内容是原因。
    #[prost(string, tag = "5")]
    pub rejected: String,
}

/// 主版本不同拒绝连接（docs/08 第 2 节）；次版本差异靠 caps。
pub fn check_version(hello: &Hello) -> Result<(), String> {
    if hello.proto_major == PROTO_MAJOR {
        Ok(())
    } else {
        Err(format!(
            "协议主版本不兼容：客户端 {}，daemon {}。请升级到同一版本的 berth",
            hello.proto_major, PROTO_MAJOR
        ))
    }
}

// ---- 命令 ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct EnvVar {
    #[prost(bytes = "vec", tag = "1")]
    pub key: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub value: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct NewPane {
    #[prost(string, repeated, tag = "1")]
    pub argv: Vec<String>,
    #[prost(string, tag = "2")]
    pub cwd: String,
    #[prost(uint32, tag = "3")]
    pub cols: u32,
    #[prost(uint32, tag = "4")]
    pub rows: u32,
    #[prost(message, repeated, tag = "5")]
    pub env: Vec<EnvVar>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ClosePane {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint32, tag = "2")]
    pub grace_ms: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SetTitle {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub title: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ClaimSizeOwner {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(bool, tag = "2")]
    pub take: bool,
}

/// 结束 daemon（持有进程继续运行，ADR-0009）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct StopDaemon {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandEnvelope {
    #[prost(uint64, tag = "1")]
    pub cmd_id: u64,
    #[prost(uint64, tag = "2")]
    pub base_epoch: u64,
    /// `None`：未知的（更新版本的）命令，daemon 回 `Rejected { Unsupported }`。
    #[prost(oneof = "command_envelope::Command", tags = "10, 11, 12, 13, 14")]
    pub command: Option<command_envelope::Command>,
}

pub mod command_envelope {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Command {
        #[prost(message, tag = "10")]
        NewPane(super::NewPane),
        #[prost(message, tag = "11")]
        ClosePane(super::ClosePane),
        #[prost(message, tag = "12")]
        SetTitle(super::SetTitle),
        #[prost(message, tag = "13")]
        ClaimSizeOwner(super::ClaimSizeOwner),
        #[prost(message, tag = "14")]
        StopDaemon(super::StopDaemon),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ack {
    #[prost(uint64, tag = "1")]
    pub cmd_id: u64,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    /// `NewPane` 的新 pane id。
    #[prost(string, tag = "3")]
    pub pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Rejected {
    #[prost(uint64, tag = "1")]
    pub cmd_id: u64,
    #[prost(enumeration = "Reason", tag = "2")]
    pub reason: i32,
    #[prost(string, tag = "3")]
    pub message: String,
    #[prost(uint64, tag = "4")]
    pub epoch: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandReply {
    #[prost(oneof = "command_reply::Reply", tags = "1, 2")]
    pub reply: Option<command_reply::Reply>,
}

pub mod command_reply {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Reply {
        #[prost(message, tag = "1")]
        Ack(super::Ack),
        #[prost(message, tag = "2")]
        Rejected(super::Rejected),
    }
}

// ---- 状态 ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneState {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, repeated, tag = "2")]
    pub argv: Vec<String>,
    #[prost(string, tag = "3")]
    pub cwd: String,
    #[prost(uint32, tag = "4")]
    pub cols: u32,
    #[prost(uint32, tag = "5")]
    pub rows: u32,
    #[prost(string, tag = "6")]
    pub title: String,
    #[prost(int32, optional, tag = "7")]
    pub exit_code: Option<i32>,
    #[prost(bool, tag = "8")]
    pub attached: bool,
    #[prost(uint64, tag = "9")]
    pub created_unix_ms: u64,
    #[prost(string, tag = "10")]
    pub holder: String,
    #[prost(bool, tag = "11")]
    pub alive: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Snapshot {
    #[prost(string, tag = "1")]
    pub instance: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(message, repeated, tag = "3")]
    pub panes: Vec<PaneState>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemovePane {
    #[prost(string, tag = "1")]
    pub id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StateOp {
    /// `None`：未知的（更新版本的）操作，客户端跳过并记日志。
    #[prost(oneof = "state_op::Op", tags = "1, 2")]
    pub op: Option<state_op::Op>,
}

pub mod state_op {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "1")]
        UpsertPane(super::PaneState),
        #[prost(message, tag = "2")]
        RemovePane(super::RemovePane),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StatePatch {
    #[prost(uint64, tag = "1")]
    pub epoch: u64,
    #[prost(message, repeated, tag = "2")]
    pub ops: Vec<StateOp>,
}

// ---- 数据流 ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct KeyInput {
    #[prost(enumeration = "NamedKey", tag = "1")]
    pub key: i32,
    /// `key == Char` 时的字符。
    #[prost(uint32, tag = "2")]
    pub ch: u32,
    /// `key == F` 时的编号。
    #[prost(uint32, tag = "3")]
    pub f: u32,
    #[prost(bool, tag = "4")]
    pub shift: bool,
    #[prost(bool, tag = "5")]
    pub alt: bool,
    #[prost(bool, tag = "6")]
    pub ctrl: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneInput {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(oneof = "pane_input::Event", tags = "10, 11, 12")]
    pub event: Option<pane_input::Event>,
}

pub mod pane_input {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Event {
        #[prost(message, tag = "10")]
        Key(super::KeyInput),
        #[prost(string, tag = "11")]
        Text(String),
        /// 已编码的原始字节（attach 与 CLI `--raw`）。
        #[prost(bytes, tag = "12")]
        Raw(Vec<u8>),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneResize {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint32, tag = "2")]
    pub cols: u32,
    #[prost(uint32, tag = "3")]
    pub rows: u32,
}

// ---- 请求 / 应答（查询，不改状态） ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct Capture {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 0 = 整个当前屏幕。
    #[prost(uint32, tag = "2")]
    pub lines: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint64, tag = "1")]
    pub req_id: u64,
    #[prost(oneof = "request::Req", tags = "10")]
    pub req: Option<request::Req>,
}

pub mod request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Req {
        #[prost(message, tag = "10")]
        Capture(super::Capture),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Response {
    #[prost(uint64, tag = "1")]
    pub req_id: u64,
    #[prost(oneof = "response::Resp", tags = "10, 11")]
    pub resp: Option<response::Resp>,
}

pub mod response {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Resp {
        #[prost(string, tag = "10")]
        CaptureText(String),
        #[prost(message, tag = "11")]
        Error(super::Rejected),
    }
}

// ---- attach（S1 规格第 5.5 节） ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct Attach {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint32, tag = "2")]
    pub cols: u32,
    #[prost(uint32, tag = "3")]
    pub rows: u32,
    #[prost(bool, tag = "4")]
    pub force: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AttachReply {
    #[prost(bool, tag = "1")]
    pub accepted: bool,
    #[prost(enumeration = "Reason", tag = "2")]
    pub reason: i32,
    #[prost(string, tag = "3")]
    pub message: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AttachOutput {
    #[prost(bytes = "vec", tag = "1")]
    pub bytes: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Detach {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Detached {
    #[prost(enumeration = "DetachReason", tag = "1")]
    pub reason: i32,
}

// ---- 连接 ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ping {
    #[prost(uint64, tag = "1")]
    pub nonce: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Pong {
    #[prost(uint64, tag = "1")]
    pub nonce: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Bye {}
