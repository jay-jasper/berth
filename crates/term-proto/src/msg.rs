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
    /// 一直连着看变化的 CLI（`berth inbox --follow`）：算「有客户端在线」（S2b Feed）。
    Follow = 4,
    /// 别的机器的窗口来答一个请求（ADE F5 侧栏）：和窗口一样能批准，但不算窗口——剪贴板询问、开网页不交给它。
    Approver = 5,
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
    /// agent 正停着等用户确认：这时送进去的字会被当成对确认的回答（`pane prompt --wait` 拒绝）。
    AgentBlocked = 7,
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
    // S4a 新增。不认识这些值的旧 daemon 会丢掉这次按键（不会错发别的键）。
    /// 小键盘的数字，哪一个在 `f` 里（0–9）。
    KpDigit = 16,
    KpDecimal = 17,
    KpDivide = 18,
    KpMultiply = 19,
    KpSubtract = 20,
    KpAdd = 21,
    KpEnter = 22,
    KpEqual = 23,
    KpSeparator = 24,
    KpBegin = 25,
    CapsLock = 26,
    ScrollLock = 27,
    NumLock = 28,
    PrintScreen = 29,
    Pause = 30,
    Menu = 31,
    /// 修饰键自己，哪一个在 `f` 里：0–5 左边的 Shift / Control / Alt / Super / Hyper / Meta，
    /// 6–11 右边的同一组，12、13 是 ISO Level 3 / Level 5 Shift。
    Modifier = 32,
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
    /// 要告诉用户的事（S6e：远端没开 linger）。
    #[prost(string, repeated, tag = "6")]
    pub warnings: Vec<String>,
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
    /// 在这个 worktree 里开（S3c）：给了就以它的路径为 cwd，并归属它。
    #[prost(string, tag = "6")]
    pub worktree: String,
    /// pane 的标题（S3c：「准备」pane、默认 pane 的名字）。空 = 用命令名。
    #[prost(string, tag = "7")]
    pub title: String,
    /// 在这个 pane 的当前目录里开（S5c；知道的话，否则用 `cwd`）。
    #[prost(string, tag = "8")]
    pub near: String,
    /// 放进这个终端标签（在当前栏右边分）；空 = 新开一个终端标签。
    #[prost(string, tag = "9")]
    pub tab: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ClosePane {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint32, tag = "2")]
    pub grace_ms: u32,
    /// 先留一阵（`Ack.undo_secs`），期间能用 `UndoClose` 恢复。S5d 新增。
    #[prost(bool, tag = "3")]
    pub undo: bool,
}

/// 分栏树的一个节点：叶子（`pane` 非空）或一层分栏（`children` 非空）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct LayoutNode {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 上下排；false = 左右排。
    #[prost(bool, tag = "2")]
    pub vertical: bool,
    #[prost(message, repeated, tag = "3")]
    pub children: Vec<LayoutNode>,
    /// 沿上一层方向的尺寸（点）；0 = 均分。
    #[prost(uint32, tag = "4")]
    pub size: u32,
}

/// 一个系统窗口的布局。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WindowLayout {
    #[prost(message, optional, tag = "1")]
    pub root: Option<LayoutNode>,
    /// 当前栏的 pane。
    #[prost(string, tag = "2")]
    pub focused: String,
}

/// 改动标签：看哪个 pane 的改动（与 `berth review` 一样）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewTab {
    #[prost(string, tag = "1")]
    pub pane: String,
}

/// 文件标签：只看。
#[derive(Clone, PartialEq, prost::Message)]
pub struct FileTab {
    #[prost(string, tag = "1")]
    pub path: String,
    /// 打开时跳到哪一行（从 1 开始；0 = 开头）。
    #[prost(uint32, tag = "2")]
    pub line: u32,
}

/// 工作区里的一个标签（工作区与标签页规格 5.1）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct Tab {
    /// daemon 分配，不复用。
    #[prost(string, tag = "1")]
    pub id: String,
    /// 空 = 自动（终端：当前栏 pane 的名字；改动：「改动」；文件：文件名）。
    #[prost(string, tag = "2")]
    pub title: String,
    #[prost(oneof = "tab::Kind", tags = "3, 4, 5")]
    pub kind: Option<tab::Kind>,
}

pub mod tab {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Kind {
        /// 终端：分屏树与当前栏。
        #[prost(message, tag = "3")]
        Terminal(super::WindowLayout),
        #[prost(message, tag = "4")]
        Review(super::ReviewTab),
        #[prost(message, tag = "5")]
        File(super::FileTab),
    }
}

/// 工作区：一个 worktree（`worktree` 非空）或一个普通目录。
#[derive(Clone, PartialEq, prost::Message)]
pub struct Workspace {
    /// `wt:<worktree id>` 或 `dir:<路径的哈希>`。
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub worktree: String,
    /// 工作区的目录（worktree 的路径，或目录工作区的路径）。
    #[prost(string, tag = "3")]
    pub path: String,
    #[prost(message, repeated, tag = "4")]
    pub tabs: Vec<Tab>,
    /// 最后一次切到的标签。
    #[prost(string, tag = "5")]
    pub active: String,
    /// 放手程度（ADE F4）：0 谨慎（缺省）、1 常规、2 放手。
    #[prost(uint32, tag = "6")]
    pub level: u32,
}

/// 改一个工作区的放手程度；pane 里的程序不能改（与批准仓库命令同一个判断）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct SetWorkspaceLevel {
    #[prost(string, tag = "1")]
    pub workspace: String,
    #[prost(uint32, tag = "2")]
    pub level: u32,
}

/// 一个窗口在看哪个工作区的哪个标签。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WindowView {
    #[prost(string, tag = "1")]
    pub workspace: String,
    #[prost(string, tag = "2")]
    pub tab: String,
}

/// 窗口程序上报：现在开着哪些窗口（整份替换；重启 Berth 时照它开回来）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct SaveWindows {
    #[prost(message, repeated, tag = "1")]
    pub windows: Vec<WindowView>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoveWorkspace {
    #[prost(string, tag = "1")]
    pub id: String,
}

/// 开一个改动 / 文件标签，或用已经开好的 pane 组一个终端标签（布局模板）。只开终端时用 `NewPane`。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TabNew {
    #[prost(string, tag = "1")]
    pub workspace: String,
    /// 只看 `kind`（与 `title`）；`id` 忽略。
    #[prost(message, optional, tag = "2")]
    pub tab: Option<Tab>,
    /// 放在哪个标签后面；空 = 最后。
    #[prost(string, tag = "3")]
    pub after: String,
    /// 在 pane 里运行的命令：那个 pane 的 id（只许动它所在工作区的标签）。
    #[prost(string, tag = "4")]
    pub from_pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TabClose {
    #[prost(string, tag = "1")]
    pub tab: String,
    /// 在 pane 里运行的命令：那个 pane 的 id（只许动它所在工作区的标签）。
    #[prost(string, tag = "2")]
    pub from_pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TabSelect {
    #[prost(string, tag = "1")]
    pub workspace: String,
    #[prost(string, tag = "2")]
    pub tab: String,
    /// 在 pane 里运行的命令：那个 pane 的 id（只许动它所在工作区的标签）。
    #[prost(string, tag = "3")]
    pub from_pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TabMove {
    #[prost(string, tag = "1")]
    pub tab: String,
    #[prost(uint32, tag = "2")]
    pub index: u32,
    /// 在 pane 里运行的命令：那个 pane 的 id（只许动它所在工作区的标签）。
    #[prost(string, tag = "3")]
    pub from_pane: String,
}

/// 窗口改了一个终端标签的分屏（分屏、关栏、拖分隔条）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TabSetLayout {
    #[prost(string, tag = "1")]
    pub tab: String,
    #[prost(message, optional, tag = "2")]
    pub layout: Option<WindowLayout>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TabRename {
    #[prost(string, tag = "1")]
    pub tab: String,
    #[prost(string, tag = "2")]
    pub title: String,
    /// 在 pane 里运行的命令：那个 pane 的 id（只许动它所在工作区的标签）。
    #[prost(string, tag = "3")]
    pub from_pane: String,
}

/// daemon 存盘用：工作区、窗口列表与下一个标签号。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WorkspaceStore {
    #[prost(message, repeated, tag = "1")]
    pub workspaces: Vec<Workspace>,
    #[prost(message, repeated, tag = "2")]
    pub windows: Vec<WindowView>,
    #[prost(uint64, tag = "3")]
    pub next_tab: u64,
}

/// 所有窗口的布局，整份替换（分屏规格 3.5）。只收窗口程序发的。
#[derive(Clone, PartialEq, prost::Message)]
pub struct SaveLayout {
    #[prost(message, repeated, tag = "1")]
    pub windows: Vec<WindowLayout>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct OpenLayout {
    #[prost(message, optional, tag = "1")]
    pub window: Option<WindowLayout>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SleepPane {
    #[prost(string, tag = "1")]
    pub pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WakePane {
    #[prost(string, tag = "1")]
    pub pane: String,
}

/// 在原 pane 里换一个进程（tmux 的 `respawn-pane`）：id、名字、侧栏位置不变。
#[derive(Clone, PartialEq, prost::Message)]
pub struct RespawnPane {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 空 = 默认 shell。
    #[prost(string, repeated, tag = "2")]
    pub argv: Vec<String>,
    /// 空 = 沿用原来的目录。
    #[prost(string, tag = "3")]
    pub cwd: String,
    #[prost(message, repeated, tag = "4")]
    pub env: Vec<EnvVar>,
    /// 进程还在时先结束它；不给就拒绝。
    #[prost(bool, tag = "5")]
    pub kill: bool,
}

/// 机器重启后：恢复哪些 pane、丢掉哪些；以后自动恢复哪些 agent（只认窗口发来的）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct Restore {
    #[prost(string, repeated, tag = "1")]
    pub restore: Vec<String>,
    #[prost(string, repeated, tag = "2")]
    pub discard: Vec<String>,
    #[prost(string, repeated, tag = "3")]
    pub auto: Vec<String>,
}

/// 恢复一个刚关掉的 pane（S5d）。`Ack.pane` 是它的 id。
#[derive(Clone, PartialEq, prost::Message)]
pub struct UndoClose {
    /// 空 = 最近关的那个。
    #[prost(string, tag = "1")]
    pub pane: String,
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
    #[prost(
        oneof = "command_envelope::Command",
        tags = "10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37"
    )]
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
        /// agent 的 hook 事件（`berth hook`，S2a）。daemon 按连接的对端 pid 归属 pane。
        #[prost(message, tag = "15")]
        Hook(super::Hook),
        /// 用户看过了 / 标为未读（S2a）。
        #[prost(message, tag = "16")]
        MarkSeen(super::MarkSeen),
        /// 收件箱条目标为已读 / 未读（S2b）。
        #[prost(message, tag = "17")]
        MarkRead(super::MarkRead),
        /// `berth notify`：往收件箱加一条通知（S2b）。
        #[prost(message, tag = "18")]
        Notify(super::Notify),
        /// 回答一个 Feed 请求（S2b）。
        #[prost(message, tag = "19")]
        AnswerFeed(super::AnswerFeed),
        /// 窗口报告用户正看着哪个 pane（S2b Feed 的立即交还）。
        #[prost(message, tag = "20")]
        SetFocus(super::SetFocus),
        #[prost(message, tag = "21")]
        UndoClose(super::UndoClose),
        /// 恢复或丢掉进程已经不在的 pane（S6c）。
        #[prost(message, tag = "22")]
        Restore(super::Restore),
        #[prost(message, tag = "23")]
        RespawnPane(super::RespawnPane),
        #[prost(message, tag = "24")]
        SaveLayout(super::SaveLayout),
        #[prost(message, tag = "25")]
        NotifyTest(super::NotifyTest),
        #[prost(message, tag = "26")]
        ToggleBookmark(super::ToggleBookmark),
        /// 让一个闲着的 agent pane 休眠；不满足条件时拒绝并说明。
        #[prost(message, tag = "27")]
        SleepPane(super::SleepPane),
        #[prost(message, tag = "28")]
        WakePane(super::WakePane),
        /// 叫一个窗口按这个布局开一个新窗口（`berth layout open`；pane 已经开好）。
        #[prost(message, tag = "29")]
        OpenLayout(super::OpenLayout),
        #[prost(message, tag = "30")]
        TabNew(super::TabNew),
        #[prost(message, tag = "31")]
        TabClose(super::TabClose),
        #[prost(message, tag = "32")]
        TabSelect(super::TabSelect),
        #[prost(message, tag = "33")]
        TabMove(super::TabMove),
        #[prost(message, tag = "34")]
        TabSetLayout(super::TabSetLayout),
        #[prost(message, tag = "35")]
        TabRename(super::TabRename),
        #[prost(message, tag = "36")]
        SaveWindows(super::SaveWindows),
        #[prost(message, tag = "37")]
        SetWorkspaceLevel(super::SetWorkspaceLevel),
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
    /// `Hook` 要写到 hook 的 stdout 的内容（其余命令为空，S2a）。
    #[prost(string, tag = "4")]
    pub output: String,
    /// `ClosePane`：这么多秒之内能恢复；0 = 已经结束了。S5d 新增。
    #[prost(uint32, tag = "5")]
    pub undo_secs: u32,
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
    /// 输出计数（S1b）：pane 每有一块新输出加 1。补丁里的值可能落后于 `PaneActivity`，
    /// 客户端取见过的最大值。
    #[prost(uint64, tag = "12")]
    pub out_seq: u64,
    /// agent 状态（S2a；没有 agent 时为 None）。
    #[prost(message, optional, tag = "13")]
    pub status: Option<PaneStatus>,
    /// 所属 worktree 的 id（S3c；新建时按 cwd 定，之后不变）。空 = 不属于已知的 worktree。
    #[prost(string, tag = "14")]
    pub worktree: String,
    /// shell 报的当前目录（S5c）。程序给的，只用来显示。空 = 没报过。
    #[prost(string, tag = "15")]
    pub now_in: String,
    /// 进程已经不在了（机器重启过），可以恢复（S6c）。
    #[prost(bool, tag = "16")]
    pub restorable: bool,
    /// 恢复时接着哪个 agent 的会话：`claude`、`codex`；空 = 只在原目录开 shell。
    #[prost(string, tag = "17")]
    pub resume: String,
    /// pane 里的程序正在监听的 TCP 端口（S6d），按端口号排好。
    #[prost(message, repeated, tag = "18")]
    pub ports: Vec<ListenPort>,
    /// 用户起的名字（`SetTitle`；持久化）。空 = 没起过。`title` 只放程序设的标题（pane 命名规格 3.1）。
    #[prost(string, tag = "19")]
    pub name: String,
    /// agent 总结的名字（配置 `[naming] summarize`，默认关；不持久化）。空 = 没有。
    #[prost(string, tag = "20")]
    pub summary: String,
    /// 机器重启后恢复出来的：它顶替的那个旧 pane 的 id。显示着旧的那一栏换成它（分屏规格 3.5）。
    #[prost(string, tag = "21")]
    pub replaces: String,
    /// 休眠着（进程停了，画面留着）：`WakePane` 接回会话。
    #[prost(bool, tag = "22")]
    pub asleep: bool,
    /// 交给它的、还没做完的活（P4 K），daemon 写好的一句：「2 件活 · 在做 task 5」。空 = 没有。
    #[prost(string, tag = "23")]
    pub tasks: String,
    /// 它的浏览器标签页现在的地址（P4 L）；空 = 没开过。
    #[prost(string, tag = "24")]
    pub browser: String,
    /// 是 Chat pane（ACP 卡片流，P4 M）：没有终端，内容用 `ChatRequest.Read` 取。
    #[prost(bool, tag = "25")]
    pub chat: bool,
}

/// 一个正在监听的 TCP 端口（S6d）。
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct ListenPort {
    #[prost(uint32, tag = "1")]
    pub port: u32,
    /// 监听的地址（`127.0.0.1`、`::`、`0.0.0.0`…）。
    #[prost(string, tag = "2")]
    pub addr: String,
    /// 监听它的进程名。
    #[prost(string, tag = "3")]
    pub name: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Snapshot {
    #[prost(string, tag = "1")]
    pub instance: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(message, repeated, tag = "3")]
    pub panes: Vec<PaneState>,
    /// 收件箱（S2b），按 id 升序。
    #[prost(message, repeated, tag = "4")]
    pub attention: Vec<AttentionItem>,
    /// 挂起的 Feed 请求（S2b），按 id 升序。
    #[prost(message, repeated, tag = "5")]
    pub feed: Vec<FeedRequest>,
    /// 已知的仓库与它们的 worktree（S3c）。
    #[prost(message, repeated, tag = "6")]
    pub repos: Vec<RepoState>,
    #[prost(message, repeated, tag = "7")]
    pub worktrees: Vec<WorktreeState>,
    /// 存着的窗口布局（分屏规格 3.5）：窗口程序启动后第一次连上时用。
    #[prost(message, repeated, tag = "8")]
    pub layouts: Vec<WindowLayout>,
    /// 工作区与它们的标签（工作区与标签页规格）。
    #[prost(message, repeated, tag = "9")]
    pub workspaces: Vec<Workspace>,
    /// 上次开着的窗口：窗口程序启动后照它开回来。
    #[prost(message, repeated, tag = "10")]
    pub windows: Vec<WindowView>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemovePane {
    #[prost(string, tag = "1")]
    pub id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StateOp {
    /// `None`：未知的（更新版本的）操作，客户端跳过并记日志。
    #[prost(
        oneof = "state_op::Op",
        tags = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16"
    )]
    pub op: Option<state_op::Op>,
}

pub mod state_op {
    // PaneState 比 RemovePane 大得多；补丁里装箱只多一次分配，不值得为它改 prost 的 oneof。
    #[allow(clippy::large_enum_variant)]
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "1")]
        UpsertPane(super::PaneState),
        #[prost(message, tag = "2")]
        RemovePane(super::RemovePane),
        /// 收件箱条目新增或变化（S2b）。
        #[prost(message, tag = "3")]
        UpsertAttention(super::AttentionItem),
        #[prost(message, tag = "4")]
        RemoveAttention(super::RemoveAttention),
        /// Feed 请求新增或变化（S2b）。
        #[prost(message, tag = "5")]
        UpsertFeed(super::FeedRequest),
        #[prost(message, tag = "6")]
        RemoveFeed(super::RemoveFeed),
        /// 该弹系统通知（S2b；不进快照，窗口决定弹不弹）。
        #[prost(message, tag = "7")]
        Notify(super::NotifyEvent),
        /// 某个工作区的批注 / 回滚变了（S3b；不进快照，打开着的审查窗口据此重新拉取）。
        #[prost(message, tag = "8")]
        ReviewChanged(super::ReviewChanged),
        /// 仓库新增或变化（S3c）。
        #[prost(message, tag = "9")]
        UpsertRepo(super::RepoState),
        #[prost(message, tag = "10")]
        RemoveRepo(super::RemoveRepo),
        /// worktree 新增或变化（S3c；含新建 / 删除的进度）。
        #[prost(message, tag = "11")]
        UpsertWorktree(super::WorktreeState),
        #[prost(message, tag = "12")]
        RemoveWorktree(super::RemoveWorktree),
        /// 按这个布局开一个新窗口（不进快照；只发给一个窗口程序）。
        #[prost(message, tag = "13")]
        OpenWindow(super::WindowLayout),
        /// 工作区（含标签）新增或变化（整份替换）。
        #[prost(message, tag = "14")]
        UpsertWorkspace(super::Workspace),
        #[prost(message, tag = "15")]
        RemoveWorkspace(super::RemoveWorkspace),
        /// 窗口列表变了（窗口程序启动时照它开回来）。
        #[prost(message, tag = "16")]
        Windows(super::SaveWindows),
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
    // S4a 新增：窗口层给得出的才填，给不出的留缺省。
    /// Super（Windows 键 / Command 键）。
    #[prost(bool, tag = "7")]
    pub sup: bool,
    #[prost(bool, tag = "8")]
    pub hyper: bool,
    #[prost(bool, tag = "9")]
    pub meta: bool,
    #[prost(bool, tag = "10")]
    pub caps_lock: bool,
    #[prost(bool, tag = "11")]
    pub num_lock: bool,
    /// 0 按下、1 长按重复、2 松开。
    #[prost(uint32, tag = "12")]
    pub kind: u32,
    /// 这次按键产生的文字（一个码点；0 = 没有）。
    #[prost(uint32, tag = "13")]
    pub text: u32,
    /// 按着 Shift 时这个键位产生的字符（0 = 不知道）。
    #[prost(uint32, tag = "14")]
    pub shifted: u32,
    /// 标准（US）布局下这个键位的字符（0 = 不知道）。
    #[prost(uint32, tag = "15")]
    pub base: u32,
}

/// 一次鼠标事件（S4a）。程序开了鼠标上报时 daemon 把它编码后写给程序，否则丢掉。
#[derive(Clone, PartialEq, prost::Message)]
pub struct MouseInput {
    /// 0 按下、1 松开、2 移动。
    #[prost(uint32, tag = "1")]
    pub kind: u32,
    /// 0 没有（没按键的移动）、1 左、2 中、3 右、4–7 滚轮上 / 下 / 左 / 右、8 起是额外的按钮。
    #[prost(uint32, tag = "2")]
    pub button: u32,
    /// 格子坐标，0 起。
    #[prost(uint32, tag = "3")]
    pub x: u32,
    #[prost(uint32, tag = "4")]
    pub y: u32,
    #[prost(bool, tag = "5")]
    pub shift: bool,
    #[prost(bool, tag = "6")]
    pub alt: bool,
    #[prost(bool, tag = "7")]
    pub ctrl: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneInput {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(oneof = "pane_input::Event", tags = "10, 11, 12, 13, 14, 15")]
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
        /// 粘贴的文本：daemon 按 pane 当前的 bracketed paste 模式决定是否包裹（S1b）。
        #[prost(string, tag = "13")]
        Paste(String),
        /// 鼠标（S4a）。
        #[prost(message, tag = "14")]
        Mouse(super::MouseInput),
        /// 这个 pane 得到（true）/ 失去（false）了键盘焦点（S4a）：程序开了焦点上报才会收到。
        #[prost(bool, tag = "15")]
        Focus(bool),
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
    /// 一个单元格的像素大小（S4a）；0 = 不知道。程序问文字区的像素大小时用。
    #[prost(uint32, tag = "4")]
    pub cell_width: u32,
    #[prost(uint32, tag = "5")]
    pub cell_height: u32,
}

// ---- 请求 / 应答（查询，不改状态） ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct Capture {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 0 = 整个当前屏幕。
    #[prost(uint32, tag = "2")]
    pub lines: u32,
    /// 屏幕末尾的空行也带上（tmux shim 按行号裁）。旧 daemon 不认：照旧去掉。
    #[prost(bool, tag = "3")]
    pub keep_blank: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint64, tag = "1")]
    pub req_id: u64,
    #[prost(
        oneof = "request::Req",
        tags = "10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33"
    )]
    pub req: Option<request::Req>,
}

pub mod request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Req {
        #[prost(message, tag = "10")]
        Capture(super::Capture),
        /// 本轮 / 未提交 / 相对分支的改动（S3a）。
        #[prost(message, tag = "11")]
        Diff(super::DiffRequest),
        /// 一个 pane 的回合列表（S3a）。
        #[prost(message, tag = "12")]
        Turns(super::TurnsRequest),
        /// 批注、回传、回滚（S3b）。
        #[prost(message, tag = "13")]
        Review(super::ReviewRequest),
        /// 仓库与 worktree（S3c）。
        #[prost(message, tag = "14")]
        Worktree(super::WorktreeRequest),
        /// 把一段文字交给 pane 里的 agent（S5d）。
        #[prost(message, tag = "15")]
        Prompt(super::PromptRequest),
        /// pane 的当前目录底下有哪些文件（S5d）。
        #[prost(message, tag = "16")]
        Files(super::FilesRequest),
        /// pane 的 agent 状态依据什么（S5d）。
        #[prost(message, tag = "17")]
        Explain(super::ExplainRequest),
        /// 打开一个链接（`berth open`，S6d）。
        #[prost(message, tag = "18")]
        Open(super::OpenRequest),
        /// 存下一张图片（Compose 框里贴的、拖的）；只收窗口发的。
        #[prost(message, tag = "19")]
        PutFile(super::PutFileRequest),
        /// 快捷命令：列出，或者跑一条。
        #[prost(message, tag = "20")]
        Commands(super::CommandsRequest),
        /// 一个文件的每一行是哪一轮改的。
        #[prost(message, tag = "21")]
        Blame(super::BlameRequest),
        /// 编排：派活、回执、列出（P4 K）。
        #[prost(message, tag = "22")]
        Task(super::TaskRequest),
        /// 外部浏览器：打开、快照、点击、填写、截图、拾取元素（P4 L）。
        #[prost(message, tag = "23")]
        Browser(super::BrowserRequest),
        /// ACP 卡片流：开一个 Chat pane、发话、读卡片、取消（P4 M）。
        #[prost(message, tag = "24")]
        Chat(super::ChatRequest),
        /// 提示词库：全局与这个 pane 所在仓库的（ADE F1）。
        #[prost(message, tag = "25")]
        Prompts(super::PromptsRequest),
        /// GitHub issue：列出开着的，或者看一个（ADE F2）。
        #[prost(message, tag = "26")]
        Issues(super::IssuesRequest),
        /// 局域网网页远程控制：状态、配对码、吊销（ADE F6）。
        #[prost(message, tag = "27")]
        RemoteControl(super::RemoteControlRequest),
        /// 现代输入框的补全（终端像 Mac 的 spec B5）。
        #[prost(message, tag = "28")]
        Complete(super::CompleteRequest),
        /// 这台机器上执行过的命令（自动建议、⌃R 搜索）。
        #[prost(message, tag = "29")]
        History(super::HistoryRequest),
        /// daemon 的运行状况（`berth doctor`、`berth daemon stats`）。
        #[prost(message, tag = "30")]
        Stats(super::StatsRequest),
        /// 让 pane 所在机器上的 agent 写一条命令（输入框的 `#`、⌘↩、Agent 模式；远程窗口也能用）。
        #[prost(message, tag = "31")]
        WriteCommand(super::WriteCommandRequest),
        /// pane 所在分支最近一次失败的 CI 日志交给它的 agent（在 pane 所在的机器上跑 `gh`）。
        #[prost(message, tag = "32")]
        CiFix(super::CiFixRequest),
        /// AI 供应商（设置里的 AI 页）：在 daemon 这台机器上查状态、拉模型、测连接、存删 key。
        #[prost(message, tag = "33")]
        Ai(super::AiRequest),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Response {
    #[prost(uint64, tag = "1")]
    pub req_id: u64,
    #[prost(
        oneof = "response::Resp",
        tags = "10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34"
    )]
    pub resp: Option<response::Resp>,
}

pub mod response {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Resp {
        #[prost(string, tag = "10")]
        CaptureText(String),
        #[prost(message, tag = "11")]
        Error(super::Rejected),
        #[prost(message, tag = "12")]
        Diff(super::DiffReply),
        #[prost(message, tag = "13")]
        Turns(super::TurnsReply),
        #[prost(message, tag = "14")]
        Review(super::ReviewReply),
        #[prost(message, tag = "15")]
        Worktree(super::WorktreeReply),
        #[prost(message, tag = "16")]
        Prompt(super::PromptReply),
        #[prost(message, tag = "17")]
        Files(super::FilesReply),
        #[prost(message, tag = "18")]
        Explain(super::ExplainReply),
        #[prost(message, tag = "19")]
        Open(super::OpenReply),
        #[prost(message, tag = "20")]
        PutFile(super::PutFileReply),
        #[prost(message, tag = "21")]
        Commands(super::CommandsReply),
        #[prost(message, tag = "22")]
        Blame(super::BlameReply),
        #[prost(message, tag = "23")]
        Task(super::TaskReply),
        #[prost(message, tag = "24")]
        Browser(super::BrowserReply),
        #[prost(message, tag = "25")]
        Chat(super::ChatReply),
        #[prost(message, tag = "26")]
        Prompts(super::PromptsReply),
        #[prost(message, tag = "27")]
        Issues(super::IssuesReply),
        #[prost(message, tag = "28")]
        RemoteControl(super::RemoteControlReply),
        #[prost(message, tag = "29")]
        Complete(super::CompleteReply),
        #[prost(message, tag = "30")]
        History(super::HistoryReply),
        #[prost(message, tag = "31")]
        Stats(super::StatsReply),
        #[prost(message, tag = "32")]
        WriteCommand(super::WriteCommandReply),
        #[prost(message, tag = "33")]
        CiFix(super::CiFixReply),
        #[prost(message, tag = "34")]
        Ai(super::AiReply),
    }
}

/// 让 agent 写一条命令：哪个 pane（用它的目录、它所在机器的 agent）、想做什么。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WriteCommandRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub ask: String,
}

/// 写出来的命令；没写成时 `error` 说为什么。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WriteCommandReply {
    #[prost(string, tag = "1")]
    pub command: String,
    #[prost(string, tag = "2")]
    pub error: String,
}

/// `op`：`status`、`models`、`test`、`key-set`、`key-rm`（daemon 只认这几个）。
/// `secret` 只在 `key-set` 时有：daemon 交给子进程的标准输入，不进日志、不回传。
#[derive(Clone, PartialEq, prost::Message)]
pub struct AiRequest {
    #[prost(string, tag = "1")]
    pub op: String,
    #[prost(string, tag = "2")]
    pub provider: String,
    #[prost(string, tag = "3")]
    pub secret: String,
    #[prost(string, tag = "4")]
    pub base_url: String,
}

/// `berth ai <op> --json` 的输出（一行 JSON）；没做成时 `error` 说为什么。
#[derive(Clone, PartialEq, prost::Message)]
pub struct AiReply {
    #[prost(string, tag = "1")]
    pub json: String,
    #[prost(string, tag = "2")]
    pub error: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CiFixRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
}

/// `sent`：交给 agent 了；没交（没有失败的 CI、出错）时 `message` 说为什么。
#[derive(Clone, PartialEq, prost::Message)]
pub struct CiFixReply {
    #[prost(bool, tag = "1")]
    pub sent: bool,
    #[prost(string, tag = "2")]
    pub message: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StatsRequest {}

/// daemon 的运行状况：版本、跑了多久、多少 pane / 连接（几个落后）、处理过多少条消息、排着多少条、
/// 上次问以来最慢的一条（毫秒、是什么）、上次存检查点花了多久、各 pane 的历史占用。
#[derive(Clone, PartialEq, prost::Message)]
pub struct StatsReply {
    #[prost(string, tag = "1")]
    pub version: String,
    #[prost(uint64, tag = "2")]
    pub uptime_s: u64,
    #[prost(uint32, tag = "3")]
    pub panes: u32,
    #[prost(uint32, tag = "4")]
    pub conns: u32,
    #[prost(uint32, tag = "5")]
    pub lagging_conns: u32,
    #[prost(uint64, tag = "6")]
    pub handled: u64,
    #[prost(uint64, tag = "7")]
    pub inbound_queue: u64,
    #[prost(uint32, tag = "8")]
    pub slowest_ms: u32,
    #[prost(string, tag = "9")]
    pub slowest_kind: String,
    #[prost(uint32, tag = "10")]
    pub checkpoint_ms: u32,
    #[prost(message, repeated, tag = "11")]
    pub pane_stats: Vec<PaneStats>,
}

/// 一个 pane：历史占了多少字节（上限多少）、几个窗口在看。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneStats {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub history_bytes: u64,
    #[prost(uint64, tag = "3")]
    pub history_limit: u64,
    #[prost(uint32, tag = "4")]
    pub subscribers: u32,
}

/// 补全：pane（在它的当前目录里补文件）、框里的字、光标（字节位置）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct CompleteRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub text: String,
    #[prost(uint32, tag = "3")]
    pub caret: u32,
}

/// 候选替换从 `from`（字节位置）到光标的那一段。
#[derive(Clone, PartialEq, prost::Message)]
pub struct CompleteReply {
    #[prost(uint32, tag = "1")]
    pub from: u32,
    #[prost(string, repeated, tag = "2")]
    pub items: Vec<String>,
}

/// 历史：`query` 空 = 最近的；不空 = 模糊搜索。
#[derive(Clone, PartialEq, prost::Message)]
pub struct HistoryRequest {
    #[prost(string, tag = "1")]
    pub query: String,
    #[prost(uint32, tag = "2")]
    pub limit: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct HistoryReply {
    #[prost(message, repeated, tag = "1")]
    pub entries: Vec<HistoryEntry>,
}

/// 执行过的一条命令：字、在哪个目录、什么时候（Unix 秒）、退出码（不知道是 -1）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct HistoryEntry {
    #[prost(string, tag = "1")]
    pub text: String,
    #[prost(string, tag = "2")]
    pub cwd: String,
    #[prost(uint64, tag = "3")]
    pub time_unix: u64,
    #[prost(sint32, tag = "4")]
    pub exit: i32,
}

/// 远程控制：`pair` 要一个新的配对码，`revoke` 吊销一台设备；都不给 = 只看状态。配对、吊销不收 pane 里发的。
#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoteControlRequest {
    #[prost(bool, tag = "1")]
    pub pair: bool,
    #[prost(string, tag = "2")]
    pub revoke: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoteControlReply {
    /// 监听的地址；空 = 没开。
    #[prost(string, tag = "1")]
    pub listen: String,
    #[prost(string, tag = "2")]
    pub fingerprint: String,
    #[prost(string, tag = "3")]
    pub code: String,
    #[prost(message, repeated, tag = "4")]
    pub devices: Vec<RemoteDevice>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoteDevice {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(uint64, tag = "3")]
    pub created_unix: u64,
}

/// 列出提示词：`pane` 定仓库（空 = 只要全局的）；`dir` 是仓库里的任意目录（`pane` 空时用）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PromptsRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub dir: String,
}

/// `dir`：仓库里的任意目录；`number` 为 0 = 列出开着的，否则看这一个（带正文与最近的评论）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct IssuesRequest {
    #[prost(string, tag = "1")]
    pub dir: String,
    #[prost(uint64, tag = "2")]
    pub number: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct IssuesReply {
    #[prost(message, repeated, tag = "1")]
    pub issues: Vec<IssueInfo>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct IssueInfo {
    #[prost(uint64, tag = "1")]
    pub number: u64,
    #[prost(string, tag = "2")]
    pub title: String,
    #[prost(string, tag = "3")]
    pub body: String,
    #[prost(string, repeated, tag = "4")]
    pub labels: Vec<String>,
    #[prost(string, tag = "5")]
    pub url: String,
    /// 最近几条评论：「作者: 内容」。
    #[prost(string, repeated, tag = "6")]
    pub comments: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PromptsReply {
    #[prost(message, repeated, tag = "1")]
    pub items: Vec<PromptItem>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PromptItem {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub description: String,
    #[prost(string, tag = "3")]
    pub body: String,
}

/// 交给 agent 一段文字（当作粘贴）。前台是 shell、没检测到 agent、没开括号粘贴、agent 正等用户回答时拒绝。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PromptRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub text: String,
    /// 只填进输入框，不按回车。
    #[prost(bool, tag = "3")]
    pub no_submit: bool,
    /// 等这一轮做完才回复（agent 完成、出错或停下来等确认）；agent 正在等确认时不送。
    #[prost(bool, tag = "4")]
    pub wait: bool,
    /// 等多久（毫秒；0 = 10 分钟）。
    #[prost(uint32, tag = "5")]
    pub timeout_ms: u32,
}

/// 写进去了。等了的话：这一轮的回合号、agent 现在的状态、屏幕最后几行；`timed_out`：没等到。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PromptReply {
    #[prost(uint64, tag = "1")]
    pub turn: u64,
    #[prost(enumeration = "AgentState", tag = "2")]
    pub state: i32,
    #[prost(string, tag = "3")]
    pub tail: String,
    #[prost(bool, tag = "4")]
    pub timed_out: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FilesRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FilesReply {
    /// 相对 pane 的当前目录；被 git 忽略的不在里面。
    #[prost(string, repeated, tag = "1")]
    pub paths: Vec<String>,
    /// 太多，只给了一部分。
    #[prost(bool, tag = "2")]
    pub truncated: bool,
}

/// 按轮标注：`pane` 的各轮里，`path` 的每一行最后是哪一轮改的。
#[derive(Clone, PartialEq, prost::Message)]
pub struct BlameRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 空 = 这个 pane 的当前目录。
    #[prost(string, tag = "2")]
    pub dir: String,
    /// 相对 worktree 的根；绝对路径时由 daemon 换算。
    #[prost(string, tag = "3")]
    pub path: String,
    /// 只看到第几轮为止；0 = 全部。
    #[prost(uint64, tag = "4")]
    pub turn: u64,
    /// 标哪一版：`DiffReply.head`；空 = 现在的工作区。
    #[prost(string, tag = "5")]
    pub head: String,
}

/// 编排（P4 K）：Task 是一件活，Dispatch 是把它交给一个 worker pane 的一次投递（重派就是新的一次）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskRequest {
    #[prost(oneof = "task_request::Op", tags = "1, 2, 3, 4")]
    pub op: Option<task_request::Op>,
}

pub mod task_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "1")]
        New(super::TaskNew),
        #[prost(message, tag = "2")]
        Send(super::TaskSend),
        #[prost(message, tag = "3")]
        Done(super::TaskDone),
        #[prost(message, tag = "4")]
        List(super::TaskList),
    }
}

/// 开一件活。在 pane 里运行时，那个 pane 就是协调者（回执到了叫醒它）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskNew {
    #[prost(string, tag = "1")]
    pub text: String,
    /// 归到哪一次编排；空 = 协调者 pane 的编号（不在 pane 里时是 "default"）。
    #[prost(string, tag = "2")]
    pub run: String,
    /// 回执到了不往协调者里送一行。
    #[prost(bool, tag = "3")]
    pub quiet: bool,
}

/// 把一件活交给一个 pane（等它的 agent 空闲再送）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskSend {
    #[prost(uint64, tag = "1")]
    pub task: u64,
    #[prost(string, tag = "2")]
    pub pane: String,
}

/// worker 交回执：只有收这件活的那个 pane 里的进程能交。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskDone {
    #[prost(uint64, tag = "1")]
    pub dispatch: u64,
    #[prost(string, tag = "2")]
    pub result: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskList {
    /// 空 = 全部。
    #[prost(string, tag = "1")]
    pub run: String,
    /// 空 = 全部。
    #[prost(uint64, repeated, tag = "2")]
    pub tasks: Vec<u64>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskReply {
    /// 新开的 task 或新的 dispatch 的编号（`New`、`Send`）。
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(message, repeated, tag = "2")]
    pub tasks: Vec<TaskInfo>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TaskInfo {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(string, tag = "2")]
    pub run: String,
    #[prost(string, tag = "3")]
    pub text: String,
    /// 协调者 pane；空 = 不是在 pane 里开的。
    #[prost(string, tag = "4")]
    pub coordinator: String,
    #[prost(uint64, tag = "5")]
    pub created_unix_ms: u64,
    #[prost(bool, tag = "6")]
    pub quiet: bool,
    #[prost(message, repeated, tag = "7")]
    pub dispatches: Vec<DispatchInfo>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DispatchInfo {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(string, tag = "2")]
    pub pane: String,
    #[prost(enumeration = "DispatchState", tag = "3")]
    pub state: i32,
    #[prost(string, tag = "4")]
    pub result: String,
    #[prost(uint64, tag = "5")]
    pub created_unix_ms: u64,
    #[prost(uint64, tag = "6")]
    pub finished_unix_ms: u64,
    /// 为什么是现在这个状态（失败的原因等）。
    #[prost(string, tag = "7")]
    pub note: String,
}

/// 外部浏览器（P4 L）：每个 pane 一个标签页。`pane` 空 = 请求方所在的 pane。
#[derive(Clone, PartialEq, prost::Message)]
pub struct BrowserRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 做完之后附一份新的快照。
    #[prost(bool, tag = "2")]
    pub snapshot_after: bool,
    #[prost(
        oneof = "browser_request::Op",
        tags = "10, 11, 12, 13, 14, 15, 16, 17, 18"
    )]
    pub op: Option<browser_request::Op>,
}

pub mod browser_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        /// 打开一个地址（http、https、file）。
        #[prost(string, tag = "10")]
        Open(String),
        /// 无障碍树，每个能操作的元素带一个 ref。
        #[prost(bool, tag = "11")]
        Snapshot(bool),
        /// 点 ref 指的元素。
        #[prost(string, tag = "12")]
        Click(String),
        #[prost(message, tag = "13")]
        Fill(super::BrowserFill),
        /// 按一个键：Enter、Tab、Escape、ArrowDown……
        #[prost(string, tag = "14")]
        Press(String),
        /// 在页面里跑一段 JavaScript（要用户批准）。
        #[prost(string, tag = "15")]
        Eval(String),
        /// 页面的控制台输出（从上次取过之后的）。
        #[prost(bool, tag = "16")]
        Console(bool),
        /// 截图，存到这个路径（空 = daemon 的数据目录里）。
        #[prost(string, tag = "17")]
        Screenshot(String),
        /// Design Mode：等用户在浏览器里点一个元素。
        #[prost(bool, tag = "18")]
        Pick(bool),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BrowserFill {
    #[prost(string, tag = "1")]
    pub r#ref: String,
    #[prost(string, tag = "2")]
    pub text: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BrowserReply {
    /// 操作的结果（eval 的值、控制台的几行、截图的路径……）。
    #[prost(string, tag = "1")]
    pub text: String,
    /// 快照（`Snapshot`，或 `snapshot_after`）。
    #[prost(string, tag = "2")]
    pub snapshot: String,
    /// 现在的地址与标题。
    #[prost(string, tag = "3")]
    pub url: String,
    #[prost(string, tag = "4")]
    pub title: String,
    /// `Pick`：拾取到的元素（批注正文）与它的截图（PNG 文件路径）。
    #[prost(string, tag = "5")]
    pub picked: String,
    #[prost(string, tag = "6")]
    pub picked_image: String,
}

/// ACP 卡片流（P4 M）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ChatRequest {
    #[prost(oneof = "chat_request::Op", tags = "1, 2, 3, 4, 5")]
    pub op: Option<chat_request::Op>,
}

pub mod chat_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "1")]
        New(super::ChatNew),
        #[prost(message, tag = "2")]
        Send(super::ChatSend),
        #[prost(message, tag = "3")]
        Read(super::ChatRead),
        /// 取消这一轮（`session/cancel`）。
        #[prost(string, tag = "4")]
        Cancel(String),
        /// 在终端里接着这个 Chat 的会话（C4）：回答里的 `pane` 是新的终端 pane。
        #[prost(string, tag = "5")]
        Continue(String),
    }
}

/// 开一个 Chat pane：在 `cwd` 里起 ACP agent（`argv` 空 = 配置里的 `[chat] agent`）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ChatNew {
    #[prost(string, tag = "1")]
    pub cwd: String,
    #[prost(string, repeated, tag = "2")]
    pub argv: Vec<String>,
    #[prost(string, tag = "3")]
    pub title: String,
    /// 接着这个终端 pane 里 agent 的会话（`session/load`），接上了把它关掉（C4）。空 = 新会话。
    #[prost(string, tag = "4")]
    pub from_pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ChatSend {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub text: String,
}

/// 读卡片：序号大于 `after` 的（新的，和后来又变了的）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ChatRead {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub after: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ChatReply {
    /// `New`：新开的 pane。
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(message, repeated, tag = "2")]
    pub cards: Vec<ChatCard>,
    /// 现在最大的序号（下次 `after` 用它）。
    #[prost(uint64, tag = "3")]
    pub seq: u64,
    /// 这一轮还在进行。
    #[prost(bool, tag = "4")]
    pub busy: bool,
    /// agent 已经退出了（为什么）。
    #[prost(string, tag = "5")]
    pub ended: String,
    /// 握完手了（之前说的话排着）。
    #[prost(bool, tag = "6")]
    pub ready: bool,
    /// 还排着几句没送。
    #[prost(uint32, tag = "7")]
    pub queued: u32,
    /// 做完了几轮（`--wait` 看它变没变）。
    #[prost(uint64, tag = "8")]
    pub turns: u64,
}

/// 一张卡片。`index` 是它在列表里的位置（不变）；内容变了 `seq` 变大，客户端按 `index` 换掉旧的。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ChatCard {
    #[prost(uint64, tag = "1")]
    pub index: u64,
    #[prost(uint64, tag = "2")]
    pub seq: u64,
    #[prost(enumeration = "ChatCardKind", tag = "3")]
    pub kind: i32,
    /// 工具调用的标题、计划的标题、权限请求问的事。
    #[prost(string, tag = "4")]
    pub title: String,
    #[prost(string, tag = "5")]
    pub text: String,
    /// 工具调用的状态：pending、in_progress、completed、failed。
    #[prost(string, tag = "6")]
    pub status: String,
    /// 权限请求挂着的 Feed 请求（`AnswerFeed` 用）；答了或撤了是 0。
    #[prost(uint64, tag = "7")]
    pub feed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum ChatCardKind {
    Unknown = 0,
    User = 1,
    Agent = 2,
    Thought = 3,
    Tool = 4,
    Plan = 5,
    Permission = 6,
    /// Berth 自己说的（agent 退出了、出错了）。
    Note = 7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum DispatchState {
    Unknown = 0,
    /// 等 worker 的 agent 空闲。
    Queued = 1,
    /// 送进去了，在做。
    Sent = 2,
    /// 交了回执。
    Done = 3,
    /// 这一轮结束了，没交回执。
    Ended = 4,
    /// 送不进去（pane 没了、没有 agent、等太久）。
    Failed = 5,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct BlameReply {
    /// 每一行一个：第几轮；0 = 回合之外（没变、用户或别的进程改的）；-1 = 记录被清掉了，不知道。
    #[prost(int64, repeated, tag = "1")]
    pub lines: Vec<i64>,
}

/// `[[commands]]`：哪个目录的仓库、自己的配置里有哪些；带 `run` 时跑一条。
#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandsRequest {
    /// 这个 pane 的当前目录；空 = 用 `dir`。
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub dir: String,
    /// 请求方自己在哪个 pane 里（如实上报；pane 里不能批准仓库命令）。
    #[prost(string, tag = "3")]
    pub from_pane: String,
    #[prost(message, optional, tag = "4")]
    pub run: Option<RunCommand>,
}

#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct RunCommand {
    #[prost(string, tag = "1")]
    pub name: String,
    /// `user` / `repo`；空 = 自己的在前。
    #[prost(string, tag = "2")]
    pub source: String,
    #[prost(message, repeated, tag = "3")]
    pub args: Vec<CommandValue>,
    /// 用户看过、同意运行的那一份的哈希（`CommandsReply.pending`）。
    #[prost(string, tag = "4")]
    pub approve: String,
}

#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct CommandValue {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub value: String,
}

#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct CommandArg {
    #[prost(string, tag = "1")]
    pub name: String,
    /// 只能是其中之一；空 = 随便写。
    #[prost(string, repeated, tag = "2")]
    pub options: Vec<String>,
    #[prost(string, optional, tag = "3")]
    pub default: Option<String>,
}

#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct SavedCommand {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub run: String,
    /// `user` / `repo`
    #[prost(string, tag = "3")]
    pub source: String,
    #[prost(message, repeated, tag = "4")]
    pub args: Vec<CommandArg>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandsReply {
    #[prost(message, repeated, tag = "1")]
    pub commands: Vec<SavedCommand>,
    #[prost(string, repeated, tag = "2")]
    pub warnings: Vec<String>,
    /// 跑起来了：在这个 pane 里。
    #[prost(string, tag = "3")]
    pub pane: String,
    /// 没有跑：仓库的命令要先看过这份全文、同意。
    #[prost(message, optional, tag = "4")]
    pub pending: Option<RepoCommand>,
}

/// 图片的内容（见 `image::check`）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PutFileRequest {
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PutFileReply {
    /// daemon 那台机器上的绝对路径。
    #[prost(string, tag = "1")]
    pub path: String,
}

/// `berth open <url>`（S6d）：交给窗口按链接的规矩打开。
#[derive(Clone, PartialEq, prost::Message)]
pub struct OpenRequest {
    /// 从哪个 pane 里发的（`BERTH_PANE_ID`）；空 = 不在 pane 里。
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub url: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct OpenReply {
    /// 交给了一个窗口。false = 没有窗口连着，调用方自己处理。
    #[prost(bool, tag = "1")]
    pub delivered: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ExplainRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
}

/// 一个 pane 的 agent 状态依据什么。不含 agent 的消息、标题与 hook 载荷的内容。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ExplainReply {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(enumeration = "AgentState", tag = "2")]
    pub state: i32,
    #[prost(enumeration = "AgentBlockedKind", tag = "3")]
    pub kind: i32,
    #[prost(enumeration = "StatusSource", tag = "4")]
    pub source: i32,
    /// 按哪条规则定的（稳定的代号；空 = 还没有定过），与给人看的说明。
    #[prost(string, tag = "5")]
    pub rule: String,
    #[prost(string, tag = "6")]
    pub why: String,
    /// 多久之前定的。
    #[prost(uint64, tag = "7")]
    pub decided_ms_ago: u64,
    /// 各来源最后说了什么；没说过的不在里面。
    #[prost(message, repeated, tag = "8")]
    pub heard: Vec<Heard>,
    /// 还有几次工具调用等用户回答。
    #[prost(uint32, tag = "9")]
    pub waiting: u32,
    /// 多久之后会自己重看；缺省 = 不会。
    #[prost(uint64, optional, tag = "10")]
    pub recheck_ms: Option<u64>,
    /// 前台进程；空 = 不知道。
    #[prost(string, tag = "11")]
    pub foreground: String,
    #[prost(bool, tag = "12")]
    pub bracketed_paste: bool,
    /// 现在为什么不能往里发文字；空 = 能发。
    #[prost(string, tag = "13")]
    pub refusal: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Heard {
    /// `hook`、`osc7501`、`osc9`。
    #[prost(string, tag = "1")]
    pub source: String,
    #[prost(string, tag = "2")]
    pub what: String,
    #[prost(uint64, tag = "3")]
    pub ms_ago: u64,
}

// ---- 回合与 diff（S3a 规格 5.5） ----

/// `pane` 与 `dir` 至少给一个：回合类的基准需要 pane；`dir` 指定在哪个目录的仓库里找。
#[derive(Clone, PartialEq, prost::Message)]
pub struct DiffRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub dir: String,
    #[prost(oneof = "diff_request::Base", tags = "3, 4, 5, 6, 7")]
    pub base: Option<diff_request::Base>,
    /// 只要文件列表与增删行数，不要 patch。
    #[prost(bool, tag = "8")]
    pub stat_only: bool,
}

pub mod diff_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Base {
        /// 第 n 轮。
        #[prost(uint64, tag = "3")]
        Turn(u64),
        /// 从第 n 轮开始到现在。
        #[prost(uint64, tag = "4")]
        SinceTurn(u64),
        #[prost(bool, tag = "5")]
        LatestTurn(bool),
        /// 仓库 HEAD 对比当前工作区。
        #[prost(bool, tag = "6")]
        Uncommitted(bool),
        /// 与这个分支 / 提交的 merge-base 对比当前工作区。
        #[prost(string, tag = "7")]
        Reference(String),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum DiffFileStatus {
    Unspecified = 0,
    Added = 1,
    Modified = 2,
    Deleted = 3,
    Renamed = 4,
    TypeChanged = 5,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DiffFile {
    #[prost(string, tag = "1")]
    pub path: String,
    /// 改名前的路径（没改名为空）。
    #[prost(string, tag = "2")]
    pub old_path: String,
    #[prost(enumeration = "DiffFileStatus", tag = "3")]
    pub status: i32,
    #[prost(uint32, tag = "4")]
    pub insertions: u32,
    #[prost(uint32, tag = "5")]
    pub deletions: u32,
    #[prost(bool, tag = "6")]
    pub binary: bool,
}

/// 没进快照的路径：不在 diff 里，只列出来。`reason`：`secret`、`too_large`、`nested_repo`。
#[derive(Clone, PartialEq, prost::Message)]
pub struct UncapturedFile {
    #[prost(string, tag = "1")]
    pub path: String,
    #[prost(string, tag = "2")]
    pub reason: String,
    #[prost(uint64, tag = "3")]
    pub size: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DiffReply {
    #[prost(string, tag = "1")]
    pub base_label: String,
    #[prost(string, tag = "2")]
    pub head_label: String,
    #[prost(message, repeated, tag = "3")]
    pub files: Vec<DiffFile>,
    /// 统一 diff 文本。
    #[prost(string, tag = "4")]
    pub patch: String,
    #[prost(bool, tag = "5")]
    pub truncated: bool,
    #[prost(message, repeated, tag = "6")]
    pub uncaptured: Vec<UncapturedFile>,
    #[prost(bool, tag = "7")]
    pub low_precision: bool,
    /// 与另一个 pane 的回合时间重叠：结果包含其他 agent 的修改。
    #[prost(bool, tag = "8")]
    pub overlaps: bool,
    /// 基准的对象已经不在了：不给 files / patch。
    #[prost(bool, tag = "9")]
    pub stale: bool,
    #[prost(bool, tag = "10")]
    pub interrupted: bool,
    /// 回合类请求：是第几轮（否则 0）。
    #[prost(uint64, tag = "11")]
    pub turn: u64,
    /// 右边那一版在影子仓库里的 commit（按轮标注用它，行号才对得上）。
    #[prost(string, tag = "12")]
    pub head: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TurnsRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub dir: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TurnInfo {
    #[prost(uint64, tag = "1")]
    pub n: u64,
    #[prost(string, tag = "2")]
    pub agent: String,
    #[prost(string, tag = "3")]
    pub root: String,
    #[prost(uint64, tag = "4")]
    pub started_ms: u64,
    /// 还开着时为 0。
    #[prost(uint64, tag = "5")]
    pub ended_ms: u64,
    #[prost(bool, tag = "6")]
    pub open: bool,
    #[prost(bool, tag = "7")]
    pub low_precision: bool,
    #[prost(bool, tag = "8")]
    pub interrupted: bool,
    #[prost(bool, tag = "9")]
    pub overlaps: bool,
    #[prost(uint32, tag = "10")]
    pub files_changed: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TurnsReply {
    #[prost(message, repeated, tag = "1")]
    pub turns: Vec<TurnInfo>,
}

// ---- 审查（S3b 规格 5.3） ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct LineRange {
    #[prost(uint32, tag = "1")]
    pub start: u32,
    #[prost(uint32, tag = "2")]
    pub end: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewScope {
    #[prost(oneof = "review_scope::Kind", tags = "1, 2, 3")]
    pub kind: Option<review_scope::Kind>,
}

pub mod review_scope {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Kind {
        /// 新文件的一行。
        #[prost(uint32, tag = "1")]
        Line(u32),
        #[prost(message, tag = "2")]
        Lines(super::LineRange),
        /// 整个文件。
        #[prost(bool, tag = "3")]
        File(bool),
    }
}

/// 一个改动块的四个数（`@@ -a,b +c,d @@`）。
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct HunkRef {
    #[prost(uint32, tag = "1")]
    pub old_start: u32,
    #[prost(uint32, tag = "2")]
    pub old_lines: u32,
    #[prost(uint32, tag = "3")]
    pub new_start: u32,
    #[prost(uint32, tag = "4")]
    pub new_lines: u32,
}

/// 工作区的定法与 `DiffRequest` 相同：给了 `dir` 用它，否则 pane 记住的工作区。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewRequest {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub dir: String,
    #[prost(oneof = "review_request::Op", tags = "3, 4, 5, 6, 7, 8, 9, 10, 11")]
    pub op: Option<review_request::Op>,
}

pub mod review_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "3")]
        List(super::ReviewList),
        #[prost(message, tag = "4")]
        Annotate(super::ReviewAnnotate),
        #[prost(message, tag = "5")]
        Edit(super::ReviewEdit),
        #[prost(message, tag = "6")]
        Remove(super::ReviewRemove),
        #[prost(message, tag = "7")]
        Resolve(super::ReviewResolve),
        #[prost(message, tag = "8")]
        Send(super::ReviewSend),
        #[prost(message, tag = "9")]
        CancelSend(super::ReviewCancelSend),
        #[prost(message, tag = "10")]
        Revert(super::ReviewRevert),
        #[prost(message, tag = "11")]
        Undo(super::ReviewUndo),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewList {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewAnnotate {
    #[prost(string, tag = "1")]
    pub path: String,
    #[prost(message, optional, tag = "2")]
    pub scope: Option<ReviewScope>,
    #[prost(string, tag = "3")]
    pub text: String,
    /// 批注针对的基准（只用它的基准字段）：决定代码片段从哪一端取。
    #[prost(message, optional, tag = "4")]
    pub base: Option<DiffRequest>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewEdit {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(string, tag = "2")]
    pub text: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewRemove {
    #[prost(uint64, tag = "1")]
    pub id: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewResolve {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(bool, tag = "2")]
    pub resolved: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewSend {
    /// 只粘贴，不回车。
    #[prost(bool, tag = "1")]
    pub no_submit: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewCancelSend {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewRevert {
    #[prost(message, optional, tag = "1")]
    pub base: Option<DiffRequest>,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, optional, tag = "3")]
    pub hunk: Option<HunkRef>,
    #[prost(bool, tag = "4")]
    pub check_only: bool,
    /// 第几块（从 1 开始，daemon 按它自己算的这个文件的 diff 找）；0 表示按 `hunk` 找。
    #[prost(uint32, tag = "5")]
    pub hunk_index: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewUndo {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum AnnotationState {
    Draft = 0,
    Sent = 1,
    Resolved = 2,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewAnnotation {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, optional, tag = "3")]
    pub scope: Option<ReviewScope>,
    #[prost(string, tag = "4")]
    pub text: String,
    #[prost(string, tag = "5")]
    pub snippet: String,
    #[prost(string, tag = "6")]
    pub base_label: String,
    #[prost(enumeration = "AnnotationState", tag = "7")]
    pub state: i32,
    #[prost(uint64, tag = "8")]
    pub sent_ms: u64,
    #[prost(uint64, tag = "9")]
    pub created_ms: u64,
    #[prost(string, tag = "10")]
    pub pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewRevertRecord {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, optional, tag = "3")]
    pub hunk: Option<HunkRef>,
    #[prost(uint64, tag = "4")]
    pub at_ms: u64,
    #[prost(bool, tag = "5")]
    pub reported: bool,
    #[prost(bool, tag = "6")]
    pub undone: bool,
}

/// 每次都带回这个工作区的全部批注与回滚记录。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewReply {
    #[prost(message, repeated, tag = "1")]
    pub annotations: Vec<ReviewAnnotation>,
    #[prost(message, repeated, tag = "2")]
    pub reverts: Vec<ReviewRevertRecord>,
    /// 这个 pane 有排队中的发送。
    #[prost(bool, tag = "3")]
    pub pending_send: bool,
    /// 这次操作的结果（「已发送」「已排队……」）。
    #[prost(string, tag = "4")]
    pub message: String,
    /// 工作区根。
    #[prost(string, tag = "5")]
    pub root: String,
    /// 仓库的默认分支（只在 List 的回复里填；审查窗口的「相对 <分支>」用）。
    #[prost(string, tag = "6")]
    pub default_branch: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ReviewChanged {
    #[prost(string, tag = "1")]
    pub root: String,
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

// ---- 屏幕同步（docs/08 第 3.4 节；S1b 实现 Rows 与 Cursor 两种操作） ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum CursorShape {
    Block = 0,
    Underline = 1,
    Bar = 2,
}

/// 颜色；整个字段缺省表示默认色。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ScreenColor {
    #[prost(oneof = "screen_color::V", tags = "1, 2")]
    pub v: Option<screen_color::V>,
}

pub mod screen_color {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum V {
        #[prost(uint32, tag = "1")]
        Indexed(u32),
        /// 0xRRGGBB。
        #[prost(uint32, tag = "2")]
        Rgb(u32),
    }
}

/// 内联样式（S1b）：`Run.style` 有值时优先于 `Run.style_id`（字典以后再启用）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ScreenStyle {
    #[prost(message, optional, tag = "1")]
    pub fg: Option<ScreenColor>,
    #[prost(message, optional, tag = "2")]
    pub bg: Option<ScreenColor>,
    #[prost(bool, tag = "3")]
    pub bold: bool,
    #[prost(bool, tag = "4")]
    pub inverse: bool,
    // S4a 新增（缺省 = 没有这个属性；旧的一端忽略它们）。
    #[prost(bool, tag = "5")]
    pub faint: bool,
    #[prost(bool, tag = "6")]
    pub italic: bool,
    #[prost(bool, tag = "7")]
    pub blink: bool,
    #[prost(bool, tag = "8")]
    pub hidden: bool,
    #[prost(bool, tag = "9")]
    pub strike: bool,
    #[prost(bool, tag = "10")]
    pub overline: bool,
    /// 下划线的样式：0 没有、1 单线、2 双线、3 波浪、4 点、5 虚线。
    #[prost(uint32, tag = "11")]
    pub underline: u32,
    /// 下划线的颜色；缺省 = 跟前景色。
    #[prost(message, optional, tag = "12")]
    pub underline_color: Option<ScreenColor>,
}

/// 一个超链接（OSC 8）：`Run.link` 里的编号指的是它。每条带行的消息附上这些行用到的链接。
#[derive(Clone, PartialEq, prost::Message)]
pub struct LinkDef {
    #[prost(uint32, tag = "1")]
    pub id: u32,
    #[prost(string, tag = "2")]
    pub uri: String,
    /// 程序给的 `id=` 参数（可能是空的）：同一个名字的几段是同一个链接。
    #[prost(string, tag = "3")]
    pub name: String,
}

/// 一个字素簇：UTF-8 字节数与占几格（1 或 2）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct Cluster {
    #[prost(uint32, tag = "1")]
    pub bytes: u32,
    #[prost(uint32, tag = "2")]
    pub cells: u32,
}

/// 行内一段同样式的文本。`clusters` 为空表示 Narrow：每个 char 占 1 格。
#[derive(Clone, PartialEq, prost::Message)]
pub struct Run {
    #[prost(uint32, tag = "1")]
    pub x: u32,
    #[prost(string, tag = "2")]
    pub text: String,
    #[prost(uint32, tag = "3")]
    pub style_id: u32,
    #[prost(message, optional, tag = "4")]
    pub style: Option<ScreenStyle>,
    /// 这一段属于哪个超链接：同一条消息的 `links` 里的编号；0 = 没有。
    #[prost(uint32, tag = "5")]
    pub link: u32,
    #[prost(message, repeated, tag = "6")]
    pub clusters: Vec<Cluster>,
}

/// 整行替换：没写到的格是默认样式的空白。
#[derive(Clone, PartialEq, prost::Message)]
pub struct RowPatch {
    #[prost(uint32, tag = "1")]
    pub y: u32,
    #[prost(bool, tag = "2")]
    pub wrapped: bool,
    #[prost(message, repeated, tag = "3")]
    pub runs: Vec<Run>,
    #[prost(bool, tag = "4")]
    pub trailing_spacer: bool,
    /// 这一行是哪条命令的提示符（shell 集成报的）；缺省 = 不是。S5c 新增。
    #[prost(message, optional, tag = "5")]
    pub command: Option<CommandMark>,
}

/// 一条命令的标记。
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct CommandMark {
    #[prost(uint32, tag = "1")]
    pub id: u32,
    /// 退出码；缺省 = 还没结束，或者 shell 没说。
    #[prost(sint32, optional, tag = "2")]
    pub exit: Option<i32>,
    #[prost(bool, tag = "3")]
    pub running: bool,
    /// 跑了多久（毫秒）；缺省 = 还没结束或不知道。
    #[prost(uint64, optional, tag = "4")]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ScreenCursor {
    #[prost(uint32, tag = "1")]
    pub x: u32,
    #[prost(uint32, tag = "2")]
    pub y: u32,
    #[prost(enumeration = "CursorShape", tag = "3")]
    pub shape: i32,
    #[prost(bool, tag = "4")]
    pub visible: bool,
    /// 光标闪烁（DECSCUSR 选了闪烁的样式，或 `?12`）。S4a 新增。
    #[prost(bool, tag = "5")]
    pub blink: bool,
    /// 形状是程序用 DECSCUSR 1–6 明说的；false = 默认（没设或 DECSCUSR 0），照外观设置画。
    /// 旧 daemon 不发（总是 false）：客户端照旧把方块当默认。
    #[prost(bool, tag = "6")]
    pub explicit: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct GridSize {
    #[prost(uint32, tag = "1")]
    pub cols: u32,
    #[prost(uint32, tag = "2")]
    pub rows: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RowsOp {
    #[prost(message, repeated, tag = "1")]
    pub rows: Vec<RowPatch>,
}

/// 增量操作。预留的标签：1 ScrollRegion、4 Mode、5 Title、6 Bell、7 SemanticMarks。
/// 客户端遇到 `op == None`（不认识的操作）时重新订阅以取得快照。
#[derive(Clone, PartialEq, prost::Message)]
pub struct DeltaOp {
    #[prost(oneof = "delta_op::Op", tags = "2, 3")]
    pub op: Option<delta_op::Op>,
}

pub mod delta_op {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "2")]
        Rows(super::RowsOp),
        #[prost(message, tag = "3")]
        Cursor(super::ScreenCursor),
    }
}

/// 整屏快照。`seq` 按订阅单调递增；快照总是被接受。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ScreenSnapshot {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub seq: u64,
    #[prost(message, optional, tag = "3")]
    pub size: Option<GridSize>,
    #[prost(message, repeated, tag = "4")]
    pub rows: Vec<RowPatch>,
    #[prost(message, optional, tag = "5")]
    pub cursor: Option<ScreenCursor>,
    /// `rows` 里用到的超链接。S4a 新增。
    #[prost(message, repeated, tag = "6")]
    pub links: Vec<LinkDef>,
    /// 整屏反显（`?5`）。S4a 新增。
    #[prost(bool, tag = "7")]
    pub reverse_video: bool,
    /// 程序要哪些鼠标事件：0 不要、1 按下与松开、2 再加按着键的移动、3 所有移动。S4a 新增。
    /// 窗口据此决定发不发 `MouseInput`（daemon 收到时仍按 pane 当时的模式再判一次）。
    #[prost(uint32, tag = "8")]
    pub mouse: u32,
    /// 程序要不要按键的松开事件（Kitty 键盘协议的「上报事件类型」）。S4a 新增。
    /// 窗口只在它为真时发松开：不认识按键事件类型的旧 daemon 不会设它，也就收不到会被当成按下的松开。
    #[prost(bool, tag = "9")]
    pub key_release: bool,
    /// 程序改过的颜色（OSC 4 / 10–12）；缺省 = 没改过。S4a 新增。
    #[prost(message, optional, tag = "10")]
    pub colors: Option<ScreenColors>,
    /// 屏幕上的图片；缺省 = 没有。S4c 新增。
    #[prost(message, optional, tag = "11")]
    pub images: Option<ImageTable>,
    /// 滚动历史的范围：屏幕第一行的绝对行号就是 `end`。缺省 = 对方不支持翻看。每一帧都带。S5a 新增。
    #[prost(message, optional, tag = "12")]
    pub history: Option<HistoryRange>,
    /// 程序没要鼠标、在备用屏里：滚轮该变成方向键（`?1007`）。每一帧都带。S5a 新增。
    #[prost(bool, tag = "13")]
    pub alternate_scroll: bool,
    /// 程序开了括号粘贴（`?2004`）。每一帧都带。S5a 新增。
    #[prost(bool, tag = "14")]
    pub bracketed_paste: bool,
    /// 有书签的行（绝对行号，升序）。
    #[prost(uint64, repeated, tag = "15")]
    pub bookmarks: Vec<u64>,
    /// 程序在备用屏上（vim、fzf、less 这类全屏的）。每一帧都带。
    #[prost(bool, tag = "16")]
    pub alt_screen: bool,
}

/// 程序改过的颜色：盖在窗口的主题上面。颜色是 `0xRRGGBB`。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ScreenColors {
    #[prost(uint32, optional, tag = "1")]
    pub fg: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub bg: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub cursor: Option<u32>,
    #[prost(message, repeated, tag = "4")]
    pub palette: Vec<PaletteColor>,
    /// 只在增量里用：这一帧还原成主题色的项。0–255 是调色板的编号，256 前景、257 背景、258 光标。
    #[prost(uint32, repeated, tag = "5")]
    pub cleared: Vec<u32>,
}

/// 调色板的一项（`index` 0–255）。
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct PaletteColor {
    #[prost(uint32, tag = "1")]
    pub index: u32,
    #[prost(uint32, tag = "2")]
    pub rgb: u32,
}

/// 订阅的一方画默认前景、背景、光标用的颜色（`0xRRGGBB`）：程序查询颜色时答的就是它们。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ThemeColors {
    #[prost(uint32, tag = "1")]
    pub fg: u32,
    #[prost(uint32, tag = "2")]
    pub bg: u32,
    #[prost(uint32, tag = "3")]
    pub cursor: u32,
}

/// 一个 pane 里有书签的行（绝对行号，升序）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct BookmarkTable {
    #[prost(uint64, repeated, tag = "1")]
    pub rows: Vec<u64>,
}

/// 增量：只在 `seq == 上一帧 + 1` 时应用。标签 4（styles）、5（links）预留给字典。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ScreenDelta {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub seq: u64,
    #[prost(message, optional, tag = "3")]
    pub size: Option<GridSize>,
    /// 这一帧的行里用到的超链接（预留的标签 5）。S4a 新增。
    #[prost(message, repeated, tag = "5")]
    pub links: Vec<LinkDef>,
    #[prost(message, repeated, tag = "6")]
    pub ops: Vec<DeltaOp>,
    /// 整屏反显（`?5`）现在的值（每一帧都带；只有它变了的一帧 `ops` 是空的）。S4a 新增。
    #[prost(bool, tag = "7")]
    pub reverse_video: bool,
    /// 程序要哪些鼠标事件，现在的值（含义同 `ScreenSnapshot.mouse`；每一帧都带）。S4a 新增。
    #[prost(uint32, tag = "8")]
    pub mouse: u32,
    /// 程序要不要按键的松开事件（Kitty 键盘协议的「上报事件类型」）。S4a 新增；每一帧都带。
    /// 窗口只在它为真时发松开：不认识按键事件类型的旧 daemon 不会设它，也就收不到会被当成按下的松开。
    #[prost(bool, tag = "9")]
    pub key_release: bool,
    /// 程序改过的颜色变了：只带变了的项（新设的在 `fg` / `bg` / `cursor` / `palette` 里，
    /// 还原了的在 `cleared` 里）；缺省 = 没变。快照里的那一份是完整的。S4a 新增。
    #[prost(message, optional, tag = "10")]
    pub colors: Option<ScreenColors>,
    /// 屏幕上的图片变了：新的一整份（可能是空的）；缺省 = 没变。S4c 新增。
    #[prost(message, optional, tag = "11")]
    pub images: Option<ImageTable>,
    /// 滚动历史的范围：屏幕第一行的绝对行号就是 `end`。缺省 = 对方不支持翻看。每一帧都带。S5a 新增。
    #[prost(message, optional, tag = "12")]
    pub history: Option<HistoryRange>,
    /// 程序没要鼠标、在备用屏里：滚轮该变成方向键（`?1007`）。每一帧都带。S5a 新增。
    #[prost(bool, tag = "13")]
    pub alternate_scroll: bool,
    /// 程序开了括号粘贴（`?2004`）。每一帧都带。S5a 新增。
    #[prost(bool, tag = "14")]
    pub bracketed_paste: bool,
    /// 这一帧里从屏幕滚进历史的行，哪些滚走之前又变过（绝对行号）：收到的一方手上的旧样子不对了。S5a 新增。
    #[prost(uint64, repeated, tag = "15")]
    pub changed_history: Vec<u64>,
    /// 上一帧之后结束的命令：它们的提示符可能已经滚进历史、收到的一方手上的那一行还是旧样子。S5c 新增。
    #[prost(message, repeated, tag = "16")]
    pub finished: Vec<CommandMark>,
    /// 书签变了：现在的全部。
    #[prost(message, optional, tag = "17")]
    pub bookmarks: Option<BookmarkTable>,
    /// 程序在备用屏上（vim、fzf、less 这类全屏的）。每一帧都带。
    #[prost(bool, tag = "18")]
    pub alt_screen: bool,
}

/// 订阅 / 退订一个 pane 的屏幕。重复订阅等于「下一帧给我快照」。
#[derive(Clone, PartialEq, prost::Message)]
pub struct Subscribe {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(bool, tag = "2")]
    pub unsubscribe: bool,
    /// 订阅的一方的主题色（S4a 新增）；缺省 = 没说，daemon 用上一次知道的（都没有时是内置的黑底浅字）。
    #[prost(message, optional, tag = "3")]
    pub theme: Option<ThemeColors>,
    /// 订阅的一方能画图片（S4c 新增）。有这样的客户端连着时 daemon 才替程序存图、应答图片查询。
    #[prost(bool, tag = "4")]
    pub images: bool,
}

/// 滚动历史的范围，用绝对行号（从开始记历史以来滚走的第几行）。同一个 `epoch` 里一个行号的内容不变。
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct HistoryRange {
    #[prost(uint64, tag = "1")]
    pub first: u64,
    #[prost(uint64, tag = "2")]
    pub end: u64,
    #[prost(uint64, tag = "3")]
    pub epoch: u64,
}

/// 窗口 → daemon：要历史里从 `from` 起的 `count` 行。给多少由 daemon 定（一次最多 512 行），不够再要。
#[derive(Clone, PartialEq, prost::Message)]
pub struct HistoryFetch {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(uint64, tag = "3")]
    pub from: u64,
    #[prost(uint32, tag = "4")]
    pub count: u32,
    /// 非空时只要这些行（升序，`from` 是第一个）；答复里各行的 `y` 说明是哪一行，不带图片。
    #[prost(uint64, repeated, tag = "5")]
    pub only: Vec<u64>,
}

/// daemon → 窗口：`HistoryFetch` 的应答，每个请求正好一条。`epoch` 对不上、行已经淘汰时 `rows` 是空的。
#[derive(Clone, PartialEq, prost::Message)]
pub struct HistoryRows {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 现在的 `epoch`（可能和请求里的不同）。
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    /// `rows[0]` 是第几行。
    #[prost(uint64, tag = "3")]
    pub from: u64,
    /// 各行的 `y` 是相对 `from` 的第几行。按现在的屏幕宽度给。
    #[prost(message, repeated, tag = "4")]
    pub rows: Vec<RowPatch>,
    /// 这些行用到的超链接。
    #[prost(message, repeated, tag = "5")]
    pub links: Vec<LinkDef>,
    /// 整个在历史里、与这些行重叠的图片；`row` 相对于 `from`，可能是负的。
    #[prost(message, repeated, tag = "6")]
    pub images: Vec<ImagePlacement>,
}

/// 窗口 → daemon：要一块选区的文本。行是绝对行号（屏幕第一行是 `HistoryRange.end`），列是格子之间的缝。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TextFetch {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(uint64, tag = "3")]
    pub start_row: u64,
    #[prost(uint32, tag = "4")]
    pub start_col: u32,
    #[prost(uint64, tag = "5")]
    pub end_row: u64,
    #[prost(uint32, tag = "6")]
    pub end_col: u32,
    /// 矩形选区。
    #[prost(bool, tag = "7")]
    pub block: bool,
}

/// daemon → 窗口：`TextFetch` 的应答，每个请求正好一条。`epoch` 对不上、pane 没了时 `text` 是空的。
#[derive(Clone, PartialEq, prost::Message)]
pub struct TextData {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub text: String,
    /// 太长，只给了开头。
    #[prost(bool, tag = "3")]
    pub truncated: bool,
}

/// 窗口 → daemon：找一条跑过的命令（S5c）。行是绝对行号。
#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandFetch {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(uint64, tag = "3")]
    pub row: u64,
    #[prost(enumeration = "CommandWhich", tag = "4")]
    pub which: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum CommandWhich {
    /// `row` 上面最近的一条。
    Above = 0,
    /// `row` 下面最近的一条；`row` 是 `u64::MAX` 时从头找。
    Below = 1,
    /// 提示符就在 `row` 的那条。
    At = 2,
    /// 最近跑完的一条（不看 `row`）。
    Last = 3,
}

/// daemon → 窗口：`CommandFetch` 的应答，每个请求正好一条。没找到、`epoch` 对不上时没有 `mark`。
#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandInfo {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 下面的行号属于哪个 `epoch`。
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(message, optional, tag = "3")]
    pub mark: Option<CommandMark>,
    /// 提示符在哪一行。
    #[prost(uint64, tag = "4")]
    pub row: u64,
    /// 命令行；shell 没说时是空的。
    #[prost(string, tag = "5")]
    pub text: String,
    /// 输出从哪到哪；不知道时缺省。
    #[prost(message, optional, tag = "6")]
    pub output: Option<OutputRange>,
}

/// 一段文字从哪到哪（命令的输出、查找的一处）。列是格子之间的缝，同 `TextFetch`。
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct OutputRange {
    #[prost(uint64, tag = "1")]
    pub start_row: u64,
    #[prost(uint32, tag = "2")]
    pub start_col: u32,
    #[prost(uint64, tag = "3")]
    pub end_row: u64,
    #[prost(uint32, tag = "4")]
    pub end_col: u32,
}

/// 窗口 → daemon：在 `[first, end)` 这些行里从下往上找文字（S5c）。行是绝对行号。
#[derive(Clone, PartialEq, prost::Message)]
pub struct FindFetch {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// 原样带回来：认出过期的答复。
    #[prost(uint64, tag = "2")]
    pub id: u64,
    #[prost(uint64, tag = "3")]
    pub epoch: u64,
    #[prost(string, tag = "4")]
    pub text: String,
    #[prost(bool, tag = "5")]
    pub match_case: bool,
    #[prost(uint64, tag = "6")]
    pub first: u64,
    /// 到屏幕底为止的给 `u64::MAX`。
    #[prost(uint64, tag = "7")]
    pub end: u64,
    /// `text` 是正则。旧 daemon 当普通文字找。
    #[prost(bool, tag = "8")]
    pub regex: bool,
}

/// daemon → 窗口：`FindFetch` 的应答，每个请求正好一条。`[from, end)` 找完了；`from` 比 `first` 大就从那里接着要，
/// 也可能更小（起点落在折行的中间）。`epoch` 对不上时没有 `hits`，`from` 是请求的 `end`。
#[derive(Clone, PartialEq, prost::Message)]
pub struct FindHits {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub id: u64,
    #[prost(uint64, tag = "3")]
    pub epoch: u64,
    #[prost(uint64, tag = "4")]
    pub from: u64,
    #[prost(message, repeated, tag = "5")]
    pub hits: Vec<OutputRange>,
    /// 正则写错了：原因（这时没有 `hits`）。
    #[prost(string, tag = "6")]
    pub error: String,
}

/// daemon → 窗口：pane 里的程序要写系统剪贴板（OSC 52）。只发给正显示着它、并且有焦点的窗口；
/// 写不写由窗口按用户的设置定。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ClipboardWrite {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub text: String,
    /// 写主选区（只有 Linux 有；别的平台当普通剪贴板）。
    #[prost(bool, tag = "3")]
    pub primary: bool,
}

/// daemon → 窗口：pane 里的程序要打开一个链接（`berth open`，S6d）。窗口按链接的规矩判断（安全的才直接开）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct OpenUrl {
    /// 从哪个 pane 里来的；空 = 不知道。
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub url: String,
}

/// 屏幕上的图片，按画的顺序（先画的在下面）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ImageTable {
    #[prost(message, repeated, tag = "1")]
    pub placements: Vec<ImagePlacement>,
}

/// 屏幕上的一个图片放置。`x` / `y` / `width` / `height` 以单元格为单位（可以是小数）。
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct ImagePlacement {
    /// 图片的句柄：用 `ImageFetch` 取它的字节。
    #[prost(uint64, tag = "1")]
    pub handle: u64,
    /// 左上角的单元格；行可以是负的（上半截滚出了屏幕）。
    #[prost(uint32, tag = "2")]
    pub col: u32,
    #[prost(sint32, tag = "3")]
    pub row: i32,
    /// 相对那个单元格左上角的偏移，与画多大。
    #[prost(float, tag = "4")]
    pub x: f32,
    #[prost(float, tag = "5")]
    pub y: f32,
    #[prost(float, tag = "6")]
    pub width: f32,
    #[prost(float, tag = "7")]
    pub height: f32,
    /// 画图片的哪一块（像素）。
    #[prost(uint32, tag = "8")]
    pub source_x: u32,
    #[prost(uint32, tag = "9")]
    pub source_y: u32,
    #[prost(uint32, tag = "10")]
    pub source_width: u32,
    #[prost(uint32, tag = "11")]
    pub source_height: u32,
    /// 层次：负的在文字下面，低于 -2³⁰ 的连单元格的背景也盖在它上面。
    #[prost(sint32, tag = "12")]
    pub z: i32,
}

/// 窗口 → daemon：要一张图从 `offset` 起的字节。一次要一块，收到了再要下一块。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ImageFetch {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub handle: u64,
    #[prost(uint64, tag = "3")]
    pub offset: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum ImageFormat {
    /// 图片已经不在了（被删除、淘汰）：别的字段都是 0，没有字节。
    Missing = 0,
    Rgb = 1,
    Rgba = 2,
    Png = 3,
}

/// daemon → 窗口：一张图的一块字节。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ImageData {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub handle: u64,
    #[prost(enumeration = "ImageFormat", tag = "3")]
    pub format: i32,
    #[prost(uint32, tag = "4")]
    pub width: u32,
    #[prost(uint32, tag = "5")]
    pub height: u32,
    /// 整张图多少字节；`offset + bytes.len()` 到了它就取完了。
    #[prost(uint64, tag = "6")]
    pub total: u64,
    #[prost(uint64, tag = "7")]
    pub offset: u64,
    #[prost(bytes = "vec", tag = "8")]
    pub bytes: Vec<u8>,
}

/// pane 有了新输出（按 pane 节流广播给所有客户端，不占 epoch）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneActivity {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub out_seq: u64,
}

// ---- agent 状态（S2a，ADR-0011、docs/16 第 1 节） ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum AgentState {
    None = 0,
    Idle = 1,
    Working = 2,
    Done = 3,
    Blocked = 4,
    Error = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum AgentBlockedKind {
    Unspecified = 0,
    Permission = 1,
    Question = 2,
    Auth = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum StatusSource {
    Unknown = 0,
    Hook = 1,
    Osc7501 = 2,
    Osc9 = 3,
    /// 读屏幕认出来的（没有 hook、OSC 7501 的 agent CLI）。
    Screen = 4,
}

/// 一个 pane 的 agent 状态（易失，不落盘）。未读 = `turn > seen_turn`。
#[derive(Clone, PartialEq, prost::Message)]
pub struct PaneStatus {
    #[prost(enumeration = "AgentState", tag = "1")]
    pub state: i32,
    #[prost(enumeration = "AgentBlockedKind", tag = "2")]
    pub kind: i32,
    #[prost(string, tag = "3")]
    pub msg: String,
    #[prost(string, tag = "4")]
    pub app: String,
    #[prost(enumeration = "StatusSource", tag = "5")]
    pub source: i32,
    /// 每离开一次 Working（进入 Done / Blocked / Error）加一。
    #[prost(uint64, tag = "6")]
    pub turn: u64,
    #[prost(uint64, tag = "7")]
    pub seen_turn: u64,
    #[prost(uint64, tag = "8")]
    pub updated_unix_ms: u64,
    /// 0–100；101 表示没有进度。
    #[prost(uint32, tag = "9")]
    pub progress: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Hook {
    /// "claude"、"codex"。
    #[prost(string, tag = "1")]
    pub agent: String,
    #[prost(string, tag = "2")]
    pub event: String,
    /// agent 给 hook 的事件 JSON（原样）。
    #[prost(string, tag = "3")]
    pub payload: String,
    /// 等回答（Feed，S2b）：daemon 在回答、超时或撤回后才回复。
    #[prost(bool, tag = "4")]
    pub wait: bool,
    /// 在 `berth claude-teams` 里跑的（`TMUX` 是 Berth 设的）。
    #[prost(bool, tag = "5")]
    pub teams: bool,
}

/// 收件箱条目的种类（S2b）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum AttentionKind {
    Unspecified = 0,
    FeedRequest = 1,
    Blocked = 2,
    TurnDone = 3,
    Error = 4,
    Notification = 5,
}

/// 收件箱条目从哪里来（S2b）。来自终端输出的不可信。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum AttentionOrigin {
    Unspecified = 0,
    Hook = 1,
    TerminalOutput = 2,
    Cli = 3,
}

/// 收件箱的一条（S2b；易失：只在 daemon 正常重启时存一次，见 berthd `save_inbox`）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct AttentionItem {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    /// 所属 pane（`berth notify` 不指定时为空）。
    #[prost(string, tag = "2")]
    pub pane: String,
    #[prost(enumeration = "AttentionKind", tag = "3")]
    pub kind: i32,
    #[prost(string, tag = "4")]
    pub title: String,
    #[prost(string, tag = "5")]
    pub body: String,
    #[prost(enumeration = "AttentionOrigin", tag = "6")]
    pub origin: i32,
    #[prost(uint64, tag = "7")]
    pub created_unix_ms: u64,
    #[prost(bool, tag = "8")]
    pub read: bool,
    /// 产生时 pane 的 turn（去重用）。
    #[prost(uint64, tag = "9")]
    pub turn: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoveAttention {
    #[prost(uint64, tag = "1")]
    pub id: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct MarkRead {
    #[prost(uint64, repeated, tag = "1")]
    pub ids: Vec<u64>,
    /// true：标为未读。
    #[prost(bool, tag = "2")]
    pub unread: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Notify {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(string, tag = "2")]
    pub title: String,
    #[prost(string, tag = "3")]
    pub body: String,
}

/// 给一行打上书签，已经有的去掉。`row` 是绝对行号，属于哪个 `epoch`；对不上、行不在了、太多了时拒绝。
#[derive(Clone, PartialEq, prost::Message)]
pub struct ToggleBookmark {
    #[prost(string, tag = "1")]
    pub pane: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(uint64, tag = "3")]
    pub row: u64,
}

/// `berth notify --test`：不进收件箱，立刻用一条假通知跑一次 `[notify] command`，跑完才回复
/// （失败时 `Rejected` 带原因）。单独一个命令：旧 daemon 会说不认识，不会当成普通通知收下。
#[derive(Clone, PartialEq, prost::Message)]
pub struct NotifyTest {
    #[prost(string, tag = "1")]
    pub pane: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum FeedKind {
    Unspecified = 0,
    Permission = 1,
    Plan = 2,
    Question = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum FeedDecision {
    Unspecified = 0,
    Allow = 1,
    AllowAlways = 2,
    Deny = 3,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FeedOption {
    #[prost(string, tag = "1")]
    pub label: String,
    #[prost(string, tag = "2")]
    pub description: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FeedQuestion {
    #[prost(string, tag = "1")]
    pub question: String,
    #[prost(string, tag = "2")]
    pub header: String,
    #[prost(message, repeated, tag = "3")]
    pub options: Vec<FeedOption>,
    #[prost(bool, tag = "4")]
    pub multi: bool,
}

/// 一个挂起的 Feed 请求（S2b；易失）。文字都已清洗、限长。
#[derive(Clone, PartialEq, prost::Message)]
pub struct FeedRequest {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(string, tag = "2")]
    pub pane: String,
    #[prost(string, tag = "3")]
    pub agent: String,
    #[prost(enumeration = "FeedKind", tag = "4")]
    pub kind: i32,
    #[prost(string, tag = "5")]
    pub tool: String,
    /// 权限：工具摘要；计划：计划文本；提问：第一个问题。
    #[prost(string, tag = "6")]
    pub summary: String,
    #[prost(message, repeated, tag = "7")]
    pub questions: Vec<FeedQuestion>,
    /// 有可用的「总是允许」（Claude Code 给了允许类的权限建议）。
    #[prost(bool, tag = "8")]
    pub can_always: bool,
    #[prost(uint64, tag = "9")]
    pub deadline_unix_ms: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoveFeed {
    #[prost(uint64, tag = "1")]
    pub id: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct FeedAnswer {
    #[prost(string, tag = "1")]
    pub question: String,
    #[prost(string, repeated, tag = "2")]
    pub labels: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AnswerFeed {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(enumeration = "FeedDecision", tag = "2")]
    pub decision: i32,
    #[prost(message, repeated, tag = "3")]
    pub answers: Vec<FeedAnswer>,
    /// 拒绝 / 驳回时给 agent 的话（空则用默认文案）。
    #[prost(string, tag = "4")]
    pub message: String,
}

/// daemon 判定「该通知」的一条（S2b）。文字已清洗；终端来源的标题已加「终端输出：」。
#[derive(Clone, PartialEq, prost::Message)]
pub struct NotifyEvent {
    #[prost(uint64, tag = "1")]
    pub item_id: u64,
    #[prost(string, tag = "2")]
    pub pane: String,
    #[prost(string, tag = "3")]
    pub title: String,
    #[prost(string, tag = "4")]
    pub body: String,
    /// 只在应用不在前台时弹（一轮完成）。
    #[prost(bool, tag = "5")]
    pub background_only: bool,
    /// 产生时间（窗口丢掉重连时回放的旧通知）。
    #[prost(uint64, tag = "6")]
    pub unix_ms: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SetFocus {
    #[prost(string, tag = "1")]
    pub pane: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct MarkSeen {
    #[prost(string, tag = "1")]
    pub pane: String,
    /// true：标为未读（`seen_turn` 回退一格）。
    #[prost(bool, tag = "2")]
    pub unseen: bool,
}

// ---- 仓库与 worktree（S3c 规格 5.2） ----

#[derive(Clone, PartialEq, prost::Message)]
pub struct RepoState {
    /// 主 checkout 的根。
    #[prost(string, tag = "1")]
    pub root: String,
    /// 仓库 id（S3a 的 repo-id）。
    #[prost(string, tag = "2")]
    pub id: String,
    /// `berth.toml` 的问题（解析错误、未知的键）。
    #[prost(string, repeated, tag = "3")]
    pub warnings: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoveRepo {
    #[prost(string, tag = "1")]
    pub root: String,
}

/// 一条仓库命令（`berth.toml` 里的，S3c 规格 5.6）。
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct RepoCommand {
    /// `setup` / `archive` / `tab:<标题>`
    #[prost(string, tag = "1")]
    pub kind: String,
    #[prost(string, tag = "2")]
    pub text: String,
    #[prost(string, tag = "3")]
    pub hash: String,
}

/// 新建 / 删除的进度。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeProgress {
    /// 正在做的那一步（给人看的）。
    #[prost(string, tag = "1")]
    pub step: String,
    #[prost(uint32, tag = "2")]
    pub done: u32,
    #[prost(uint32, tag = "3")]
    pub total: u32,
    /// 失败的原因；空 = 还在进行。
    #[prost(string, tag = "4")]
    pub error: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeState {
    /// `<repo-id>:<tree-key>`
    #[prost(string, tag = "1")]
    pub id: String,
    /// 所属仓库的主 checkout 根。
    #[prost(string, tag = "2")]
    pub repo: String,
    #[prost(string, tag = "3")]
    pub path: String,
    /// 分支名；分离头指针为空。
    #[prost(string, tag = "4")]
    pub branch: String,
    #[prost(string, tag = "5")]
    pub head: String,
    /// 主 checkout。
    #[prost(bool, tag = "6")]
    pub main: bool,
    /// `todo` / `in-progress` / `in-review` / `completed`
    #[prost(string, tag = "7")]
    pub status: String,
    #[prost(string, tag = "8")]
    pub comment: String,
    /// 由 Berth 新建的。
    #[prost(bool, tag = "9")]
    pub by_berth: bool,
    #[prost(message, optional, tag = "10")]
    pub progress: Option<WorktreeProgress>,
    /// 等用户批准的仓库命令。
    #[prost(message, repeated, tag = "11")]
    pub pending: Vec<RepoCommand>,
    /// 新建时要告诉用户的事（本地文件只复制了一部分、共享目录没链接上）。
    #[prost(string, repeated, tag = "12")]
    pub notes: Vec<String>,
    /// 分支对应的 GitHub PR（S6d；问 `gh` 得来）。None = 没有、没问过或问不了。
    #[prost(message, optional, tag = "13")]
    pub pr: Option<PrState>,
}

/// worktree 分支的 PR 与 check 汇总（S6d）。
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct PrState {
    #[prost(uint32, tag = "1")]
    pub number: u32,
    /// `OPEN` / `MERGED` / `CLOSED`
    #[prost(string, tag = "2")]
    pub state: String,
    #[prost(bool, tag = "3")]
    pub draft: bool,
    #[prost(string, tag = "4")]
    pub url: String,
    #[prost(uint32, tag = "5")]
    pub passed: u32,
    #[prost(uint32, tag = "6")]
    pub failed: u32,
    #[prost(uint32, tag = "7")]
    pub pending: u32,
    /// 失败的 check 的名字（最多 20 个）。
    #[prost(string, repeated, tag = "8")]
    pub failed_names: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RemoveWorktree {
    #[prost(string, tag = "1")]
    pub id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeList {
    /// 只列这个仓库的（主 checkout 根或其下任意目录）；空 = 全部。
    #[prost(string, tag = "1")]
    pub repo: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeNew {
    /// 仓库里的任意目录。
    #[prost(string, tag = "1")]
    pub repo: String,
    #[prost(string, tag = "2")]
    pub branch: String,
    /// 起点；空 = 仓库默认分支。
    #[prost(string, tag = "3")]
    pub base: String,
    /// 不运行 `setup`。
    #[prost(bool, tag = "4")]
    pub no_setup: bool,
}

/// 从失败的那一步继续（也用于批准之后运行等着的命令）。
#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeRetry {
    #[prost(string, tag = "1")]
    pub id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeRemove {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(bool, tag = "2")]
    pub force: bool,
    #[prost(bool, tag = "3")]
    pub delete_branch: bool,
    #[prost(bool, tag = "4")]
    pub force_delete_branch: bool,
    /// 放弃 worktree 里改过 / 新加的本地文件（`.worktreeinclude` 管着的、被 git 忽略的）。
    #[prost(bool, tag = "5")]
    pub discard_local: bool,
    /// 这次删除是在看过 `RemoveCheck` 的结果之后确认的（窗口的删除确认）：`seen_*` 是当时看到的。
    /// 强制 / 放弃本地文件时，如果现在有清单之外的文件、或没批准的 archive 变多了，daemon 拒绝——
    /// 用户没看到的东西不会被这次确认带走。命令行不设它。
    #[prost(bool, tag = "6")]
    pub confirmed: bool,
    #[prost(string, repeated, tag = "7")]
    pub seen_dirty: Vec<String>,
    #[prost(string, repeated, tag = "8")]
    pub seen_local: Vec<String>,
    #[prost(uint32, tag = "9")]
    pub seen_unapproved: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeSet {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, optional, tag = "2")]
    pub status: Option<String>,
    #[prost(string, optional, tag = "3")]
    pub comment: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeApprove {
    /// 仓库里的任意目录。
    #[prost(string, tag = "1")]
    pub repo: String,
    /// 只列出等批准的命令，不批准。
    #[prost(bool, tag = "2")]
    pub list: bool,
    /// 撤销这个仓库的全部批准。
    #[prost(bool, tag = "3")]
    pub revoke: bool,
    /// 要批准的命令的哈希（用户看过的那几条）：只批准它们，且只在它们现在仍然等批准时。
    #[prost(string, repeated, tag = "4")]
    pub hashes: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RepoAdd {
    #[prost(string, tag = "1")]
    pub path: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct RepoForget {
    #[prost(string, tag = "1")]
    pub root: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeRemoveCheck {
    #[prost(string, tag = "1")]
    pub id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeSkip {
    #[prost(string, tag = "1")]
    pub id: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeRequest {
    #[prost(
        oneof = "worktree_request::Op",
        tags = "1, 2, 3, 4, 5, 6, 7, 8, 10, 11"
    )]
    pub op: Option<worktree_request::Op>,
    /// 请求方所在的 pane（`berth` 命令行如实上报它环境里的 `BERTH_PANE_ID`）：在 pane 里的请求方
    /// 不能批准仓库命令、只能动自己所在的 worktree。daemon 另外按进程树与控制终端判断；这一项补上
    /// 换了终端又断了父进程链（`script`、`tmux`）的情况。只是护栏：刻意不报的客户端不在防范之内。
    #[prost(string, tag = "9")]
    pub from_pane: String,
}

pub mod worktree_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Op {
        #[prost(message, tag = "1")]
        List(super::WorktreeList),
        #[prost(message, tag = "2")]
        New(super::WorktreeNew),
        #[prost(message, tag = "3")]
        Retry(super::WorktreeRetry),
        #[prost(message, tag = "4")]
        Remove(super::WorktreeRemove),
        #[prost(message, tag = "5")]
        Set(super::WorktreeSet),
        #[prost(message, tag = "6")]
        Approve(super::WorktreeApprove),
        #[prost(message, tag = "7")]
        RepoAdd(super::RepoAdd),
        #[prost(message, tag = "8")]
        RepoForget(super::RepoForget),
        /// 删除前看一眼会丢什么（只读；窗口的删除确认、`berth worktree rm --check`）。
        #[prost(message, tag = "10")]
        RemoveCheck(super::WorktreeRemoveCheck),
        /// 不运行这次新建剩下的仓库命令，结束新建。
        #[prost(message, tag = "11")]
        Skip(super::WorktreeSkip),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct WorktreeReply {
    #[prost(string, tag = "1")]
    pub message: String,
    /// 新建 / 设置后的 worktree（装箱：别让每个 `Frame` 都变大）。
    #[prost(message, optional, boxed, tag = "2")]
    pub worktree: Option<Box<WorktreeState>>,
    /// List 的结果。
    #[prost(message, repeated, tag = "3")]
    pub worktrees: Vec<WorktreeState>,
    /// 删除被拒时的未提交文件（前 20 个）。
    #[prost(string, repeated, tag = "4")]
    pub dirty: Vec<String>,
    /// 等批准的（Approve list）或刚批准的命令。
    #[prost(message, repeated, tag = "5")]
    pub commands: Vec<RepoCommand>,
    /// archive 的输出（前 4 KB）。
    #[prost(string, tag = "6")]
    pub output: String,
    /// RemoveCheck：在这个 worktree 里改过 / 新加的本地文件（被 git 忽略的，前 20 个）。
    #[prost(string, repeated, tag = "7")]
    pub local: Vec<String>,
    /// RemoveCheck：分支已经合进默认分支了。
    #[prost(bool, tag = "8")]
    pub merged: bool,
    /// RemoveCheck：会被关闭的 pane。
    #[prost(string, repeated, tag = "9")]
    pub panes: Vec<String>,
    /// RemoveCheck：`commands`（archive 命令）里还没批准的条数。
    #[prost(uint32, tag = "10")]
    pub unapproved: u32,
    /// 做成了，但有一部分没做到（worktree 删了、分支没删）：要让用户看到。
    #[prost(string, tag = "11")]
    pub warning: String,
}
