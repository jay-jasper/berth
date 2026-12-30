//! daemon actor：独占全部状态，串行处理连接与 pane 的消息（单写者，ADR-0008）。

use berth_i18n::tr;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use berth_pty::client::HolderInfo;
use berth_pty::protocol::RESUME_OLDEST;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use term_core::TermEngine;
use term_core::TermEvent;
use term_core::keys::{Key, KeyEvent, Modifiers};
use term_proto::frame_msg::Frame;
use term_proto::msg::*;

use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::mpsc::{Sender, UnboundedReceiver, UnboundedSender};

use crate::pane::{self, PaneEvent, PaneIo, PaneSpawn, PaneTerm, build_env};
use crate::screen::{
    ACTIVITY_INTERVAL, FRAME_INTERVAL, FlushAt, SendPolicy, Subscription, Update, flush_at,
    next_update, send_policy, sync_since_after,
};
use crate::state::{CatchUp, Change, FindError, PaneRec, State};
use crate::store::Store;
use berth_client::ids::new_pane_id;
use berth_client::paths::Paths;

/// Chat pane（ACP，P4 M）的运行时：没有终端、没有持有进程；`root_pid` 是 agent 子进程（端口、`berth` 的调用方都按它认）。
pub(crate) fn chat_rt(generation: u64, pid: u32) -> PaneRt {
    PaneRt {
        io: None,
        term: None,
        generation,
        closing: false,
        connecting: false,
        retries: 0,
        pending: Vec::new(),
        next_offset: 0,
        clipboard: ClipboardQuota::default(),
        cwd: String::new(),
        cwd_sent: None,
        prompted: false,
        type_line: None,
        codex_live: false,
        named_from: None,
        naming: false,
        busy: false,
        attach: None,
        lagging: false,
        screen: ScreenRt::default(),
        agent: crate::agent::AgentState::new(),
        root_pid: Some(pid),
        status_sent: None,
        status_pending: false,
        respawn: None,
        ck_offset: 0,
        sleeping: false,
        wake: false,
        woken: false,
        agent_at: None,
        teams: false,
        screen_seen: None,
        screen_guess: Default::default(),
    }
}

/// 离上一份检查点多少字节的输出才再存一份（规格 J；持有进程的缓冲是 4 MiB）。
const CHECKPOINT_BYTES: u64 = 1 << 20;
/// 最多存这么多个早到的 hook（见 `Daemon::early_hooks`）；超过的按「不在任何 pane 里」处理。
const MAX_EARLY_HOOKS: usize = 64;
/// 一条 `ImageData` 最多带这么多字节。
const IMAGE_CHUNK: usize = 1024 * 1024;
/// 一条连接上排着没写出去的大块数据（图片、历史、选区文本）最多这么多字节。一条选区文本最多 8 MiB。
const MAX_QUEUED_BULK_BYTES: usize = 12 * IMAGE_CHUNK;
pub(crate) const DEFAULT_GRACE: Duration = Duration::from_secs(2);
/// `RespawnPane` 等旧进程退出的上限（宽限期过后已经强杀，正常用不了这么久）。
const RESPAWN_PATIENCE: Duration = Duration::from_secs(30);
/// Compose 框一次最多发多少字节。
pub(crate) const MAX_PROMPT: usize = 256 * 1024;
/// 文件名单最多多少个、多少字节。
const MAX_FILES: usize = 50_000;
const MAX_FILES_BYTES: usize = 4 << 20;
/// 同时最多取几份文件名单。
const MAX_LISTING: usize = 4;
/// 选了「以后自动恢复」的 agent 记在数据目录的这个文件里（S6c）。
const AUTO_RESUME: &str = "auto_resume";
/// 没有 shell 集成的 shell 不报提示符：恢复出来之后等这么久就送那一行。
const TYPE_FALLBACK: Duration = Duration::from_secs(2);
/// 有集成的 shell 会报提示符：只有它半天没报（启动脚本很慢）才这样送。
const TYPE_PATIENCE: Duration = Duration::from_secs(30);

/// daemon 是不是以 root 运行（S6c：那样不接 agent 的会话）。
pub(crate) fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        rustix::process::getuid().is_root()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// 会话号要拼进打给 shell 的一行里：只认 UUID（`8-4-4-4-12` 个十六进制字符）。
pub(crate) fn valid_session(s: &str) -> bool {
    // 两家都发 UUID：只认这个样子。随便的字母数字加 `-` 不行：`--dangerously-skip-permissions` 也合那个规矩（终审 I1）。
    let parts: Vec<&str> = s.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 最多留多少个关掉的 pane（S5d）。
const MAX_CLOSED: usize = 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 每个连接最多排队的帧数。普通连接排满就断开（客户端太慢）；attach 端排满时暂停转发，
/// 等它追上后发一份新画面（像 tmux 对落后的客户端那样重画），daemon 内存因此有上限。
pub(crate) const CONN_QUEUE: usize = 4096;
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// 回到状态线程执行的续体（git 线程上的一步做完之后）。
pub(crate) type Cont = Box<dyn FnOnce(&mut Daemon) + Send>;

/// shell 报的目录最多多长。
const MAX_CWD: usize = 4096;
/// 持有进程没有回音时，两次重连最多隔多久。
const RETRY_MAX: Duration = Duration::from_secs(60);
/// 把目录告诉窗口的最短间隔。
const CWD_INTERVAL: Duration = Duration::from_millis(200);
/// 看目录在不在最多等多久。
pub(crate) const CWD_PATIENCE: Duration = Duration::from_secs(1);

/// OSC 7 里的主机名是不是本机。空的、`localhost` 算本机；别的要和本机的名字一样（不看域名部分与大小写）。
fn local_host(host: &str) -> bool {
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let short = |h: &str| h.split('.').next().unwrap_or("").to_ascii_lowercase();
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let own = NAME.get_or_init(own_host_name);
    !own.is_empty() && short(own) == short(host)
}

#[cfg(unix)]
fn own_host_name() -> String {
    let name = rustix::system::uname();
    name.nodename().to_string_lossy().into_owned()
}

#[cfg(windows)]
fn own_host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// 写剪贴板的配额：最多连着几次，之后每秒一次。只看「离上次多久」的话，在编辑器里连着复制两次，
/// 第二次会被丢掉，剪贴板里留下的是旧的。
#[derive(Debug, Default)]
pub(crate) struct ClipboardQuota {
    /// 用掉的次数与上次结算的时刻。
    used: u32,
    since: Option<Instant>,
}

impl ClipboardQuota {
    const BURST: u32 = 5;

    fn take(&mut self, now: Instant) -> bool {
        let since = *self.since.get_or_insert(now);
        let earned = now.saturating_duration_since(since).as_secs();
        if earned > 0 {
            self.used = self
                .used
                .saturating_sub(u32::try_from(earned).unwrap_or(u32::MAX));
            self.since = Some(since + Duration::from_secs(earned));
        }
        let ok = self.used < Self::BURST;
        self.used += u32::from(ok);
        ok
    }
}

/// 一条连接的写端任务。
pub struct Wire {
    /// 排在队列里还没写出去的字节数（`Frame::queued_bytes`：大块数据和屏幕帧）：写端写一条减一条。
    pub bulk_bytes: Arc<AtomicUsize>,
    /// 对方不读时写端卡在写里，丢掉队列它也不知道：中止它，连接才真的关上。
    pub writer: tokio::task::AbortHandle,
}

pub enum ToDaemon {
    /// git 线程上的一段代码跑完了：在状态线程上接着做（S3c）。
    Continue(Cont),
    Connect {
        conn: u64,
        hello: Hello,
        out: Sender<Frame>,
        wire: Wire,
        /// 连接对端的 pid（取不到为 None）：hook 用它归属 pane。
        peer_pid: Option<u32>,
    },
    Frame {
        conn: u64,
        frame: Frame,
    },
    Disconnect {
        conn: u64,
    },
    Pane {
        id: String,
        generation: u64,
        ev: PaneEvent,
    },
    /// 关掉的 pane 留到头了（S5d）。
    CloseExpire {
        id: String,
        seq: u64,
    },
    /// 目录看过了的新建请求（`new_pane_near`）。
    NewPane {
        conn: u64,
        cmd_id: u64,
        np: NewPane,
    },
    /// 持有进程已启动（还没连上）：先把记录写下来，免得连接失败或 daemon 此刻退出时留下没人知道的 shell。
    HolderStarted {
        id: String,
    },
    /// Feed 请求到期：交还「无决定」（S2b）。
    FeedExpire {
        id: u64,
    },
    /// 回合边界的快照拍完了（S3a）：回复等着的 hook。
    GitDone {
        token: u64,
    },
    /// 等快照的时间到了：先回复 hook。
    GitWait {
        token: u64,
    },
    /// git 线程算好的 diff / 回合列表。
    GitReply {
        conn: u64,
        req_id: u64,
        resp: response::Resp,
    },
    /// 定期维护影子仓库。
    GitMaintain,
    /// git 线程做完了一个审查操作（S3b）。
    ReviewDone {
        conn: Option<u64>,
        req_id: u64,
        pane: Option<String>,
        dir: PathBuf,
        explicit_dir: bool,
        result: Result<crate::turns::ReviewOutcome, Rejected>,
        intent: crate::gitwork::ReviewIntent,
    },
    /// 排队的发送到期（S3b）。
    SendExpire {
        pane: String,
        seq: u64,
    },
    /// 断线后的重连结果。
    Reconnected {
        id: String,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
        /// 连不上时：持有进程确实不在了（不只是没有回音）。
        gone: bool,
    },
    /// 上次没有回音的，再连一次。
    Reconnect {
        id: String,
        generation: u64,
    },
    Spawned {
        conn: u64,
        cmd_id: u64,
        id: String,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
    },
    /// 屏幕推送或 `PaneActivity` 的定时点到了（S1b 规格 5.2）。
    Tick {
        pane: String,
    },
}

/// 排队等 agent 空闲的发送（S3b 规格 5.4）。
pub(crate) struct PendingSend {
    pub(crate) dir: PathBuf,
    pub(crate) explicit_dir: bool,
    pub(crate) no_submit: bool,
    /// 区分同一个 pane 先后排的两次（到期只取消自己那一次）。
    pub(crate) seq: u64,
}

/// 把终端接到别处去的程序。
pub(crate) fn is_gateway(name: &str) -> bool {
    let n = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let n = n.strip_suffix(".exe").unwrap_or(n);
    matches!(
        n,
        "ssh"
            | "mosh-client"
            | "et"
            | "telnet"
            | "docker"
            | "podman"
            | "kubectl"
            | "tmux"
            | "screen"
            | "zellij"
            | "wsl"
            | "sudo"
            | "su"
            | "doas"
            | "script"
    )
}

/// 常见的交互式 shell：前台是它们时不往 pane 里粘多行文字。
pub(crate) fn is_shell(name: &str) -> bool {
    let n = name.trim_start_matches('-');
    let n = n.rsplit(['/', '\\']).next().unwrap_or(n);
    let n = n.strip_suffix(".exe").unwrap_or(n);
    matches!(
        n,
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "dash"
            | "ksh"
            | "mksh"
            | "tcsh"
            | "csh"
            | "nu"
            | "pwsh"
            | "powershell"
            | "cmd"
            | "elvish"
            | "xonsh"
    )
}

/// 排队的发送最多等这么久。
const SEND_QUEUE_TIMEOUT: Duration = Duration::from_secs(600);

/// 交给 `agent_signal` 的信号（拥有的数据，避免借用 pane 的终端）。
pub(crate) enum AgentInput {
    /// 用户在 Feed 卡片上答了。
    Answered {
        tool: String,
        input: serde_json::Value,
    },
    Osc7501,
    Osc9(String),
    Exited,
    Hook {
        agent: String,
        event: String,
        payload: String,
    },
}

/// 只有消息或进度变化时，状态补丁每 pane 至多这么久一次。
const STATUS_INTERVAL: Duration = Duration::from_secs(1);

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 一个 pane 的屏幕同步状态（S1b）。
#[derive(Default)]
pub(crate) struct ScreenRt {
    /// 订阅了这个 pane 的连接。
    pub(crate) subs: HashMap<u64, Subscription>,
    /// 输出计数：每块新输出加 1。
    pub(crate) out_seq: u64,
    last_flush: Option<Instant>,
    /// DEC 2026 同步输出从什么时候开始（没在同步为 None）。
    sync_since: Option<Instant>,
    /// 上次看到的 `Terminal::sync_ends`。
    sync_ends_seen: u64,
    last_activity: Option<Instant>,
    activity_pending: bool,
    /// 已经排好的最早一个 `Tick`。
    tick_at: Option<Instant>,
}

/// 一个 pane 的运行时。`term` 为 None 表示连接还没就绪（事件先进 `pending`），
/// 或 daemon 启动时连不上它（已退出）。
pub(crate) struct PaneRt {
    pub(crate) io: Option<PaneIo>,
    pub(crate) term: Option<PaneTerm>,
    pub(crate) generation: u64,
    pub(crate) closing: bool,
    /// 正在连它的持有进程（刚新建、断线重连）。
    connecting: bool,
    /// 连着几次没有回音。
    retries: u32,
    pub(crate) pending: Vec<PaneEvent>,
    /// 已处理到的输出结尾偏移（断线重连从这里续上）。
    pub(crate) next_offset: u64,
    /// attach 端的连接（S1 规格 5.5：同时只有一个）。
    pub(crate) attach: Option<u64>,
    /// attach 端的队列满过：暂停转发，追上后重发画面。
    pub(crate) lagging: bool,
    pub(crate) screen: ScreenRt,
    /// agent 状态仲裁（S2a）。
    pub(crate) agent: crate::agent::AgentState,
    /// pane 根进程的 pid（hook 归属用；连上持有进程之前为 None）。
    pub(crate) root_pid: Option<u32>,
    /// 上次推送状态补丁的时刻与是否有被节流压住的更新（只有 msg / progress 变化时每秒至多一次）。
    pub(crate) status_sent: Option<Instant>,
    pub(crate) status_pending: bool,
    pub(crate) clipboard: ClipboardQuota,
    /// shell 报的当前目录（OSC 7）。程序给的，只拿来显示、当新 shell 的起始目录。
    pub(crate) cwd: String,
    /// 上次把目录告诉窗口的时刻：程序可以一直换，告诉窗口的有个最短间隔。
    pub(crate) cwd_sent: Option<Instant>,
    /// 程序上次报状态（OSC 7501）之后，又出来过 shell 提示符（OSC 133 A）。
    prompted: bool,
    /// 恢复出来的 pane：等第一个提示符出来，把这一行当作用户打的送进去（S6c）。
    type_line: Option<String>,
    /// 这个 pane 里正跑着 Codex（它退出时什么都不报：回到 shell 提示符就算退出了）。
    codex_live: bool,
    /// 有命令在跑（OSC 133 `C` 之后、`D` / `A` 之前）。没有 shell 集成的一直算在跑（S6d：要扫端口）。
    busy: bool,
    /// pane 命名的 agent 总结：上次拿哪轮的提问总结过、现在是不是正在总结。
    named_from: Option<String>,
    naming: bool,
    /// `RespawnPane` 等着旧进程退出：退出后用同一个 id 起它（请求方的连接、命令号、新进程）。
    respawn: Option<(u64, u64, NewPane)>,
    /// 上次存的检查点到持有进程输出的第几个字节。
    pub(crate) ck_offset: u64,
    /// 正在让它休眠：进程退出后 pane 留着。
    pub(crate) sleeping: bool,
    /// 还没停好就要它醒：停好了马上唤醒。
    pub(crate) wake: bool,
    /// 是唤醒时起的：没起来就还当作休眠着，可以再试。
    pub(crate) woken: bool,
    /// 最近一次调 hook 的 agent 是哪个进程（前台进程组的组长）。
    pub(crate) agent_at: Option<u32>,
    /// 在 `berth claude-teams` 里：换个 shell 接不回来。
    pub(crate) teams: bool,
    /// 读屏幕兜底（N12）：上次看的时候、防抖。
    pub(crate) screen_seen: Option<Instant>,
    pub(crate) screen_guess: crate::screen_rules::Debounce,
}

impl PaneRt {
    /// 不在启动、换进程、关、休眠的途中，也没有等着打进去的字。
    pub(crate) fn steady(&self) -> bool {
        self.io.is_some()
            && !self.closing
            && !self.connecting
            && !self.sleeping
            && self.respawn.is_none()
            && self.type_line.is_none()
    }
}

/// 端口扫描的进度（S6d 规格 5.1）。
#[derive(Default)]
pub(crate) struct PortScan {
    running: bool,
    /// 扫的时候又要扫：扫完再来一次。
    again: bool,
    /// 「有命令在跑就每 10 秒扫一次」的链条在转。
    ticking: bool,
    /// 最近一个命令开始的时刻；「开始后 1、3、10 秒」的链条在转时为 Some。新的开始只挪这个时刻，不另起链条。
    started: Option<Instant>,
}

/// 有命令在跑时多久扫一次端口。
const PORT_TICK: Duration = Duration::from_secs(10);
/// 命令开始后第几秒扫（服务起来要时间）。
const PORT_AFTER_START: [u64; 3] = [1, 3, 10];
/// 一个 pane 最多列多少个端口。
const MAX_PORTS: usize = 32;

/// 界面上关掉、还能恢复的 pane（S5d）。`PaneRt` 照旧留着：输出照收。
pub(crate) struct Closed {
    pub(crate) rec: PaneRec,
    /// 第几个关的。
    seq: u64,
}

pub(crate) struct Daemon {
    pub(crate) closed: HashMap<String, Closed>,
    pub(crate) next_closed: u64,
    /// 正在取几份文件名单（S5d）。
    pub(crate) listing: usize,
    /// 恢复要用的（S6c）：pane → 最后的目录、agent 的会话。
    pub(crate) extras: HashMap<String, crate::store::Extra>,
    /// 用户选了「以后自动恢复」的 agent。
    pub(crate) auto_resume: std::collections::BTreeSet<String>,
    /// 通知接外部命令：在等的、在跑的。
    pub(crate) notify: crate::notifycmd::NotifyCmd,
    /// 从什么时候起随时可以休眠（规格 F；只在打开自动休眠时记）。
    pub(crate) idle_since: HashMap<String, Instant>,
    /// 批注正在组装、马上要粘进去的 pane。
    pub(crate) delivering: std::collections::HashSet<String>,
    /// 正在看目录、马上要醒的。
    pub(crate) waking: std::collections::HashSet<String>,
    pub(crate) port_scan: PortScan,
    pub(crate) prs: crate::prs::PrPoll,
    /// 握手时告诉每个客户端的事（S6e：没开 linger）。
    pub(crate) warnings: Vec<String>,
    /// 局域网网页远程控制（ADE F6）：(监听地址, 证书指纹, 设备)；没开是 None。
    /// 这台机器上执行过的命令（现代输入框的建议与 ⌃R 搜索）。
    pub(crate) history: crate::shell_history::History,
    pub(crate) webctl: Option<(
        String,
        String,
        std::sync::Arc<std::sync::Mutex<crate::webctl::auth::Devices>>,
    )>,
    pub(crate) paths: Paths,
    pub(crate) store: Store,
    pub(crate) holder_src: Result<PathBuf, String>,
    /// agent 包装脚本与 shell 集成（找不到 berth CLI 时为 None：pane 照常启动、不注入）。
    pub(crate) integration: Option<crate::shims::Integration>,
    /// 收件箱（S2b；易失）。
    pub(crate) inbox: crate::inbox::Inbox,
    pub(crate) state: State,
    pub(crate) panes: HashMap<String, PaneRt>,
    pub(crate) conns: HashMap<u64, Sender<Frame>>,
    pub(crate) tx: UnboundedSender<ToDaemon>,
    pub(crate) next_generation: u64,
    /// 正在拉起的 pane 的记录（`Spawned` 到达后才进状态）。
    pub(crate) pending_recs: HashMap<String, PaneRec>,
    /// 说过自己能画图片的连接。有一个在，图片就开着（不管它现在看哪个 pane：窗口切走再切回来，
    /// 图得还在；程序在没显示的 pane 里启动时探测也得到「支持」）。
    pub(crate) image_conns: std::collections::HashSet<u64>,
    pub(crate) wires: HashMap<u64, Wire>,
    /// 最近一次上报的单元格像素大小：还没显示过的 pane 先用它。
    pub(crate) cell: (u16, u16),
    /// 允许程序叫我们读文件（`images::FILES_ENV`）。
    pub(crate) image_files: bool,
    /// 用户的配置：启动时读，每次新建 pane 时重读。
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) config: berth_client::config::Config,
    pub(crate) config_warnings: Vec<String>,
    /// 来得比 `Spawned` 早的 hook（pane 的程序已经在跑，我们还不知道它的 pid）：(连接, 命令编号, 事件)。
    pub(crate) early_hooks: Vec<(u64, u64, Hook)>,
    /// 连接 → 对端 pid（S2a）。
    pub(crate) peer_pids: HashMap<u64, u32>,
    /// 每个连接的客户端种类（「有客户端在线」用）与它报告的正在看的 pane（S2b Feed）。
    pub(crate) conn_kinds: HashMap<u64, ClientKind>,
    pub(crate) focus: HashMap<u64, String>,
    /// 挂起的 Feed 请求（S2b）与超时。
    pub(crate) feeds: crate::feed::Feeds,
    pub(crate) feed_timeout: Duration,
    /// git 工作线程（S3a）。
    pub(crate) git: std::sync::mpsc::Sender<crate::gitwork::GitJob>,
    /// 等回合快照的 hook：token → (连接, 命令 id, 要写回的输出, pane, 是不是一轮的开始)。
    pub(crate) hook_waits: HashMap<u64, (u64, u64, String, String, bool)>,
    pub(crate) next_wait: u64,
    /// 排队等 agent 空闲的发送（S3b）：pane → 排队信息。只在内存里。
    pub(crate) pending_sends: HashMap<String, PendingSend>,
    /// 编排的活（P4 K）。
    pub(crate) tasks: crate::tasks::Tasks,
    /// 外部浏览器（P4 L）：按需拉起；在做的操作数；等用户批准的操作（Feed 请求的编号 → 操作）。
    pub(crate) browser: std::sync::Arc<crate::browser::Browser>,
    pub(crate) browser_ops: usize,
    pub(crate) browser_waiting: HashMap<u64, crate::browser::Waiting>,
    /// Chat pane（ACP，P4 M）。
    pub(crate) chats: HashMap<String, crate::acp::Chat>,
    /// agent 会话已经结束的 pane（S3b 审查 C1）。
    pub(crate) sessions_ended: std::collections::HashSet<String>,
    pub(crate) next_send_seq: u64,
    /// 仓库与 worktree（S3c）。
    pub(crate) wt: crate::worktrees::Worktrees,
    /// 队列排满的普通连接：处理完当前消息后断开。
    pub(crate) slow: std::cell::RefCell<Vec<u64>>,
    /// 运行状况（`Request::Stats`）。
    pub(crate) run_stats: RunStats,
    /// `berth pane prompt --wait` 在等的：这一轮做完再回复。
    pub(crate) prompt_waiters: Vec<PromptWaiter>,
    /// 用户给读屏幕兜底加的规则（配置目录里的 `agent-rules.toml`）。
    pub(crate) agent_rules: Vec<crate::screen_rules::UserRule>,
    /// 写检查点时拿着：后台的那一次和停下时的不同时写。
    pub(crate) ck_lock: Arc<std::sync::Mutex<()>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn home() -> String {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .to_string_lossy()
        .into_owned()
}

fn bytes_to_os(v: Vec<u8>) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(v)
    }
    #[cfg(windows)]
    {
        OsString::from(String::from_utf8_lossy(&v).into_owned())
    }
}

pub(crate) fn rejected(
    cmd_id: u64,
    reason: Reason,
    message: impl Into<String>,
    epoch: u64,
) -> Frame {
    Frame::CommandReply(CommandReply {
        reply: Some(command_reply::Reply::Rejected(Rejected {
            cmd_id,
            reason: reason as i32,
            message: message.into(),
            epoch,
        })),
    })
}

/// 协议里的按键 → 内核的按键事件。不认识的键、非法的码点：没有（这次按键丢掉）。
pub(crate) fn to_term_key(k: &KeyInput) -> Option<KeyEvent> {
    use term_core::keys::{KeyKind, ModifierKey};
    let key = match NamedKey::try_from(k.key).ok()? {
        NamedKey::Char => Key::Char(char::from_u32(k.ch)?),
        NamedKey::Enter => Key::Enter,
        NamedKey::Tab => Key::Tab,
        NamedKey::Escape => Key::Escape,
        NamedKey::Backspace => Key::Backspace,
        NamedKey::Up => Key::Up,
        NamedKey::Down => Key::Down,
        NamedKey::Left => Key::Left,
        NamedKey::Right => Key::Right,
        NamedKey::Home => Key::Home,
        NamedKey::End => Key::End,
        NamedKey::PageUp => Key::PageUp,
        NamedKey::PageDown => Key::PageDown,
        NamedKey::Insert => Key::Insert,
        NamedKey::Delete => Key::Delete,
        NamedKey::F => Key::F(u8::try_from(k.f).ok()?),
        NamedKey::KpDigit => Key::KpDigit(u8::try_from(k.f).ok().filter(|n| *n <= 9)?),
        NamedKey::KpDecimal => Key::KpDecimal,
        NamedKey::KpDivide => Key::KpDivide,
        NamedKey::KpMultiply => Key::KpMultiply,
        NamedKey::KpSubtract => Key::KpSubtract,
        NamedKey::KpAdd => Key::KpAdd,
        NamedKey::KpEnter => Key::KpEnter,
        NamedKey::KpEqual => Key::KpEqual,
        NamedKey::KpSeparator => Key::KpSeparator,
        NamedKey::KpBegin => Key::KpBegin,
        NamedKey::CapsLock => Key::CapsLock,
        NamedKey::ScrollLock => Key::ScrollLock,
        NamedKey::NumLock => Key::NumLock,
        NamedKey::PrintScreen => Key::PrintScreen,
        NamedKey::Pause => Key::Pause,
        NamedKey::Menu => Key::Menu,
        NamedKey::Modifier => Key::Modifier(match k.f {
            0 => ModifierKey::LeftShift,
            1 => ModifierKey::LeftControl,
            2 => ModifierKey::LeftAlt,
            3 => ModifierKey::LeftSuper,
            4 => ModifierKey::LeftHyper,
            5 => ModifierKey::LeftMeta,
            6 => ModifierKey::RightShift,
            7 => ModifierKey::RightControl,
            8 => ModifierKey::RightAlt,
            9 => ModifierKey::RightSuper,
            10 => ModifierKey::RightHyper,
            11 => ModifierKey::RightMeta,
            12 => ModifierKey::IsoLevel3Shift,
            13 => ModifierKey::IsoLevel5Shift,
            _ => return None,
        }),
    };
    // 0 = 没有；不是合法码点的也当没有。
    let ch = |v: u32| (v != 0).then(|| char::from_u32(v)).flatten();
    let mut ev = KeyEvent::new(
        key,
        Modifiers {
            shift: k.shift,
            alt: k.alt,
            ctrl: k.ctrl,
            sup: k.sup,
            hyper: k.hyper,
            meta: k.meta,
            caps_lock: k.caps_lock,
            num_lock: k.num_lock,
        },
    );
    ev.kind = match k.kind {
        0 => KeyKind::Press,
        1 => KeyKind::Repeat,
        2 => KeyKind::Release,
        _ => return None,
    };
    ev.text = ch(k.text);
    ev.shifted = ch(k.shifted);
    ev.base = ch(k.base);
    Some(ev)
}

/// 协议里的鼠标事件 → 内核的。不认识的类型与按钮：没有。
fn to_term_mouse(m: &term_proto::msg::MouseInput) -> Option<term_core::mouse::MouseEvent> {
    use term_core::mouse::{MouseButton, MouseEvent, MouseKind};
    let kind = match m.kind {
        0 => MouseKind::Press,
        1 => MouseKind::Release,
        2 => MouseKind::Move,
        _ => return None,
    };
    let button = match m.button {
        0 => None,
        1 => Some(MouseButton::Left),
        2 => Some(MouseButton::Middle),
        3 => Some(MouseButton::Right),
        4 => Some(MouseButton::WheelUp),
        5 => Some(MouseButton::WheelDown),
        6 => Some(MouseButton::WheelLeft),
        7 => Some(MouseButton::WheelRight),
        n => Some(MouseButton::Extra(u8::try_from(n - 8).ok()?)),
    };
    // 按下与松开一定有按钮。
    if button.is_none() && kind != MouseKind::Move {
        return None;
    }
    Some(MouseEvent {
        kind,
        button,
        // 太大的坐标夹到上限（内核再夹到屏幕里）。
        x: u16::try_from(m.x).unwrap_or(u16::MAX),
        y: u16::try_from(m.y).unwrap_or(u16::MAX),
        mods: Modifiers {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.ctrl,
            ..Modifiers::default()
        },
    })
}

#[derive(PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
}

impl Daemon {
    pub(crate) fn sink(&self, id: &str, generation: u64) -> impl Fn(PaneEvent) + Send + 'static {
        let tx = self.tx.clone();
        let id = id.to_string();
        move |ev| {
            let _ = tx.send(ToDaemon::Pane {
                id: id.clone(),
                generation,
                ev,
            });
        }
    }

    pub(crate) fn generation(&mut self) -> u64 {
        self.next_generation += 1;
        self.next_generation
    }

    pub(crate) async fn run(mut self, mut rx: UnboundedReceiver<ToDaemon>) {
        while let Some(msg) = rx.recv().await {
            self.run_stats.inbound = rx.len();
            let kind = msg.label();
            let started = Instant::now();
            let flow = self.handle(msg);
            self.run_stats.note(kind, started.elapsed());
            self.drop_slow();
            if flow == Flow::Stop {
                break;
            }
        }
        // 正常停下：最后存一次，下一个 daemon 从这里接着（画面、收件箱）。
        self.checkpoint_all(true);
        self.save_inbox();
        self.browser.shutdown();
        self.chats_shutdown();
        let attached: Vec<u64> = self.panes.values().filter_map(|rt| rt.attach).collect();
        for conn in attached {
            self.send(
                conn,
                Frame::Detached(Detached {
                    reason: DetachReason::DaemonStopping as i32,
                }),
            );
        }
        for (_, out) in self.conns.drain() {
            let _ = out.try_send(Frame::Bye(Bye {}));
        }
        self.end_closed(&mut rx).await;
        // 丢弃连接（发 Bye）；持有进程继续运行（ADR-0009）。
        self.panes.clear();
    }

    /// daemon 要停了：关掉、等着恢复的那些没有人会再看见，现在就结束，等它们真的退出。
    async fn end_closed(&mut self, rx: &mut UnboundedReceiver<ToDaemon>) {
        let ids: Vec<String> = self.closed.keys().cloned().collect();
        if ids.is_empty() {
            return;
        }
        // 开着的先断开：等的时候它们要是退出了，留给下次启动的 daemon 去收，不在这里丢掉。
        self.panes.retain(|id, _| self.closed.contains_key(id));
        for id in &ids {
            // 万一等不到：下次启动时当作过期的，接着结束。
            if let Err(e) = self
                .store
                .apply(&crate::state::Persist::CloseNow(id.clone()))
            {
                log::error!("persist: {e}");
            }
            self.close_pane_now(id, DEFAULT_GRACE);
        }
        let deadline = tokio::time::Instant::now() + DEFAULT_GRACE + Duration::from_secs(1);
        while !self.closed.is_empty() {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(
                    msg @ (ToDaemon::Pane { .. }
                    | ToDaemon::Reconnected { .. }
                    | ToDaemon::Reconnect { .. }),
                )) => {
                    self.handle(msg);
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
    }

    /// hook 报了会话号（S6c）：存起来，机器重启后用它接回会话。只存号，不存提示词。
    fn note_session(&mut self, id: &str, h: &Hook) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&h.payload) else {
            return;
        };
        let session = match h.agent.as_str() {
            "claude" => v.get("session_id"),
            "codex" => v.get("thread-id"),
            _ => None,
        };
        let Some(session) = session
            .and_then(|s| s.as_str())
            .filter(|s| valid_session(s))
        else {
            return;
        };
        let known = self.extras.get(id);
        if known.is_some_and(|e| e.agent == h.agent && e.session == session) {
            return;
        }
        if let Err(e) = self.store.set_session(id, &h.agent, session) {
            log::error!("persist: {e}");
        }
        if let Some(rt) = self.panes.get_mut(id) {
            rt.codex_live |= h.agent == "codex";
        }
        let extra = self.extras.entry(id.to_string()).or_default();
        (extra.agent, extra.session) = (h.agent.clone(), session.to_string());
        let agent = h.agent.clone();
        self.update(id, |r| r.resume = agent);
    }

    /// agent 退出了：不再恢复它的会话，目录留着。
    fn forget_session(&mut self, id: &str) {
        // 是我们让它停的：会话留着，唤醒时接回。
        let resting = self.panes.get(id).is_some_and(|rt| rt.sleeping)
            || self.state.pane(id).is_some_and(|r| r.asleep);
        if resting {
            return;
        }
        let Some(extra) = self.extras.get_mut(id).filter(|e| !e.agent.is_empty()) else {
            return;
        };
        (extra.agent, extra.session) = (String::new(), String::new());
        if let Err(e) = self.store.set_session(id, "", "") {
            log::error!("persist: {e}");
        }
        self.update(id, |r| r.resume = String::new());
    }

    /// 恢复出来的 `new` 起来了：旧的删掉，标签里换成新的 id。
    fn replaced(&mut self, old: &str, new: &str) {
        if self.state.pane(old).is_some_and(|r| !r.alive) {
            let change = self.state.replace_in_tabs(old, new);
            self.commit(change);
            self.remove(old);
        }
    }

    fn save_auto_resume(&self) {
        let text: String = self.auto_resume.iter().map(|a| format!("{a}\n")).collect();
        if let Err(e) = std::fs::write(self.paths.data_dir.join(AUTO_RESUME), text) {
            log::error!("persist: {e}");
        }
    }

    /// 把一个进程已经不在的 pane 恢复出来：同一个目录、同一个名字，起默认 shell；有会话的，
    /// 等提示符出来再把接回会话的那一行打进去。目录看不到的不恢复。
    fn restore_pane(&mut self, old: &str) {
        let Some(rec) = self.state.pane(old).filter(|r| r.restorable).cloned() else {
            return;
        };
        let extra = self.extras.get(old).cloned().unwrap_or_default();
        let dir = match extra.dir.as_str() {
            "" => rec.cwd.clone(),
            d => d.to_string(),
        };
        // root 的会话不接：只开 shell。
        let line = extra.resume_line().filter(|_| !running_as_root());
        let title = match extra.title.as_str() {
            "" => rec.name.clone(),
            t => t.to_string(),
        };
        // 不会再恢复第二次。
        self.update(old, |r| r.restorable = false);
        let tx = self.tx.clone();
        let old = old.to_string();
        tokio::spawn(async move {
            let inside = PathBuf::from(&dir).join(".");
            let look = tokio::task::spawn_blocking(move || inside.is_dir());
            let here = matches!(tokio::time::timeout(CWD_PATIENCE, look).await, Ok(Ok(true)));
            let cont: Cont = Box::new(move |d: &mut Daemon| {
                if !here {
                    log::warn!("pane {old}: {dir} is gone; not restoring");
                    return;
                }
                let np = NewPane {
                    cwd: dir,
                    cols: u32::from(rec.cols.max(20)),
                    rows: u32::from(rec.rows.max(5)),
                    ..Default::default()
                };
                let Some(id) = d.new_pane(0, 0, np) else {
                    d.update(&old, |r| r.restorable = true);
                    return;
                };
                // 用户起的名字跟着恢复（库里的那份由下面的 copy_extra 带过去）。
                if let Some(r) = d.pending_recs.get_mut(&id) {
                    r.name = title.clone();
                }
                // 新 pane 接着用旧的那份：再重启一次还能恢复（终审 M3）。
                if let Err(e) = d.store.copy_extra(&old, &id) {
                    log::error!("persist: {e}");
                }
                if let Some(mut e) = d.extras.get(&old).cloned() {
                    e.exited = false;
                    let agent = match valid_session(&e.session) {
                        true => e.agent.clone(),
                        false => String::new(),
                    };
                    d.extras.insert(id.clone(), e);
                    // 这时多半还在启动：记录在 `pending_recs` 里。
                    if let Some(r) = d.pending_recs.get_mut(&id) {
                        r.resume = agent.clone();
                    }
                    d.update(&id, |r| r.resume = agent);
                }
                // 旧的等新的起来了再删（`replaced`）：没起来的话还能再恢复一次，存着的布局也不会指空。
                if let Some(r) = d.pending_recs.get_mut(&id) {
                    r.replaces = old.clone();
                }
                d.type_later(&id, line);
            });
            let _ = tx.send(ToDaemon::Continue(cont));
        });
    }

    /// 刚起了默认 shell 的 pane：等提示符出来，把接回会话的那一行打进去。
    pub(crate) fn type_later(&mut self, id: &str, line: Option<String>) {
        if let Some(rt) = self.panes.get_mut(id) {
            rt.type_line = line;
        }
        // 有集成的 shell 会报提示符，等它；没有的等一小会儿就送。
        let shell = berth_session::locate::default_shell();
        let shell = shell[0].to_string_lossy();
        let name = shell.rsplit('/').next().unwrap_or_default();
        let marks = self.config.shell_integration && matches!(name, "zsh" | "bash");
        let patience = if marks { TYPE_PATIENCE } else { TYPE_FALLBACK };
        let generation = self.panes.get(id).map(|rt| rt.generation);
        let (tx, id) = (self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(patience).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(move |d: &mut Daemon| {
                // 又换过进程的，有它自己的一次。
                if d.panes.get(&id).map(|rt| rt.generation) == generation {
                    d.type_now(&id);
                }
            })));
        });
    }

    /// daemon 重启：把检查点当成一块输出喂进去（标题、目录、命令标记照常处理），再接着要它之后的字节。
    /// `size`：持有进程现在的尺寸。
    fn feed_checkpoint(&mut self, id: &str, ck: crate::checkpoint::Checkpoint, size: (u16, u16)) {
        // 检查点是我们自己写的、当初的输出早就应答过：不管里面有什么，都不往 PTY 里回话。
        let gate = self
            .panes
            .get_mut(id)
            .and_then(|rt| rt.term.as_mut())
            .map(|t| std::mem::replace(&mut t.gate, berth_session::gate::ReplyGate::new(u64::MAX)));
        self.on_output(id, 0, ck.bytes);
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        rt.next_offset = ck.offset;
        rt.ck_offset = ck.offset;
        if let Some(term) = rt.term.as_mut() {
            if let Some(gate) = gate {
                term.gate = gate;
            }
            term.term.restore_bookmarks(&ck.bookmarks);
            if term_core::TermEngine::size(&term.term) != size {
                term.term.resize(size.0.max(1), size.1.max(1));
            }
        }
    }

    /// 存检查点（规格 J）。`now`：daemon 要停了，有新输出的都在这里写完。
    /// 平时只存离上一份已经有 `CHECKPOINT_BYTES` 的：少于这些，持有进程的缓冲（4 MiB）还盖得住，旧的那份
    /// 加上缓冲里之后的字节就是现在的样子，不必每次重写几 MB。一个 pane 一条消息、做完再排下一个：
    /// 历史满的 pane 生成一次要几十到上百毫秒，中间让别的消息（输入）插进来。
    pub(crate) fn checkpoint_all(&mut self, now: bool) {
        let ids: Vec<String> = self.panes.keys().cloned().collect();
        match now {
            // 停下时：就在这里写完（先等后台那一份写完，免得它晚到、盖掉更新的）。
            true => {
                for id in ids {
                    if let Some(job) = self.checkpoint(&id, true) {
                        let _held = self.ck_lock.lock().expect("checkpoint lock");
                        job();
                    }
                }
            }
            false => {
                self.enforce_history_budget();
                self.checkpoint_chain(ids);
            }
        }
    }

    /// 所有 pane 的历史加起来超了 `terminal.scrollback_total_mib`：没人看的先让出来（`budget_plan`）。
    fn enforce_history_budget(&mut self) {
        let budget = self.config.scrollback_total_mib.saturating_mul(1024 * 1024);
        let panes: Vec<(String, usize, bool)> = self
            .panes
            .iter()
            .filter_map(|(id, rt)| {
                let st = term_core::TermEngine::scrollback(&rt.term.as_ref()?.term);
                Some((id.clone(), st.bytes, !rt.screen.subs.is_empty()))
            })
            .collect();
        for (id, target) in budget_plan(&panes, budget) {
            if let Some(term) = self.panes.get_mut(&id).and_then(|rt| rt.term.as_mut()) {
                log::info!("pane {id}: history trimmed to {target} bytes (total over budget)");
                term.term.trim_scrollback(target);
            }
        }
    }

    /// 一个一个地存：daemon 线程上只拷一份终端（快），生成、写盘在后台线程；写完再排下一个——
    /// 同时只有一份拷贝在内存里，也不和停下时的那次抢。
    fn checkpoint_chain(&mut self, mut ids: Vec<String>) {
        let Some(id) = ids.pop() else {
            return;
        };
        let job = self.checkpoint(&id, false);
        let tx = self.tx.clone();
        let rest = move || {
            if !ids.is_empty() {
                let rest: Cont = Box::new(move |d: &mut Daemon| d.checkpoint_chain(ids));
                let _ = tx.send(ToDaemon::Continue(rest));
            }
        };
        match job {
            Some(job) => {
                let lock = self.ck_lock.clone();
                std::thread::spawn(move || {
                    {
                        let _held = lock.lock().expect("checkpoint lock");
                        job();
                    }
                    rest();
                });
            }
            None => rest(),
        }
    }

    /// 这个 pane 的检查点要存的话：拷一份终端，返回生成、写盘的那一步（调用方决定在哪个线程跑）。
    /// 不用存（见 `checkpoint_all`）、没连着、正在关：None。
    fn checkpoint(&mut self, id: &str, any: bool) -> Option<Box<dyn FnOnce() + Send>> {
        let data = self.paths.data_dir.clone();
        let title = self
            .state
            .pane(id)
            .map(|p| p.title.clone())
            .unwrap_or_default();
        let rt = self.panes.get_mut(id)?;
        let term = rt
            .term
            .as_ref()
            .filter(|_| rt.io.is_some() && !rt.closing)?;
        let new = rt.next_offset.saturating_sub(rt.ck_offset);
        if new == 0 || !any && new < CHECKPOINT_BYTES {
            return None;
        }
        rt.ck_offset = rt.next_offset;
        // 标题、目录不在终端里（daemon 记着）：写成程序会发的那种序列放在最前面，恢复时照常处理。
        // （不能放在后面：检查点的末尾可能是一段没走完的序列。）
        let mut bytes = Vec::new();
        let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
        if !title.is_empty() {
            bytes.extend_from_slice(format!("\x1b]2;{}\x1b\\", clean(&title)).as_bytes());
        }
        if rt.cwd.starts_with('/') {
            let path = term_core::attach::percent_encode(&rt.cwd);
            bytes.extend_from_slice(format!("\x1b]7;file://localhost{path}\x1b\\").as_bytes());
        }
        let (cols, rows) = term_core::TermEngine::size(&term.term);
        let ck = crate::checkpoint::Checkpoint {
            offset: rt.next_offset,
            cols,
            rows,
            bookmarks: term_core::attach::checkpoint_bookmarks(&term.term),
            bytes,
        };
        let snapshot = term.term.clone();
        let (id, took) = (id.to_string(), self.run_stats.checkpoint.clone());
        Some(Box::new(move || {
            let started = Instant::now();
            crate::checkpoint::save_logged(&data, &id, &ck, &mut |w| {
                term_core::attach::checkpoint_write(&snapshot, w)
            });
            took.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        }))
    }

    /// 恢复出来的 pane：把接回会话的那一行送进去（只送一次）。
    fn type_now(&mut self, id: &str) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.io.is_none() {
            return;
        }
        if let (Some(line), Some(io)) = (rt.type_line.take(), &rt.io) {
            // 从这时起，提示符再出来才说明 Codex 退出了。
            rt.codex_live = line.starts_with("codex ");
            io.write(format!("{line}\r").into_bytes());
        }
    }

    /// 界面上关掉一个 pane：留一阵，期间可以恢复。返回留多少秒；0 = 没什么可留的，已经在结束了。
    pub(crate) fn close_with_undo(&mut self, id: &str) -> u32 {
        self.read_config();
        let secs = self.config.undo_close_secs;
        let alive = self.state.pane(id).is_some_and(|r| r.alive);
        let running = self
            .panes
            .get(id)
            .is_some_and(|rt| alive && rt.io.is_some() && !rt.closing);
        // worktree 的「准备」pane：关掉它就是不要接着准备了。
        if secs == 0 || !running || self.is_setup_pane(id) {
            self.close_pane_now(id, DEFAULT_GRACE);
            return 0;
        }
        if let Some(conn) = self.panes.get(id).and_then(|rt| rt.attach) {
            self.end_attach(conn, Some(DetachReason::PaneExited));
        }
        if let Some(rt) = self.panes.get_mut(id) {
            rt.screen.subs.clear();
        }
        let until = now_ms() + u64::from(secs) * 1000;
        let Some((mut rec, change)) = self.state.close(id, until) else {
            return 0;
        };
        self.commit(Some(change));
        rec.size_owner = None;
        self.forget_attention(id);
        self.keep_closed(rec, Duration::from_secs(u64::from(secs)));
        secs
    }

    /// 记下一个关掉的 pane，到时候结束它。留得太多就先结束最早关的。
    fn keep_closed(&mut self, rec: PaneRec, left: Duration) {
        self.next_closed += 1;
        let (id, seq) = (rec.id.clone(), self.next_closed);
        self.closed.insert(id.clone(), Closed { rec, seq });
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(left).await;
            let _ = tx.send(ToDaemon::CloseExpire { id, seq });
        });
        let waiting = |d: &Daemon| {
            let mut ids: Vec<(u64, String)> = d
                .closed
                .iter()
                .filter(|(id, _)| d.panes.get(*id).is_some_and(|rt| !rt.closing))
                .map(|(id, c)| (c.seq, id.clone()))
                .collect();
            ids.sort();
            ids
        };
        let ids = waiting(self);
        for (_, id) in ids.iter().take(ids.len().saturating_sub(MAX_CLOSED)) {
            self.close_pane_now(id, DEFAULT_GRACE);
        }
    }

    /// 恢复一个关掉的 pane；`which` 空 = 最近关的。返回它的 id。
    fn undo_close(&mut self, which: &str) -> Result<String, (Reason, String)> {
        let none = || (Reason::NotFound, tr!("没有可以恢复的 pane").to_string());
        let mut ids: Vec<(u64, String)> = self
            .closed
            .iter()
            .filter(|(id, _)| which.is_empty() || id.starts_with(which))
            // 已经在结束的救不回来了。
            .filter(|(id, _)| self.panes.get(*id).is_some_and(|rt| !rt.closing))
            .map(|(id, c)| (c.seq, id.clone()))
            .collect();
        ids.sort();
        if !which.is_empty() && ids.len() > 1 {
            let all: Vec<String> = ids.into_iter().map(|i| i.1).collect();
            return Err((
                Reason::Invalid,
                tr!("不止一个：{v}", v = all.join(tr!("、"))),
            ));
        }
        let (_, id) = ids.pop().ok_or_else(none)?;
        let mut rec = self.closed.remove(&id).ok_or_else(none)?.rec;
        if let Some(rt) = self.panes.get(&id) {
            rec.now_in = rt.cwd.clone();
        }
        let change = self.state.upsert(rec);
        self.commit(change);
        Ok(id)
    }

    /// 启动时恢复已有的 pane（在开始服务之前调用）。
    pub(crate) fn restore(&mut self, records: Vec<crate::state::DurablePane>) {
        self.load_tasks();
        let tx = self.tx.clone();
        let mut next = self.next_generation;
        let mut sink = |id: &str| -> crate::recover::Sink {
            next += 1;
            let generation = next;
            let tx = tx.clone();
            let id = id.to_string();
            (
                generation,
                Box::new(move |ev| {
                    let _ = tx.send(ToDaemon::Pane {
                        id: id.clone(),
                        generation,
                        ev,
                    });
                }),
            )
        };
        // 检查点（规格 J）：有的话只要它之后的字节。
        let mut checkpoints: HashMap<String, crate::checkpoint::Checkpoint> = records
            .iter()
            .filter_map(|r| {
                Some((
                    r.id.clone(),
                    crate::checkpoint::load(&self.paths.data_dir, &r.id)?,
                ))
            })
            .collect();
        let resume = |id: &str| checkpoints.get(id).map_or(RESUME_OLDEST, |c| c.offset);
        let recovered = crate::recover::recover(&self.paths, records, &mut sink, &resume);
        let ids: std::collections::HashSet<String> =
            recovered.iter().map(|r| r.rec.id.clone()).collect();
        crate::checkpoint::retain(&self.paths.data_dir, |id| ids.contains(id));
        self.extras = self.store.extras().unwrap_or_else(|e| {
            log::error!("load: {e}");
            Default::default()
        });
        // 工作区要在恢复 pane 之前读回来：恢复的 pane 已经在树里，不会再新开标签。
        match self.store.workspaces() {
            Ok(blob) => self.state.load_workspaces(&blob),
            Err(e) => log::warn!("workspaces: {e}"),
        }
        self.auto_resume = std::fs::read_to_string(self.paths.data_dir.join(AUTO_RESUME))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        self.next_generation = next;
        for r in recovered {
            let id = r.rec.id.clone();
            let mut resume = None;
            let (io, term, root_pid) = match r.live {
                Some((info, io)) => {
                    let ck = checkpoints.remove(&id);
                    let term = ck
                        .as_ref()
                        .and_then(|c| PaneTerm::from_checkpoint(&info, self.scrollback(), c));
                    if term.is_some() {
                        resume = ck.map(|c| (c, (info.cols, info.rows)));
                    } else if ck.is_some() {
                        log::info!(
                            "pane {id}: checkpoint is older than the holder's buffer; replaying the buffer"
                        );
                    }
                    let term =
                        term.unwrap_or_else(|| PaneTerm::new_resumed(&info, self.scrollback()));
                    (Some(io), Some(term), Some(info.root_pid))
                }
                None => (None, None, None),
            };
            if r.adopted {
                log::info!("pane {id}: adopted an unrecorded holder");
            }
            // 上一个 daemon 正在让它休眠：接着停完。
            let resting = self.extras.get(&id).is_some_and(|e| e.resting);
            if let Some(io) = io.as_ref().filter(|_| resting) {
                io.kill(DEFAULT_GRACE);
            }
            // 没连上的，连上了再停、确认没了就算睡着（`on_reconnected`）。
            let sleeping = resting;
            self.panes.insert(
                id,
                PaneRt {
                    io,
                    term,
                    generation: r.generation,
                    closing: false,
                    connecting: false,
                    retries: 0,
                    pending: Vec::new(),
                    next_offset: 0,
                    clipboard: ClipboardQuota::default(),
                    cwd: String::new(),
                    cwd_sent: None,
                    prompted: false,
                    type_line: None,
                    codex_live: false,
                    named_from: None,
                    naming: false,
                    busy: true,
                    attach: None,
                    lagging: false,
                    screen: ScreenRt::default(),
                    agent: crate::agent::AgentState::new(),
                    root_pid,
                    status_sent: None,
                    status_pending: false,
                    respawn: None,
                    ck_offset: 0,
                    sleeping,
                    wake: false,
                    woken: false,
                    agent_at: None,
                    teams: false,
                    screen_seen: None,
                    screen_guess: Default::default(),
                },
            );
            self.ports_watch();
            if r.closed_until_ms == 0 {
                let (id, alive) = (r.rec.id.clone(), r.rec.alive);
                let mut rec = r.rec;
                if let Some(e) = self.extras.get(&id) {
                    rec.now_in = e.dir.clone();
                    rec.name = e.title.clone();
                    if valid_session(&e.session) {
                        rec.resume = e.agent.clone();
                    }
                }
                let change = self.state.upsert(rec);
                self.commit(change);
                if let Some((ck, size)) = resume {
                    self.feed_checkpoint(&id, ck, size);
                }
                // 没连上的：可能只是一时没有回音。
                if !alive {
                    self.reconnect(&id);
                }
                continue;
            }
            // 关掉了、daemon 没来得及结束它就没了：没到期的接着等，过期的现在结束。时钟可能被调过：最多等配置里的上限。
            let left = Duration::from_millis(r.closed_until_ms.saturating_sub(now_ms()))
                .min(Duration::from_secs(3600));
            let id = r.rec.id.clone();
            let connected = self.panes.get(&id).is_some_and(|rt| rt.io.is_some());
            let mut rec = r.rec;
            if let Some(e) = self.extras.get(&id) {
                rec.name = e.title.clone();
            }
            self.keep_closed(rec, left);
            if let Some((ck, size)) = resume {
                self.feed_checkpoint(&id, ck, size);
            }
            if left.is_zero() {
                self.close_pane_now(&id, DEFAULT_GRACE);
            } else if !connected {
                self.reconnect(&id);
            }
        }
        // 树里已经不在的 pane（上次关掉的、过期的）拿掉。
        let change = self.state.prune_workspaces();
        self.commit(change);
    }

    pub(crate) fn send(&self, conn: u64, f: Frame) {
        if let Some(out) = self.conns.get(&conn)
            && let Err(TrySendError::Full(_)) = out.try_send(f)
        {
            self.slow.borrow_mut().push(conn);
        }
    }

    /// 是某个 pane 的 attach 端（不需要状态补丁）。
    fn is_attacher(&self, conn: u64) -> bool {
        self.panes.values().any(|rt| rt.attach == Some(conn))
    }

    /// 断开队列排满的连接。
    fn drop_slow(&mut self) {
        let slow = std::mem::take(&mut *self.slow.borrow_mut());
        for conn in slow {
            if self.conns.remove(&conn).is_some() {
                log::warn!("conn {conn}: client too slow, disconnected");
                if let Some(wire) = self.wires.get(&conn) {
                    wire.writer.abort();
                }
                self.forget_conn(conn);
            }
        }
    }

    pub(crate) fn commit(&mut self, change: Option<Change>) {
        let Some(change) = change else {
            return;
        };
        if let Err(e) = self.store.apply(&change.persist) {
            log::error!("persist: {e}");
        }
        if let Some(blob) = self.state.take_workspaces_blob()
            && let Err(e) = self.store.save_workspaces(&blob)
        {
            log::error!("persist workspaces: {e}");
        }
        let targets: Vec<u64> = self
            .conns
            .keys()
            .copied()
            .filter(|c| !self.is_attacher(*c))
            .collect();
        for conn in targets {
            self.send(conn, Frame::StatePatch(change.patch.clone()));
        }
    }

    pub(crate) fn update(&mut self, id: &str, f: impl FnOnce(&mut PaneRec)) {
        // 关掉了、还能恢复的：改留着的那份，不告诉谁。
        if let Some(c) = self.closed.get_mut(id) {
            f(&mut c.rec);
            return;
        }
        if let Some(rec) = self.state.pane(id) {
            let mut rec = rec.clone();
            f(&mut rec);
            let change = self.state.upsert(rec);
            self.commit(change);
        }
    }

    /// pane 的归属变了（S3c）。
    pub(crate) fn update_pane_worktree(&mut self, id: &str, worktree: String) {
        self.update(id, |r| r.worktree = worktree);
    }

    /// 关掉一个 pane：结束它的进程树（`grace` 之后强杀），确认没了再移除记录。
    /// 只有知道进程已经退出时才直接移除：连接断着不等于进程没了，那样会留下没有人看得见的进程。
    pub(crate) fn close_pane_now(&mut self, id: &str, grace: Duration) {
        // 等着换进程的被关掉了：不换了。
        if let Some((conn, cmd_id, _)) = self.panes.get_mut(id).and_then(|rt| rt.respawn.take()) {
            let msg = "pane was closed";
            self.send(
                conn,
                rejected(cmd_id, Reason::NotFound, msg, self.state.epoch()),
            );
        }
        // Chat pane：直接收掉（结束 agent）。
        if self.chats.contains_key(id) {
            return self.remove(id);
        }
        let closed = self.closed.get(id).map(|c| &c.rec);
        let rec = self.state.pane(id).or(closed);
        let exited = rec.is_none_or(|r| r.exit_code.is_some());
        let Some(rt) = self.panes.get_mut(id).filter(|_| !exited) else {
            return self.remove(id);
        };
        rt.closing = true;
        match &rt.io {
            Some(io) => io.kill(grace),
            // 正在连：连上了再结束（`on_spawned`、`on_reconnected`）。
            None if rt.connecting => {}
            None => self.reconnect(id),
        }
    }

    /// 重新连上一个 pane 的持有进程，结果到 `on_reconnected`。新的代次让旧连接迟到的事件被丢弃。
    fn reconnect(&mut self, id: &str) {
        // Chat pane 没有持有进程可接。
        if self.chats.contains_key(id) {
            return;
        }
        self.next_generation += 1;
        let generation = self.next_generation;
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        (rt.io, rt.generation, rt.connecting) = (None, generation, true);
        let resume = match &rt.term {
            Some(_) => rt.next_offset,
            None => RESUME_OLDEST,
        };
        let sink = self.sink(id, generation);
        let socket = self.paths.holder_socket(id).map_err(|e| e.to_string());
        let tx = self.tx.clone();
        let id = id.to_string();
        tokio::task::spawn_blocking(move || {
            let (result, gone) = match socket {
                Ok(s) if PaneIo::holder_gone(&s) => (Err("no such holder".into()), true),
                Ok(s) => {
                    let result = PaneIo::connect(&s, resume, RECONNECT_TIMEOUT, sink);
                    let gone = result.is_err() && PaneIo::holder_gone(&s);
                    (result, gone)
                }
                Err(e) => (Err(e), true),
            };
            let _ = tx.send(ToDaemon::Reconnected {
                id,
                generation,
                result,
                gone,
            });
        });
    }

    fn remove(&mut self, id: &str) {
        self.panes.remove(id);
        // 是哪个 Chat 开的终端：等它退出的别一直等。
        self.acp_pane_exited(id, -1);
        self.chat_closed(id);
        self.browser.close_tab(id);
        self.tasks_pane_gone(id);
        crate::checkpoint::remove(&self.paths.data_dir, id);
        if self.closed.remove(id).is_some()
            && let Err(e) = self
                .store
                .apply(&crate::state::Persist::Delete(id.to_string()))
        {
            log::error!("persist: {e}");
        }
        let change = self.state.remove(id);
        self.commit(change);
        self.forget_attention(id);
        self.git_job(crate::gitwork::GitJob::Forget {
            pane: id.to_string(),
        });
    }

    /// 这个 pane 不在了：收件箱的条目、挂着的 Feed 请求、排着队的发送都收掉。
    fn forget_attention(&mut self, id: &str) {
        let gone = self.inbox.remove_pane(id);
        self.inbox_commit(gone);
        let feeds = self.feeds.take_pane(id);
        self.feed_close(feeds, "withdrawn");
        self.pending_sends.remove(id);
    }

    /// 回答方在发出请求的 pane 里，或在一个正接着 agent 的 pane 里：拒绝（理由）。
    fn answer_refused(&self, conn: u64, id: u64) -> Option<String> {
        let target = self.feeds.get(id)?.pane.clone();
        // 与批准仓库命令同一个判断：查不到的、没有终端又不是窗口的（脱离 pane 的 agent）不许回答。
        let app = matches!(
            self.conn_kinds.get(&conn),
            Some(ClientKind::App | ClientKind::Approver)
        );
        let without_tty = std::env::var_os("BERTH_APPROVE_WITHOUT_TTY").is_some();
        let from = match crate::worktrees::answer_gate(app, &self.caller(conn), without_tty) {
            Err(why) => return Some(why),
            Ok(None) => return None,
            Ok(Some(p)) => p,
        };
        let now = Instant::now();
        // Chat 的 agent 开的终端：也不能替这个 Chat 回答（agent 先拿到一次允许，再从它开的终端里批自己）。
        if self.chat_made(&target, &from) {
            return Some(tr!("不能在这个 Chat 开的终端里回答它的请求").into());
        }
        if from == target {
            return Some(tr!("不能在发出请求的 pane 里回答它").into());
        }
        // 浏览器操作：发请求的那个 pane（`--pane` 指的是别的 pane 时）也不能自己批准。
        if self
            .browser_waiting
            .get(&id)
            .is_some_and(|w| w.from.as_deref() == Some(from.as_str()))
        {
            return Some(tr!("不能在发出请求的 pane 里批准它").into());
        }
        if self.panes.get(&from).is_some_and(|rt| rt.agent.hooked(now)) {
            return Some(tr!("不能在正运行 agent 的 pane 里回答 Feed 请求").into());
        }
        None
    }

    /// 有窗口或一直连着的 CLI（`berth inbox --follow`）在线。
    fn online(&self) -> bool {
        self.conn_kinds
            .values()
            .any(|k| matches!(k, ClientKind::App | ClientKind::Follow))
    }

    /// 用户正看着这个 pane：某个窗口报告的焦点是它，或它正被 attach。
    pub(crate) fn watched(&self, pane: &str) -> bool {
        self.focus.values().any(|p| p == pane)
            || self.panes.get(pane).is_some_and(|rt| rt.attach.is_some())
    }

    /// 回答一个 Feed 请求（窗口、命令行、远程控制网页共用；调用方先查过谁能答）。返回它的 pane。
    pub(crate) fn answer_feed(&mut self, a: &AnswerFeed) -> Result<String, (Reason, String)> {
        match self.feeds.take(a.id) {
            Some(p) if p.parsed.event == crate::acp::ELICIT_EVENT => {
                let decision =
                    FeedDecision::try_from(a.decision).unwrap_or(FeedDecision::Unspecified);
                let (pane, id) = (p.pane.clone(), p.id);
                self.feed_close_quiet(vec![p], "answered");
                self.acp_elicited(&pane, id, Some(decision), &a.answers);
                Ok(pane)
            }
            Some(p) if p.parsed.event == crate::acp::FEED_EVENT => {
                let decision =
                    FeedDecision::try_from(a.decision).unwrap_or(FeedDecision::Unspecified);
                let (pane, id) = (p.pane.clone(), p.id);
                self.feed_close_quiet(vec![p], "answered");
                self.acp_answered(&pane, id, Some(decision));
                Ok(pane)
            }
            Some(p) if p.parsed.event == crate::browser::FEED_EVENT => {
                let decision =
                    FeedDecision::try_from(a.decision).unwrap_or(FeedDecision::Unspecified);
                let allowed = matches!(decision, FeedDecision::Allow | FeedDecision::AllowAlways);
                let pane = p.pane.clone();
                let id = p.id;
                self.feed_close_quiet(vec![p], if allowed { "allow" } else { "deny" });
                self.browser_answered(id, allowed);
                Ok(pane)
            }
            Some(p) => {
                let decision =
                    FeedDecision::try_from(a.decision).unwrap_or(FeedDecision::Unspecified);
                let output = crate::feed::output(&p.parsed, decision, &a.answers, &a.message);
                let word = match decision {
                    FeedDecision::Allow => "allow",
                    FeedDecision::AllowAlways => "always",
                    _ => "deny",
                };
                let pane = p.pane.clone();
                self.ack_with(p.conn, p.cmd_id, String::new(), output);
                let answered = AgentInput::Answered {
                    tool: p.parsed.tool_name.clone(),
                    input: p.parsed.tool_input.clone(),
                };
                self.agent_signal(&pane, answered);
                self.feed_close_quiet(vec![p], word);
                // 回答了就是看过了。
                let changes = self.inbox.mark_pane(&pane, true);
                self.inbox_commit(changes);
                Ok(pane)
            }
            None => Err((
                Reason::NotFound,
                tr!("Feed 请求 {id} 已经回答过或已撤回", id = a.id),
            )),
        }
    }

    /// 关掉挂起的请求：挂着的 hook 连接还在就回「无决定」，再收起卡片。
    fn feed_close(&mut self, pendings: Vec<crate::feed::Pending>, word: &str) {
        let mut browser = Vec::new();
        let mut chat = Vec::new();
        let mut elicits = Vec::new();
        for p in &pendings {
            if p.parsed.event == crate::browser::FEED_EVENT {
                browser.push(p.id);
            } else if p.parsed.event == crate::acp::ELICIT_EVENT {
                elicits.push((p.pane.clone(), p.id));
            } else if p.parsed.event == crate::acp::FEED_EVENT {
                chat.push((p.pane.clone(), p.id));
            } else if self.conns.contains_key(&p.conn) {
                self.ack_with(p.conn, p.cmd_id, String::new(), String::new());
            }
        }
        self.feed_close_quiet(pendings, word);
        // 浏览器操作等的批准：没人答、撤回了，就是没批准。
        for id in browser {
            self.browser_answered(id, false);
        }
        for (pane, id) in chat {
            self.acp_answered(&pane, id, None);
        }
        for (pane, id) in elicits {
            self.acp_elicited(&pane, id, None, &[]);
        }
    }

    /// 浏览器操作要用户批准（P4 L）：开一个 Feed 请求（窗口里是卡片，终端里 `berth feed answer`），返回编号。
    pub(crate) fn browser_feed(
        &mut self,
        conn: u64,
        req_id: u64,
        pane: &str,
        summary: String,
    ) -> u64 {
        let parsed = crate::feed::Parsed {
            event: crate::browser::FEED_EVENT.into(),
            kind: FeedKind::Permission,
            tool: tr!("浏览器").into(),
            tool_name: crate::browser::FEED_EVENT.into(),
            summary,
            questions: Vec::new(),
            tool_input: serde_json::Value::Null,
            suggestion: None,
        };
        let deadline = now_unix_ms() + u64::try_from(self.feed_timeout.as_millis()).unwrap_or(0);
        let request = self
            .feeds
            .open(conn, req_id, pane, "berth", parsed, deadline);
        self.feed_log(&request, "open");
        let id = request.id;
        let change = self.state.feed(vec![request], Vec::new());
        self.commit(change);
        let tx = self.tx.clone();
        let after = self.feed_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(ToDaemon::FeedExpire { id });
        });
        id
    }

    /// 收起卡片并记日志（不回复挂起的连接）。
    pub(crate) fn feed_close_quiet(&mut self, pendings: Vec<crate::feed::Pending>, word: &str) {
        if pendings.is_empty() {
            return;
        }
        for p in &pendings {
            self.feed_log(&p.request, word);
        }
        let ids = pendings.iter().map(|p| p.id).collect();
        let change = self.state.feed(Vec::new(), ids);
        self.commit(change);
    }

    /// `data_dir/feed.log`（0600）：只记摘要。
    fn feed_log(&self, r: &FeedRequest, word: &str) {
        use std::io::Write;
        let kind = match FeedKind::try_from(r.kind).unwrap_or(FeedKind::Unspecified) {
            FeedKind::Permission => "permission",
            FeedKind::Plan => "plan",
            FeedKind::Question => "question",
            FeedKind::Unspecified => "unknown",
        };
        let summary: String = r.summary.chars().take(80).collect();
        let line = format!(
            "{} {} {} {kind} {word} {summary}\n",
            now_unix_ms(),
            r.pane,
            r.agent
        );
        let path = self.paths.data_dir.join("feed.log");
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut f) = opts.open(&path) {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// 收件箱的变化写进状态补丁。
    fn inbox_commit(&mut self, changes: Vec<crate::inbox::Change>) {
        let change = self.state.attention(changes);
        self.commit(change);
    }

    /// 收件箱存盘的位置（只在 daemon 正常停下到下一个 daemon 启动之间存在）。
    fn inbox_file(&self) -> PathBuf {
        self.paths.data_dir.join("inbox.pb")
    }

    /// 正常停下时存下收件箱（先写临时文件再改名）。
    fn save_inbox(&self) {
        let file = self.inbox_file();
        let tmp = file.with_extension("pb.tmp");
        // 通知原文也在里面：和数据库一样只给自己读（0600）。
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let wrote = opts
            .open(&tmp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &self.inbox.saved()))
            .and_then(|()| std::fs::rename(&tmp, &file));
        if let Err(e) = wrote {
            log::warn!("{}: {e}", file.display());
        }
    }

    /// 启动时读回上一个 daemon 存的收件箱（读完就删；已经没了的 pane 的条目不要）。
    pub(crate) fn restore_inbox(&mut self) {
        let file = self.inbox_file();
        let Ok(bytes) = std::fs::read(&file) else {
            return;
        };
        let _ = std::fs::remove_file(&file);
        let state = &self.state;
        let changes = self
            .inbox
            .restore(&bytes, |pane| state.pane(pane).is_some());
        if !changes.is_empty() {
            self.inbox_commit(changes);
        }
    }

    pub(crate) fn inbox_push(&mut self, item: crate::inbox::NewItem) {
        let changes = self.inbox.push(item, Instant::now(), now_unix_ms());
        // `push` 产生的 Upsert 只有新建的那一条：按规则决定要不要通知（规格 5.7）。
        let added = changes.iter().find_map(|c| match c {
            crate::inbox::Change::Upsert(it) => Some(it.clone()),
            crate::inbox::Change::Remove(_) => None,
        });
        let notices: Vec<NotifyEvent> = changes
            .iter()
            .filter_map(|c| match c {
                crate::inbox::Change::Upsert(it) => crate::inbox::notice_for(it),
                crate::inbox::Change::Remove(_) => None,
            })
            .collect();
        self.inbox_commit(changes);
        for n in notices {
            let change = self.state.notify(n);
            self.commit(Some(change));
        }
        if let Some(it) = added {
            self.notify_later(&it);
        }
    }

    pub(crate) fn reply_test(&self, conn: u64, cmd_id: u64, result: Result<(), String>) {
        match result {
            Ok(()) => self.ack(conn, cmd_id, String::new()),
            Err(e) => {
                let f = rejected(cmd_id, Reason::Internal, e, self.state.epoch());
                self.send(conn, f);
            }
        }
    }

    /// pane 的命令名（`app` 为空时收件箱标题用）。
    /// pane 里的 agent 叫什么；没有为空。
    pub(crate) fn agent_name(&self, id: &str) -> String {
        let rt = self.panes.get(id);
        rt.map(|rt| rt.agent.name().to_string()).unwrap_or_default()
    }

    pub(crate) fn command_name(&self, id: &str) -> String {
        self.state
            .pane(id)
            .and_then(|r| r.argv.first())
            .map(|a| a.rsplit(['/', '\\']).next().unwrap_or(a).to_string())
            .unwrap_or_default()
    }

    /// 终端输出里的通知（OSC 9 / 777 / 99）：已接 hook 的 agent 的不收（规格 5.5）。
    fn terminal_notification(&mut self, id: &str, title: String, body: String) {
        let Some(rt) = self.panes.get(id) else {
            return;
        };
        if rt.agent.hooked(Instant::now()) || self.closed.contains_key(id) {
            return;
        }
        let turn = rt.agent.status().turn;
        self.inbox_push(crate::inbox::NewItem {
            pane: id.to_string(),
            kind: AttentionKind::Notification,
            title,
            body,
            origin: AttentionOrigin::TerminalOutput,
            turn,
        });
    }

    fn handle(&mut self, msg: ToDaemon) -> Flow {
        match msg {
            ToDaemon::Connect {
                conn,
                hello,
                out,
                wire,
                peer_pid,
            } => {
                if let Some(pid) = peer_pid {
                    self.peer_pids.insert(conn, pid);
                }
                self.conn_kinds.insert(
                    conn,
                    ClientKind::try_from(hello.client_kind).unwrap_or(ClientKind::Unknown),
                );
                self.wires.insert(conn, wire);
                self.on_hello(conn, hello, out)
            }
            ToDaemon::Frame { conn, frame } => return self.on_frame(conn, frame),
            ToDaemon::Disconnect { conn } => {
                self.conns.remove(&conn);
                self.forget_conn(conn);
            }
            ToDaemon::Tick { pane } => self.on_tick(&pane),
            ToDaemon::FeedExpire { id } => {
                if let Some(p) = self.feeds.take(id) {
                    self.feed_close(vec![p], "timeout");
                }
            }
            ToDaemon::Continue(f) => f(self),
            ToDaemon::GitDone { token } => self.hook_release(token, false),
            ToDaemon::GitWait { token } => self.hook_release(token, true),
            ToDaemon::GitReply { conn, req_id, resp } => self.send(
                conn,
                Frame::Response(Response {
                    req_id,
                    resp: Some(resp),
                }),
            ),
            ToDaemon::ReviewDone {
                conn,
                req_id,
                pane,
                dir,
                explicit_dir,
                result,
                intent,
            } => self.review_done(conn, req_id, pane, dir, explicit_dir, result, intent),
            ToDaemon::SendExpire { pane, seq } => {
                if self.pending_sends.get(&pane).is_some_and(|p| p.seq == seq) {
                    self.pending_sends.remove(&pane);
                }
            }
            ToDaemon::GitMaintain => {
                let data = self.paths.data_dir.clone();
                std::thread::spawn(move || crate::attached::purge(&data, SystemTime::now()));
                let alive: Vec<String> = self.panes.keys().cloned().collect();
                self.git_job(crate::gitwork::GitJob::Maintain {
                    alive,
                    now_ms: now_unix_ms(),
                });
            }
            ToDaemon::Pane { id, generation, ev } => self.on_pane(&id, generation, ev),
            ToDaemon::CloseExpire { id, seq } => {
                if self.closed.get(&id).is_some_and(|c| c.seq == seq) {
                    self.close_pane_now(&id, DEFAULT_GRACE);
                }
            }
            ToDaemon::NewPane { conn, cmd_id, np } => {
                let _ = self.new_pane(conn, cmd_id, np);
            }
            ToDaemon::HolderStarted { id } => {
                if let Some(rec) = self.pending_recs.get(&id).cloned() {
                    let replaces = rec.replaces.clone();
                    let change = self.state.upsert(rec);
                    self.commit(change);
                    self.replaced(&replaces, &id);
                }
            }
            ToDaemon::Reconnected {
                id,
                generation,
                result,
                gone,
            } => self.on_reconnected(&id, generation, result, gone),
            ToDaemon::Reconnect { id, generation } => {
                if self
                    .panes
                    .get(&id)
                    .is_some_and(|rt| rt.generation == generation)
                {
                    self.reconnect(&id);
                }
            }
            ToDaemon::Spawned {
                conn,
                cmd_id,
                id,
                generation,
                result,
            } => {
                self.on_spawned(conn, cmd_id, &id, generation, result);
                // 早到的 hook 再认一遍：还有别的 pane 在拉起、仍认不出来的会重新存下。
                for (conn, cmd_id, h) in std::mem::take(&mut self.early_hooks) {
                    self.handle_hook(conn, cmd_id, &h);
                }
            }
        }
        Flow::Continue
    }

    fn on_hello(&mut self, conn: u64, hello: Hello, out: Sender<Frame>) {
        if let Err(msg) = check_version(&hello) {
            let _ = out.try_send(Frame::HelloAck(HelloAck {
                rejected: msg,
                ..Default::default()
            }));
            return; // 丢弃 out：写完这一帧后连接关闭
        }
        let _ = out.try_send(Frame::HelloAck(HelloAck {
            instance: self.state.instance().to_string(),
            epoch: self.state.epoch(),
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            proto_minor: PROTO_MINOR,
            rejected: String::new(),
            warnings: self.warnings.clone(),
        }));
        match self.state.catch_up(hello.resume.as_ref()) {
            CatchUp::Snapshot(mut s) => {
                for p in &mut s.panes {
                    p.out_seq = self.panes.get(&p.id).map_or(0, |rt| rt.screen.out_seq);
                }
                let _ = out.try_send(Frame::Snapshot(s));
            }
            CatchUp::Patches(ps) => {
                for p in ps {
                    let _ = out.try_send(Frame::StatePatch(p));
                }
            }
        }
        self.conns.insert(conn, out);
    }

    pub(crate) fn find(&self, pane: &str) -> Result<String, (Reason, String)> {
        self.state.find(pane).map_err(|e| match e {
            FindError::NotFound => (Reason::NotFound, format!("no pane {pane:?}")),
            FindError::Ambiguous(ids) => (
                Reason::Invalid,
                format!("{pane:?} matches several panes: {}", ids.join(", ")),
            ),
        })
    }

    pub(crate) fn ack(&self, conn: u64, cmd_id: u64, pane: String) {
        self.ack_with(conn, cmd_id, pane, String::new());
    }

    fn ack_with(&self, conn: u64, cmd_id: u64, pane: String, output: String) {
        self.send(
            conn,
            Frame::CommandReply(CommandReply {
                reply: Some(command_reply::Reply::Ack(Ack {
                    cmd_id,
                    epoch: self.state.epoch(),
                    pane,
                    output,
                    undo_secs: 0,
                })),
            }),
        );
    }

    /// 处理一个 hook 并回复；挂起的（见 `on_hook`）以后再回复。
    fn handle_hook(&mut self, conn: u64, cmd_id: u64, h: &Hook) {
        if let Some(output) = self.on_hook(conn, cmd_id, h) {
            self.ack_with(conn, cmd_id, String::new(), output);
        }
    }

    /// hook 事件：按连接的对端 pid 沿父进程链找到 pane；找不到就什么都不做（不是 pane 里的
    /// agent 调的）。返回要写到 hook stdout 的内容。
    /// 返回 None：Feed 请求挂起，回答、超时或撤回时再回复（S2b）；或者 pane 还在拉起，先存着。
    fn on_hook(&mut self, conn: u64, cmd_id: u64, h: &Hook) -> Option<String> {
        let Some(&pid) = self.peer_pids.get(&conn) else {
            return Some(String::new());
        };
        let roots: HashMap<u32, String> = self
            .panes
            .iter()
            .filter_map(|(id, rt)| rt.root_pid.map(|p| (p, id.clone())))
            .collect();
        let Some(id) = crate::procs::owner_pane(pid, &roots, crate::procs::parent_pid).cloned()
        else {
            // 有 pane 正在拉起：可能就是它的程序调的，等 `Spawned` 到了再认。存的个数有上限。
            if !self.pending_recs.is_empty() && self.early_hooks.len() < MAX_EARLY_HOOKS {
                self.early_hooks.push((conn, cmd_id, h.clone()));
                return None;
            }
            log::debug!("hook {} from pid {pid}: not in any pane", h.event);
            return Some(String::new());
        };
        self.idle_since.remove(&id);
        let leader = crate::procs::agent_leader(pid);
        if let Some(rt) = self.panes.get_mut(&id) {
            rt.agent_at = leader;
            rt.teams = h.teams;
        }
        // agent 往下走了（用户在它自己的界面里答了、一轮结束、新的提问）：这个 pane 挂着的卡片收起。
        // 并行的工具：PostToolUse 只收起同一次调用的卡片（审查 I5）。
        if h.event == "PostToolUse" {
            let gone = self.feeds.take_matching(&id, &h.payload);
            self.feed_close(gone, "withdrawn");
        } else if matches!(
            h.event.as_str(),
            "Stop" | "StopFailure" | "UserPromptSubmit" | "SessionEnd"
        ) {
            let gone = self.feeds.take_pane_hooks(&id);
            self.feed_close(gone, "withdrawn");
        }
        self.agent_signal(
            &id,
            AgentInput::Hook {
                agent: h.agent.clone(),
                event: h.event.clone(),
                payload: h.payload.clone(),
            },
        );
        self.note_session(&id, h);
        if h.wait && h.agent == "claude" {
            // 关掉的 pane：没有人会在卡片上答，交还给 agent 自己的界面。
            if self.closed.contains_key(&id) {
                return Some(String::new());
            }
            return self.feed_open(conn, cmd_id, &id, h);
        }
        let output = crate::agent::hook_output(&h.agent, &h.event, &id);
        self.turn_boundary(conn, cmd_id, &id, h, output)
    }

    pub(crate) fn git_job(&self, job: crate::gitwork::GitJob) {
        // 线程没了（不该发生）：等这个任务的人马上得到答复，不干等（审查 I3）。
        if let Err(e) = self.git.send(job) {
            crate::gitwork::answer_failure(&e.0.reply_to(), &self.tx, tr!("git 线程不在了"));
        }
    }

    /// pane 里 agent 所在的目录：hook 载荷里的 `cwd`，否则根进程的当前目录，否则创建时的 cwd。
    fn pane_dir(&self, id: &str, payload: Option<&str>) -> PathBuf {
        payload
            .and_then(|p| serde_json::from_str::<serde_json::Value>(p).ok())
            .and_then(|v| v.get("cwd").and_then(|c| c.as_str()).map(PathBuf::from))
            .filter(|p| p.is_absolute())
            .or_else(|| {
                self.panes
                    .get(id)
                    .and_then(|rt| rt.root_pid)
                    .and_then(crate::procs::cwd_of)
            })
            .or_else(|| self.state.pane(id).map(|r| PathBuf::from(&r.cwd)))
            .unwrap_or_default()
    }

    /// 回合边界（S3a 规格 5.4）：一轮开始 / 结束时让 git 线程拍快照。开始与结束的 hook 等快照拍完
    /// 再回复（最多 `SNAPSHOT_WAIT`）：返回 None；其他事件立即回复。
    fn turn_boundary(
        &mut self,
        conn: u64,
        cmd_id: u64,
        id: &str,
        h: &Hook,
        output: String,
    ) -> Option<String> {
        use crate::gitwork::GitJob;
        if h.event != "SessionEnd" {
            self.sessions_ended.remove(id);
        }
        let begin = match (h.agent.as_str(), h.event.as_str()) {
            ("claude", "UserPromptSubmit") => true,
            ("claude", "Stop" | "StopFailure") => false,
            ("claude", "SessionEnd") => {
                // 会话结束：之后不往这个 pane 发批注，排队的作废（审查 C1）。也不再恢复它（S6c）。
                self.sessions_ended.insert(id.to_string());
                self.forget_session(id);
                self.pending_sends.remove(id);
                self.git_job(GitJob::End {
                    pane: id.to_string(),
                    dir: self.pane_dir(id, Some(&h.payload)),
                    now_ms: now_unix_ms(),
                    token: None,
                });
                return Some(output);
            }
            ("codex", "notify") => {
                let done = serde_json::from_str::<serde_json::Value>(&h.payload)
                    .ok()
                    .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned))
                    .is_some_and(|t| t == "agent-turn-complete");
                if done {
                    self.git_job(GitJob::Complete {
                        pane: id.to_string(),
                        agent: h.agent.clone(),
                        dir: self.pane_dir(id, Some(&h.payload)),
                        now_ms: now_unix_ms(),
                    });
                }
                return Some(output);
            }
            _ => return Some(output),
        };
        let token = self.next_wait;
        self.next_wait += 1;
        self.hook_waits
            .insert(token, (conn, cmd_id, output, id.to_string(), begin));
        let dir = self.pane_dir(id, Some(&h.payload));
        let (pane, now_ms) = (id.to_string(), now_unix_ms());
        self.git_job(if begin {
            GitJob::Begin {
                pane,
                agent: h.agent.clone(),
                dir,
                now_ms,
                token: Some(token),
            }
        } else {
            GitJob::End {
                pane,
                dir,
                now_ms,
                token: Some(token),
            }
        });
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(crate::turns::SNAPSHOT_WAIT).await;
            let _ = tx.send(ToDaemon::GitWait { token });
        });
        None
    }

    /// 回复一个等快照的 hook（快照拍完，或等的时间到了：先到者）。
    fn hook_release(&mut self, token: u64, timed_out: bool) {
        let Some((conn, cmd_id, output, pane, begin)) = self.hook_waits.remove(&token) else {
            return;
        };
        // 基准没赶上：agent 已经继续了，这一轮标精度低。
        if timed_out && begin {
            self.git_job(crate::gitwork::GitJob::MarkLate { pane });
        }
        if self.conns.contains_key(&conn) {
            self.ack_with(conn, cmd_id, String::new(), output);
        }
    }

    /// `--wait` 的 hook：能建 Feed 请求就挂起（None），否则立即「无决定」。
    fn feed_open(&mut self, conn: u64, cmd_id: u64, pane: &str, h: &Hook) -> Option<String> {
        // 不是 Feed 管的（计划 / 提问工具的 PermissionRequest、看不懂的载荷）：立即「无决定」，
        // 不能让 agent 白等（审查 C1）。
        let Some(parsed) = crate::feed::parse(&h.event, &h.payload) else {
            return Some(crate::agent::hook_output(&h.agent, &h.event, pane));
        };
        // 没人在线、用户正看着这个 pane、或卡片答不了（多个问题 / 多选）：让 agent 自己的提示马上出现。
        if !self.online() || self.watched(pane) || !parsed.card_can_answer() {
            return Some(String::new());
        }
        let deadline = now_unix_ms() + u64::try_from(self.feed_timeout.as_millis()).unwrap_or(0);
        let request = self
            .feeds
            .open(conn, cmd_id, pane, &h.agent, parsed, deadline);
        self.feed_log(&request, "open");
        let id = request.id;
        let change = self.state.feed(vec![request], Vec::new());
        self.commit(change);
        let tx = self.tx.clone();
        let after = self.feed_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(ToDaemon::FeedExpire { id });
        });
        None
    }

    /// 把一个信号交给 pane 的状态仲裁，变了就（按节流）推送，并排它的下一个定时点。
    pub(crate) fn agent_signal(&mut self, id: &str, input: AgentInput) {
        let now = Instant::now();
        let wall = now_unix_ms();
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        let before = rt.agent.status();
        let changed = match &input {
            AgentInput::Osc7501 => {
                let record = rt.term.as_ref().and_then(|t| t.term.status().cloned());
                rt.agent
                    .apply(crate::agent::Signal::Osc7501(record.as_ref()), now, wall)
            }
            AgentInput::Osc9(s) => rt.agent.apply(crate::agent::Signal::Osc9(s), now, wall),
            AgentInput::Answered { tool, input } => {
                let signal = crate::agent::Signal::Answered { tool, input };
                rt.agent.apply(signal, now, wall)
            }
            AgentInput::Exited => rt.agent.apply(crate::agent::Signal::Exited, now, wall),
            AgentInput::Hook {
                agent,
                event,
                payload,
            } => rt.agent.apply(
                crate::agent::Signal::Hook {
                    agent,
                    event,
                    payload,
                },
                now,
                wall,
            ),
        };
        let deadline = rt.agent.next_deadline();
        if changed {
            let after = rt.agent.status();
            let important = (
                before.state,
                before.kind,
                before.source,
                before.turn,
                before.seen_turn,
            ) != (
                after.state,
                after.kind,
                after.source,
                after.turn,
                after.seen_turn,
            );
            self.publish_status(id, important);
            // 关掉的 pane 不打扰人（S5d）。
            if important && !self.closed.contains_key(id) {
                self.maybe_deliver(id);
                self.tasks_deliver(id);
                self.maybe_summarize(id);
                let name = self.command_name(id);
                let ev = crate::inbox::from_status(id, &name, &before, &after);
                if let Some(item) = ev.item {
                    self.inbox_push(item);
                }
                if ev.withdraw {
                    let changes = self.inbox.mark_pane(id, true);
                    self.inbox_commit(changes);
                }
            }
        }
        if let Some(at) = deadline {
            self.schedule_tick(id, at);
        }
    }

    /// 把 pane 的状态写进状态（推补丁）。`important` 立即推；否则每秒至多一次，压住的排一个 `Tick`。
    fn publish_status(&mut self, id: &str, important: bool) {
        self.check_prompt_waiters(id);
        let now = Instant::now();
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if !important
            && let Some(last) = rt.status_sent
            && now < last + STATUS_INTERVAL
        {
            rt.status_pending = true;
            let at = last + STATUS_INTERVAL;
            self.schedule_tick(id, at);
            return;
        }
        rt.status_sent = Some(now);
        rt.status_pending = false;
        let status = rt.agent.status();
        self.update(id, |r| r.status = Some(status));
    }

    /// 目录变了就告诉窗口，最多 `CWD_INTERVAL` 一次；压住的排一个 `Tick`。
    fn publish_cwd(&mut self, id: &str, now: Instant) {
        let (Some(rt), Some(rec)) = (self.panes.get_mut(id), self.state.pane(id)) else {
            return;
        };
        if rec.now_in == rt.cwd {
            return;
        }
        if let Some(at) = rt
            .cwd_sent
            .map(|last| last + CWD_INTERVAL)
            .filter(|at| now < *at)
        {
            return self.schedule_tick(id, at);
        }
        rt.cwd_sent = Some(now);
        let cwd = rt.cwd.clone();
        if let Err(e) = self.store.set_dir(id, &cwd) {
            log::error!("persist: {e}");
        }
        self.update(id, |rec| rec.now_in = cwd);
    }

    /// 定时点到了：状态仲裁的到期处理（Esc 兜底、hook 过期）与被节流压住的状态补丁。
    fn agent_tick(&mut self, id: &str, now: Instant) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        let changed = rt.agent.tick(now, now_unix_ms());
        // 被节流压住的更新：到期就推；没到期就重新排定时点（这个 Tick 可能是为别的事排的，
        // 排在它之后的状态定时点被 schedule_tick 去重掉了）。
        let pending_due = rt
            .status_pending
            .then(|| rt.status_sent.map_or(now, |last| last + STATUS_INTERVAL));
        let deadline = rt.agent.next_deadline();
        if changed {
            self.publish_status(id, true);
            self.maybe_deliver(id);
            self.tasks_deliver(id);
            self.maybe_summarize(id);
        } else if let Some(due) = pending_due {
            if now >= due {
                self.publish_status(id, false);
            } else {
                self.schedule_tick(id, due);
            }
        }
        if let Some(at) = deadline {
            self.schedule_tick(id, at);
        }
    }

    fn on_frame(&mut self, conn: u64, frame: Frame) -> Flow {
        match frame {
            Frame::Command(env) => return self.on_command(conn, env),
            Frame::Request(req) => self.on_request(conn, req),
            Frame::PaneInput(input) => self.on_input(input),
            Frame::PaneResize(r) => self.on_resize(conn, r),
            Frame::ImageFetch(f) => self.on_image_fetch(conn, f),
            Frame::HistoryFetch(f) => self.on_history_fetch(conn, f),
            Frame::TextFetch(f) => self.on_text_fetch(conn, f),
            Frame::CommandFetch(f) => self.on_command_fetch(conn, f),
            Frame::FindFetch(f) => self.on_find(conn, f),
            Frame::Ping(p) => self.send(conn, Frame::Pong(Pong { nonce: p.nonce })),
            Frame::Bye(_) => {
                self.conns.remove(&conn);
                self.forget_conn(conn);
            }
            Frame::Subscribe(s) => self.on_subscribe(conn, s),
            Frame::Attach(a) => {
                let pane = a.pane.clone();
                self.on_attach(conn, a);
                // 用户在终端里 attach 了挂着卡片的 pane：交还给 agent 自己的界面（审查 I4）。
                if let Ok(id) = self.find(&pane)
                    && self
                        .panes
                        .get(&id)
                        .is_some_and(|rt| rt.attach == Some(conn))
                {
                    let gone = self.feeds.take_pane_hooks(&id);
                    self.feed_close(gone, "withdrawn");
                }
            }
            Frame::Detach(_) => self.end_attach(conn, Some(DetachReason::ClientRequest)),
            other => log::debug!("conn {conn}: ignoring {:?}", other.kind()),
        }
        Flow::Continue
    }

    fn on_command(&mut self, conn: u64, env: CommandEnvelope) -> Flow {
        use command_envelope::Command;
        let cmd_id = env.cmd_id;
        let epoch = self.state.epoch();
        let Some(cmd) = env.command else {
            self.send(
                conn,
                rejected(cmd_id, Reason::Unsupported, "unknown command", epoch),
            );
            return Flow::Continue;
        };
        if let Command::StopDaemon(_) = cmd {
            self.ack(conn, cmd_id, String::new());
            return Flow::Stop;
        }
        if let Command::NewPane(np) = cmd {
            self.new_pane_near(conn, cmd_id, np);
            return Flow::Continue;
        }
        if self.tab_command(conn, cmd_id, &cmd) {
            return Flow::Continue;
        }
        // 窗口布局改成存在标签里（工作区与标签页规格）：旧窗口发来的照样答应，不存。
        if let Command::SaveLayout(_) = cmd {
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::OpenLayout(o) = cmd {
            let window = o.window.unwrap_or_default();
            let checked = crate::layouts::check(&SaveLayout {
                windows: vec![window.clone()],
            });
            // 交给一个窗口：正看着东西的那个，没有就随便一个。
            let focused = self.focus.keys().copied();
            let apps = self
                .conn_kinds
                .iter()
                .filter(|(_, k)| **k == ClientKind::App);
            let target = focused
                .chain(apps.map(|(c, _)| *c))
                .find(|c| self.conn_kinds.get(c) == Some(&ClientKind::App));
            match (checked, target) {
                (Err(msg), _) => self.send(conn, rejected(cmd_id, Reason::Invalid, msg, epoch)),
                (Ok(()), None) => {
                    let why = tr!("没有开着的 Berth 窗口");
                    self.send(conn, rejected(cmd_id, Reason::NotFound, why, epoch));
                }
                (Ok(()), Some(app)) => {
                    let op = term_proto::msg::state_op::Op::OpenWindow(window);
                    let ops = vec![term_proto::msg::StateOp { op: Some(op) }];
                    let patch = term_proto::msg::StatePatch { epoch, ops };
                    self.send(app, Frame::StatePatch(patch));
                    self.ack(conn, cmd_id, String::new());
                }
            }
            return Flow::Continue;
        }
        if let Command::RespawnPane(r) = cmd {
            self.respawn_pane(conn, cmd_id, r);
            return Flow::Continue;
        }
        if let Command::Restore(r) = cmd {
            // 「以后自动恢复」只认窗口发来的（CLI 不提供这个命令）。
            let window = self.conn_kinds.get(&conn) == Some(&ClientKind::App);
            if window && !r.auto.is_empty() {
                let known = |a: &String| matches!(a.as_str(), "claude" | "codex");
                self.auto_resume
                    .extend(r.auto.iter().filter(|a| known(a)).cloned());
                self.save_auto_resume();
            }
            let ids = |list: &[String], d: &Daemon| -> Vec<String> {
                list.iter().filter_map(|p| d.find(p).ok()).collect()
            };
            for id in ids(&r.discard, self) {
                if self.state.pane(&id).is_some_and(|p| p.restorable) {
                    self.remove(&id);
                }
            }
            for id in ids(&r.restore, self) {
                self.restore_pane(&id);
            }
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::UndoClose(u) = cmd {
            match self.undo_close(&u.pane) {
                Ok(id) => self.ack(conn, cmd_id, id),
                Err((reason, why)) => self.send(conn, rejected(cmd_id, reason, why, epoch)),
            }
            return Flow::Continue;
        }
        if let Command::Hook(h) = cmd {
            // 挂起的 Feed 请求在回答、超时或撤回时才回复。
            self.handle_hook(conn, cmd_id, &h);
            return Flow::Continue;
        }
        if let Command::SetFocus(f) = cmd {
            if f.pane.is_empty() {
                self.focus.remove(&conn);
            } else {
                // 用户转去看挂着卡片的 pane：交还给 agent 自己的界面（审查 I4）。
                let gone = self.feeds.take_pane_hooks(&f.pane);
                self.feed_close(gone, "withdrawn");
                self.focus.insert(conn, f.pane);
            }
            // 窗口回到前面：顺便看看仓库的 worktree 有没有在外面变过（S3c，节流）。
            self.scan_on_focus();
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::AnswerFeed(a) = cmd {
            // pane 里的进程（可能是被注入的 agent）不能批准自己或别的在跑的 agent 的请求（审查 I1）。
            if let Some(reason) = self.answer_refused(conn, a.id) {
                self.send(conn, rejected(cmd_id, Reason::Invalid, reason, epoch));
                return Flow::Continue;
            }
            match self.answer_feed(&a) {
                Ok(pane) => self.ack(conn, cmd_id, pane),
                Err((reason, msg)) => self.send(conn, rejected(cmd_id, reason, msg, epoch)),
            }
            return Flow::Continue;
        }
        if let Command::MarkSeen(m) = cmd {
            match self.find(&m.pane) {
                Ok(id) => {
                    if let Some(rt) = self.panes.get_mut(&id)
                        && rt.agent.mark_seen(m.unseen)
                    {
                        self.publish_status(&id, true);
                    }
                    let changes = self.inbox.mark_pane(&id, !m.unseen);
                    self.inbox_commit(changes);
                    self.ack(conn, cmd_id, id);
                }
                Err((reason, msg)) => self.send(conn, rejected(cmd_id, reason, msg, epoch)),
            }
            return Flow::Continue;
        }
        if let Command::MarkRead(m) = cmd {
            let changes = self.inbox.mark(&m.ids, !m.unread);
            self.inbox_commit(changes);
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::NotifyTest(n) = cmd {
            // 在哪个 pane 里跑的只用来填内容，认不出来就空着。
            let pane = self.find(&n.pane).unwrap_or_default();
            self.notify_test(conn, cmd_id, &pane);
            return Flow::Continue;
        }
        if let Command::Notify(n) = cmd {
            let pane = if n.pane.is_empty() {
                String::new()
            } else {
                match self.find(&n.pane) {
                    Ok(id) => id,
                    Err((reason, msg)) => {
                        self.send(conn, rejected(cmd_id, reason, msg, epoch));
                        return Flow::Continue;
                    }
                }
            };
            let turn = self.panes.get(&pane).map_or(0, |rt| rt.agent.status().turn);
            self.inbox_push(crate::inbox::NewItem {
                pane: pane.clone(),
                kind: AttentionKind::Notification,
                title: n.title,
                body: n.body,
                origin: AttentionOrigin::Cli,
                turn,
            });
            self.ack(conn, cmd_id, pane);
            return Flow::Continue;
        }
        let pane = match &cmd {
            Command::ClosePane(c) => &c.pane,
            Command::SetTitle(c) => &c.pane,
            Command::ClaimSizeOwner(c) => &c.pane,
            Command::ToggleBookmark(c) => &c.pane,
            Command::SleepPane(c) => &c.pane,
            Command::WakePane(c) => &c.pane,
            Command::NewPane(_)
            | Command::StopDaemon(_)
            | Command::Hook(_)
            | Command::MarkSeen(_)
            | Command::MarkRead(_)
            | Command::Notify(_)
            | Command::AnswerFeed(_)
            | Command::SetFocus(_)
            | Command::UndoClose(_)
            | Command::RespawnPane(_)
            | Command::OpenLayout(_)
            | Command::SaveLayout(_)
            | Command::NotifyTest(_)
            | Command::TabNew(_)
            | Command::TabClose(_)
            | Command::TabSelect(_)
            | Command::TabMove(_)
            | Command::TabSetLayout(_)
            | Command::TabRename(_)
            | Command::SetWorkspaceLevel(_)
            | Command::SaveWindows(_)
            | Command::Restore(_) => unreachable!(),
        };
        let id = match self.find(pane) {
            Ok(id) => id,
            Err((reason, msg)) => {
                self.send(conn, rejected(cmd_id, reason, msg, epoch));
                return Flow::Continue;
            }
        };
        match cmd {
            // 要先看进程、看目录：做完了才回复。
            Command::SleepPane(_) => {
                self.sleep_pane(&id, conn, cmd_id);
                return Flow::Continue;
            }
            Command::WakePane(_) => {
                self.wake_pane(&id, conn, cmd_id);
                return Flow::Continue;
            }
            Command::ClosePane(c) if c.undo => {
                let undo_secs = self.close_with_undo(&id);
                let ack = Ack {
                    cmd_id,
                    epoch: self.state.epoch(),
                    pane: id,
                    undo_secs,
                    ..Default::default()
                };
                let reply = Some(command_reply::Reply::Ack(ack));
                self.send(conn, Frame::CommandReply(CommandReply { reply }));
                return Flow::Continue;
            }
            Command::ClosePane(c) => {
                let grace = match c.grace_ms {
                    0 => DEFAULT_GRACE,
                    ms => Duration::from_millis(u64::from(ms)),
                };
                self.close_pane_now(&id, grace);
            }
            Command::SetTitle(mut c) => {
                // 名字只用来显示：去掉控制字符与改书写方向的字符，最多 80 个字（谁发来的都一样）。
                c.title = clean_name(&c.title);
                // 还在启动的 pane 不在 state 里：记在待发的记录上。
                if let Some(r) = self.pending_recs.get_mut(&id) {
                    r.name = c.title.clone();
                }
                if let Err(e) = self.store.set_title(&id, &c.title) {
                    log::error!("persist: {e}");
                }
                self.extras.entry(id.clone()).or_default().title = c.title.clone();
                self.update(&id, |r| r.name = c.title);
            }
            Command::ClaimSizeOwner(_) => self.update(&id, |r| r.size_owner = Some(conn)),
            Command::ToggleBookmark(c) => {
                let term = self.panes.get_mut(&id).and_then(|rt| rt.term.as_mut());
                let done = term
                    .filter(|t| t.term.history_range().epoch == c.epoch)
                    .and_then(|t| t.term.toggle_bookmark(c.row));
                if done.is_none() {
                    let f = rejected(cmd_id, Reason::Invalid, tr!("这一行打不了书签"), epoch);
                    self.send(conn, f);
                    return Flow::Continue;
                }
                // 没有新输出也要让窗口看到。
                self.flush_pane(&id);
            }
            Command::NewPane(_)
            | Command::StopDaemon(_)
            | Command::Hook(_)
            | Command::MarkSeen(_)
            | Command::MarkRead(_)
            | Command::Notify(_)
            | Command::AnswerFeed(_)
            | Command::SetFocus(_)
            | Command::UndoClose(_)
            | Command::RespawnPane(_)
            | Command::OpenLayout(_)
            | Command::SaveLayout(_)
            | Command::NotifyTest(_)
            | Command::TabNew(_)
            | Command::TabClose(_)
            | Command::TabSelect(_)
            | Command::TabMove(_)
            | Command::TabSetLayout(_)
            | Command::TabRename(_)
            | Command::SetWorkspaceLevel(_)
            | Command::SaveWindows(_)
            | Command::Restore(_) => unreachable!(),
        }
        self.ack(conn, cmd_id, id);
        Flow::Continue
    }

    pub(crate) fn read_config(&mut self) {
        if let Some(path) = &self.config_path {
            let (config, warnings) = berth_client::config::load(path);
            // 说过的不再说一遍。
            if warnings != self.config_warnings {
                for w in &warnings {
                    log::warn!("config: {w}");
                }
                self.config_warnings = warnings;
            }
            // 用不了的文件：接着用手上的。
            if let Some(config) = config {
                self.config = config;
            }
            // 读屏幕兜底的用户规则：`[[rule]] agent = "…" blocked = ["正则"] working = ["正则"]`。
            #[derive(serde::Deserialize, Default)]
            struct Rules {
                #[serde(default)]
                rule: Vec<crate::screen_rules::UserRule>,
            }
            let file = path.with_file_name("agent-rules.toml");
            self.agent_rules = std::fs::read_to_string(&file)
                .ok()
                .and_then(|t| match toml::from_str::<Rules>(&t) {
                    Ok(r) => Some(r.rule),
                    Err(e) => {
                        log::warn!("{}: {e}", file.display());
                        None
                    }
                })
                .unwrap_or_default();
        }
        // 给客户端的话（拒绝的原因等）用哪种语言。
        berth_i18n::configure(&self.config.language);
        // 环境变量优先于文件。
        self.image_files = match std::env::var_os(crate::images::FILES_ENV) {
            Some(v) => v == "1",
            None => self.config.image_files,
        };
    }

    pub(crate) fn scrollback(&self) -> usize {
        self.config.scrollback_mib * 1024 * 1024
    }

    /// 新建 pane，挨着哪个 pane 就落在它的当前目录。目录不在了、进不去、半天没有回音（断了的网络盘）时用请求里给的；
    /// 指定了 worktree 的不管这个。看目录在不在可能会卡住，不能在这个线程上看。
    fn new_pane_near(&mut self, conn: u64, cmd_id: u64, mut np: NewPane) {
        let near = std::mem::take(&mut np.near);
        let dir = self
            .state
            .find(&near)
            .ok()
            .filter(|_| np.worktree.is_empty() && !near.is_empty())
            .and_then(|id| Some(self.panes.get(&id)?.cwd.clone()))
            .filter(|dir| !dir.is_empty());
        let Some(dir) = dir else {
            let _ = self.new_pane(conn, cmd_id, np);
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            // 加上 `.`：目录没有执行权限时也看不了。
            let inside = PathBuf::from(&dir).join(".");
            let look = tokio::task::spawn_blocking(move || inside.is_dir());
            if let Ok(Ok(true)) = tokio::time::timeout(CWD_PATIENCE, look).await {
                np.cwd = dir;
            }
            let _ = tx.send(ToDaemon::NewPane { conn, cmd_id, np });
        });
    }

    /// 新建一个 pane；返回它的 id（起不来为 None，已经回复过请求方）。
    pub(crate) fn new_pane(&mut self, conn: u64, cmd_id: u64, np: NewPane) -> Option<String> {
        self.spawn_pane(conn, cmd_id, new_pane_id(), np, None)
    }

    /// `RespawnPane`：在原 pane 里换进程。还在跑的先结束，退出时（`respawn` 字段）再起。
    fn respawn_pane(&mut self, conn: u64, cmd_id: u64, r: RespawnPane) {
        let epoch = self.state.epoch();
        // Chat pane 没有终端可换进程：开一个新的 Chat。
        if self
            .find(&r.pane)
            .is_ok_and(|id| self.chats.contains_key(&id))
        {
            let f = rejected(
                cmd_id,
                Reason::Invalid,
                tr!("Chat pane 不能换进程（开一个新的 Chat）"),
                epoch,
            );
            return self.send(conn, f);
        }
        let id = match self.find(&r.pane) {
            Ok(id) if !self.closed.contains_key(&id) => id,
            Ok(_) => {
                let f = rejected(
                    cmd_id,
                    Reason::NotFound,
                    format!("no pane {:?}", r.pane),
                    epoch,
                );
                return self.send(conn, f);
            }
            Err((reason, msg)) => return self.send(conn, rejected(cmd_id, reason, msg, epoch)),
        };
        let Some(rec) = self.state.pane(&id).cloned() else {
            let f = rejected(cmd_id, Reason::Busy, "pane is still starting", epoch);
            return self.send(conn, f);
        };
        let running = rec.alive && rec.exit_code.is_none();
        // 正在起（包括上一次换进程还没起来）、正在关、已经在等换：都不接。
        let busy = match self.panes.get(&id) {
            Some(rt) => rt.respawn.is_some() || rt.closing || rt.connecting,
            None => running,
        } || self.pending_recs.contains_key(&id);
        if busy || (running && !r.kill) {
            let f = rejected(cmd_id, Reason::Busy, "pane is still active", epoch);
            return self.send(conn, f);
        }
        let np = NewPane {
            argv: r.argv,
            cwd: if r.cwd.is_empty() {
                rec.cwd.clone()
            } else {
                r.cwd
            },
            cols: u32::from(rec.cols),
            rows: u32::from(rec.rows),
            env: r.env,
            ..Default::default()
        };
        if !running {
            return self.start_respawn(&id, conn, cmd_id, np);
        }
        // 先关（关的时候会撤掉挂着的换进程），再记下退出后要起的。
        self.close_pane_now(&id, DEFAULT_GRACE);
        if let Some(rt) = self.panes.get_mut(&id) {
            rt.respawn = Some((conn, cmd_id, np));
        }
        // 持有进程一直没有回音：别让请求方等下去。pane 仍按「正在关」处理。
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(RESPAWN_PATIENCE).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(move |d: &mut Daemon| {
                let waiting = d
                    .panes
                    .get_mut(&id)
                    .and_then(|rt| rt.respawn.take_if(|(c, n, _)| (*c, *n) == (conn, cmd_id)));
                if waiting.is_some() {
                    let msg = "the old process did not exit";
                    let f = rejected(cmd_id, Reason::Internal, msg, d.state.epoch());
                    d.send(conn, f);
                }
            })));
        });
    }

    /// 旧进程已经不在了：用同一个 id 起新的，名字、worktree、创建时间沿用。
    pub(crate) fn start_respawn(&mut self, id: &str, conn: u64, cmd_id: u64, np: NewPane) {
        let keep = self.state.pane(id).cloned();
        // 换了进程：旧进程的检查点不能拿来接新进程的输出。
        crate::checkpoint::remove(&self.paths.data_dir, id);
        // 做着活的进程没了：交给它的活不会有回执（P4 K）。
        self.tasks_fail_pane(id, tr!("pane 换了进程"));
        // 回合从头数：不然新进程的第一轮会被当成说过的。
        self.inbox.forget_turns(id);
        // 正在让它休眠时换了进程：不接着停了。
        if let Err(e) = self.store.set_resting(id, false) {
            log::error!("persist: {e}");
        }
        if let Some(rt) = self.panes.get_mut(id) {
            rt.io = None;
        }
        // 「程序自己退出过」撤掉（内存里与存储里）：重启后它照样当作可恢复。
        if let Some(e) = self.extras.get_mut(id) {
            e.exited = false;
        }
        if let Err(e) = self.store.set_exited(id, false) {
            log::error!("persist: {e}");
        }
        let _ = self.spawn_pane(conn, cmd_id, id.to_string(), np, keep);
    }

    /// 起一个 pane 的持有进程。`keep`：`RespawnPane` 时原来的记录（要等旧持有进程让出 socket）。
    fn spawn_pane(
        &mut self,
        conn: u64,
        cmd_id: u64,
        id: String,
        mut np: NewPane,
        keep: Option<PaneRec>,
    ) -> Option<String> {
        self.read_config();
        let holder_src = match &self.holder_src {
            Ok(p) => p.clone(),
            Err(e) => {
                let f = rejected(cmd_id, Reason::SpawnFailed, e.clone(), self.state.epoch());
                self.send(conn, f);
                return None;
            }
        };
        // 指定了 worktree（S3c）：在它的目录里开。
        let mut worktree = String::new();
        if !np.worktree.is_empty() {
            match self.resolve_worktree(&np.worktree) {
                Ok(w) => {
                    np.cwd = w.path.clone();
                    worktree = w.id;
                }
                Err((reason, msg)) => {
                    self.send(conn, rejected(cmd_id, reason, msg, self.state.epoch()));
                    return None;
                }
            }
        }
        let generation = self.generation();
        let argv_os: Vec<OsString> = if np.argv.is_empty() {
            berth_session::locate::default_shell()
        } else {
            np.argv.into_iter().map(OsString::from).collect()
        };
        let cwd = match np.cwd.is_empty() {
            true => home(),
            false => np.cwd,
        };
        let cols = u16::try_from(np.cols).ok().filter(|&c| c > 0).unwrap_or(80);
        let rows = u16::try_from(np.rows).ok().filter(|&r| r > 0).unwrap_or(24);
        let mut env = build_env(
            np.env
                .into_iter()
                .map(|e| (bytes_to_os(e.key), bytes_to_os(e.value)))
                .collect(),
            &id,
        );
        // agent 包装脚本与 shell 集成（S2a）：记录里保留用户给的 argv，实际启动用改写后的。
        let spawn_argv = match &self.integration {
            Some(it) => {
                let argv = crate::shims::rewrite(&argv_os, &mut env, it);
                crate::shims::set_marks(&mut env, self.config.shell_integration);
                argv
            }
            None => argv_os.clone(),
        };
        // 换进程：正看着它的窗口接着看，下一帧发整屏。
        let mut screen = ScreenRt::default();
        if keep.is_some()
            && let Some(old) = self.panes.get_mut(&id)
        {
            screen.subs = std::mem::take(&mut old.screen.subs);
            screen
                .subs
                .values_mut()
                .for_each(Subscription::force_snapshot);
        }
        // 占位：连接就绪前到达的事件先缓冲（读线程可能比 Spawned 消息先送达）。
        self.panes.insert(
            id.clone(),
            PaneRt {
                io: None,
                term: None,
                generation,
                closing: false,
                connecting: true,
                retries: 0,
                pending: Vec::new(),
                next_offset: 0,
                clipboard: ClipboardQuota::default(),
                cwd: String::new(),
                cwd_sent: None,
                prompted: false,
                type_line: None,
                codex_live: false,
                named_from: None,
                naming: false,
                busy: true,
                attach: None,
                lagging: false,
                screen,
                agent: crate::agent::AgentState::new(),
                root_pid: None,
                status_sent: None,
                status_pending: false,
                respawn: None,
                ck_offset: 0,
                sleeping: false,
                wake: false,
                woken: false,
                agent_at: None,
                teams: false,
                screen_seen: None,
                screen_guess: Default::default(),
            },
        );
        // 新开的 pane 就是一个命令开始了。
        self.ports_command_started();
        let rec = PaneRec {
            id: id.clone(),
            holder: self.paths.holder_id(&id),
            argv: argv_os
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
            cwd: cwd.clone(),
            created_unix_ms: now_ms(),
            cols,
            rows,
            // `NewPane.title`：开始时的标签（worktree 的「准备」、仓库配置的 tab 名），程序设了标题就换成程序的。
            title: clean_name(&np.title),
            name: String::new(),
            summary: String::new(),
            exit_code: None,
            alive: true,
            attached: false,
            status: None,
            size_owner: None,
            worktree: if worktree.is_empty() {
                self.worktree_of_dir(&cwd)
            } else {
                worktree
            },
            now_in: String::new(),
            restorable: false,
            resume: String::new(),
            replaces: String::new(),
            ports: Vec::new(),
            asleep: false,
            tasks: String::new(),
            browser: String::new(),
            chat: false,
        };
        let respawn = keep.is_some();
        let mut rec = rec;
        if let Some(old) = keep {
            rec.name = old.name;
            rec.worktree = old.worktree;
            rec.created_unix_ms = old.created_unix_ms;
        }
        // cwd 在一个还不认识的仓库里：把它加进来（S3c 规格 5.1），pane 的归属随后补上。
        if rec.worktree.is_empty() && std::path::Path::new(&cwd).is_absolute() {
            self.scan_repo(PathBuf::from(&cwd), None);
        }
        let new_id = id.clone();
        // 要放进哪个标签：检查都过了才记（前面出错返回的不会留下）。
        self.state.hint_tab(&id, &np.tab);
        self.pending_recs.insert(id.clone(), rec);
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        let sink = self.sink(&id, generation);
        tokio::task::spawn_blocking(move || {
            // 换进程：旧持有进程送完 Exited 才收起 socket，等它让出来（最多 2 秒）。
            if respawn && let Ok(socket) = paths.holder_socket(&id) {
                let until = Instant::now() + Duration::from_secs(2);
                while !PaneIo::holder_gone(&socket) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            let result = pane::spawn(
                &paths,
                &id,
                &holder_src,
                PaneSpawn {
                    argv: spawn_argv,
                    cwd: PathBuf::from(cwd),
                    env,
                    cols,
                    rows,
                },
            )
            .and_then(|()| {
                let _ = tx.send(ToDaemon::HolderStarted { id: id.clone() });
                let socket = paths.holder_socket(&id).map_err(|e| e.to_string())?;
                PaneIo::connect(&socket, RESUME_OLDEST, CONNECT_TIMEOUT, sink)
            });
            let _ = tx.send(ToDaemon::Spawned {
                conn,
                cmd_id,
                id,
                generation,
                result,
            });
        });
        Some(new_id)
    }

    fn on_spawned(
        &mut self,
        conn: u64,
        cmd_id: u64,
        id: &str,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
    ) {
        let rec = self.pending_recs.remove(id);
        let (info, io) = match result {
            Ok(ok) => ok,
            Err(e) => {
                // 是 worktree 的「准备」pane 的话：setup 没跑成（S3c）。
                self.wt_pane_exited(id, -1);
                let closing = self.panes.get_mut(id).is_some_and(|rt| {
                    rt.connecting = false;
                    rt.closing
                });
                if self.state.pane(id).is_some() {
                    // 持有进程起来了但连不上：保留记录（标为已退出），用户能看到并关闭它。
                    log::warn!("pane {id}: holder started but connect failed: {e}");
                    // 唤醒没成：还当作休眠着，可以再试。
                    let woken = self.panes.get(id).is_some_and(|rt| rt.woken);
                    self.update(id, |r| {
                        (r.alive, r.asleep) = (false, woken);
                        r.ports.clear();
                    });
                    if closing {
                        self.reconnect(id);
                    }
                } else {
                    self.panes.remove(id);
                    // 没起来：要放进哪个标签的那条也不要了。
                    self.state.drop_hint(id);
                    // 恢复没成：旧的还在，可以再试；给新的记的那份不要了。
                    if let Some(old) = rec.map(|r| r.replaces).filter(|o| !o.is_empty()) {
                        log::warn!("pane {old}: restoring failed: {e}");
                        self.extras.remove(id);
                        let gone = crate::state::Persist::Delete(id.to_string());
                        if let Err(e) = self.store.apply(&gone) {
                            log::error!("persist: {e}");
                        }
                        self.update(&old, |r| r.restorable = true);
                    }
                }
                let f = rejected(cmd_id, Reason::SpawnFailed, e, self.state.epoch());
                self.send(conn, f);
                return;
            }
        };
        let Some(mut rec) = rec else {
            return;
        };
        rec.cols = info.cols;
        rec.rows = info.rows;
        let scrollback = self.scrollback();
        let pending = match self.panes.get_mut(id) {
            Some(rt) if rt.generation == generation => {
                rt.connecting = false;
                // 还没连上就被关掉了。
                if rt.closing {
                    io.kill(DEFAULT_GRACE);
                }
                rt.io = Some(io);
                rt.root_pid = Some(info.root_pid);
                rt.term = Some(PaneTerm::new_fresh(&info, scrollback));
                std::mem::take(&mut rt.pending)
            }
            _ => return,
        };
        let change = self.state.upsert(rec);
        self.commit(change);
        self.ack(conn, cmd_id, id.to_string());
        // 在喂第一块输出之前：程序的第一个查询就要答对。
        self.refresh_images();
        for ev in pending {
            self.on_pane(id, generation, ev);
        }
    }

    /// 一块输出：喂给终端，处理它带出来的事件（标题、目录、命令标记、通知……）。
    pub(crate) fn on_output(&mut self, id: &str, offset: u64, bytes: Vec<u8>) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        let Some(term) = rt.term.as_mut() else {
            return;
        };
        // 接回持有进程时它的缓冲已经滚过了（daemon 停着时输出太多，或没来得及存检查点）：中间丢了字节。
        // 接着喂会让画面错位还没人知道——先整屏重置、写一行说明，再抖一下尺寸让程序重画。
        if let Some(lost) = output_gap(rt.next_offset, offset) {
            log::warn!(
                "pane {id}: {lost} bytes of output lost before offset {offset}; resetting the screen"
            );
            let _ = term.feed(offset, &gap_notice(lost));
            if let Some(io) = &rt.io {
                let (cols, rows) = term.term.size();
                io.resize(cols, if rows > 1 { rows - 1 } else { rows + 1 });
                io.resize(cols, rows);
            }
        }
        rt.next_offset = rt.next_offset.max(offset + bytes.len() as u64);
        let (replies, events) = term.feed(offset, &bytes);
        match rt.attach {
            // attach 期间查询由用户的终端应答（它收到同样的字节），daemon 不再应答。
            Some(conn) => {
                if let Some(out) = self.conns.get(&conn) {
                    if rt.lagging {
                        // 追上了一半：发一份当前画面（已含这块输出）代替积压的字节。
                        if out.capacity() >= CONN_QUEUE / 2 {
                            let screen = term_core::attach::attach_sequence(&term.term);
                            if out
                                .try_send(Frame::AttachOutput(AttachOutput { bytes: screen }))
                                .is_ok()
                            {
                                rt.lagging = false;
                            }
                        }
                    } else if let Err(TrySendError::Full(_)) =
                        out.try_send(Frame::AttachOutput(AttachOutput { bytes }))
                    {
                        log::info!("pane {id}: attach client is behind; pausing output");
                        rt.lagging = true;
                    }
                }
            }
            None => {
                if let Some(io) = &rt.io {
                    io.write(replies);
                }
            }
        }
        let mut status_changed = false;
        let mut osc9 = Vec::new();
        let mut notes = Vec::new();
        let mut clips = Vec::new();
        let mut cwd = None;
        let mut prompted = None;
        // 命令开始了 / 结束了（S6d：扫端口；`git push` 之类结束后问 PR）。
        let (mut started, mut busy, mut ended) = (false, None, false);
        let mut title = None;
        for e in events {
            match e {
                TermEvent::Title(t) => title = Some(t),
                TermEvent::Status => (status_changed, prompted) = (true, Some(false)),
                TermEvent::Osc9(s) => osc9.push(s),
                TermEvent::Notify { title, body } => notes.push((title, body)),
                TermEvent::Bell => {}
                TermEvent::Clipboard { selection, data } => {
                    clips.push((selection, data));
                }
                TermEvent::Cwd { host, path } => cwd = Some((host, path)),
                // 命令标记（OSC 133）：记在内核的命令表里，随屏幕帧走。
                TermEvent::Mark {
                    kind: term_core::MarkKind::PromptStart,
                    ..
                } => (prompted, busy) = (Some(true), Some(false)),
                TermEvent::Mark {
                    kind: term_core::MarkKind::OutputStart,
                    ..
                } => (started, busy) = (true, Some(true)),
                TermEvent::Mark {
                    kind: term_core::MarkKind::CommandEnd,
                    ..
                } => (busy, ended) = (Some(false), true),
                _ => {}
            }
        }
        if let Some(t) = title {
            self.update(id, |r| r.title = t);
        }
        if let (Some(p), Some(rt)) = (prompted, self.panes.get_mut(id)) {
            rt.prompted = p;
        }
        if ended {
            let last = self
                .panes
                .get(id)
                .and_then(|rt| rt.term.as_ref())
                .and_then(|t| t.term.find_command(term_core::commands::Which::Last));
            let exit = last.as_ref().and_then(|f| f.exit);
            let text = last.map(|f| f.text).unwrap_or_default();
            let cwd = self.pane_dir(id, None).to_string_lossy().into_owned();
            self.history.record(&text, &cwd, exit);
            if crate::prs::touches_pr(&text) {
                let wt = self
                    .state
                    .pane(id)
                    .map(|p| p.worktree.clone())
                    .unwrap_or_default();
                self.pr_soon(&wt);
            }
        }
        if let (Some(now), Some(rt)) = (busy, self.panes.get_mut(id)) {
            let was = std::mem::replace(&mut rt.busy, now);
            if started {
                self.ports_command_started();
            } else if was && !now {
                // 命令结束了：它开的端口多半关了。
                self.scan_ports();
            }
        }
        if prompted == Some(true) {
            // Codex 退出时什么都不报：shell 的提示符又出来了，就是它退出了（终审 I3）。
            let codex_left = self
                .panes
                .get_mut(id)
                .is_some_and(|rt| std::mem::take(&mut rt.codex_live));
            if codex_left {
                self.forget_session(id);
            }
            self.type_now(id);
        }
        if status_changed {
            // 程序自己撤回了记录（歇着的报 idle，不撤回）：会话结束了，再报才算又有了。
            // 提示符出来时丢掉的不算：Claude Code 自己也发那个标记。
            let term = self.panes.get(id).and_then(|rt| rt.term.as_ref());
            match term.map(|t| (t.term.status().is_some(), t.term.status_withdrawn())) {
                Some((true, _)) => {
                    self.sessions_ended.remove(id);
                }
                Some((false, true)) => {
                    self.sessions_ended.insert(id.to_string());
                    self.forget_session(id);
                }
                _ => {}
            }
            self.agent_signal(id, AgentInput::Osc7501);
        }
        for s in osc9 {
            self.terminal_notification(id, String::new(), s.clone());
            self.agent_signal(id, AgentInput::Osc9(s));
        }
        if let Some((host, path)) = cwd
            && local_host(&host)
            && path.len() <= MAX_CWD
            // Windows 上这是别的机器上的共享：光是看一眼在不在就会连过去。
            && !path.starts_with("//")
            && let Some(rt) = self.panes.get_mut(id)
        {
            rt.cwd = path;
            self.publish_cwd(id, Instant::now());
        }
        for (selection, data) in clips {
            self.on_clipboard(id, selection, data);
        }
        for (title, body) in notes {
            self.terminal_notification(id, title, body);
        }
        self.after_output(id);
    }

    pub(crate) fn on_pane(&mut self, id: &str, generation: u64, ev: PaneEvent) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.generation != generation {
            return;
        }
        if rt.term.is_none() {
            rt.pending.push(ev);
            return;
        }
        match ev {
            PaneEvent::Output {
                offset,
                bytes,
                credit,
            } => {
                self.on_output(id, offset, bytes);
                drop(credit);
            }
            PaneEvent::Exited(code) => {
                // ACP agent 开的终端：答等着它退出的。
                self.acp_pane_exited(id, code);
                // 程序自己退出的，不是「机器重启弄没的」：以后不当作可恢复（终审 I2）。
                // 让它休眠的也不算：daemon 重启之后还能恢复。
                let sleeping = self.panes.get(id).is_some_and(|rt| rt.sleeping);
                if !sleeping {
                    if let Err(e) = self.store.set_exited(id, true) {
                        log::error!("persist: {e}");
                    }
                    self.extras.entry(id.to_string()).or_default().exited = true;
                }
                // 退出前最后的输出也要送到订阅端（不等节流）。
                self.flush_pane(id);
                // working / blocked 不能永远亮着：丢掉 OSC 7501 的临时记录，hook 来源的也清掉。
                if let Some(term) = self.panes.get_mut(id).and_then(|rt| rt.term.as_mut()) {
                    term.term.drop_transient_status();
                }
                self.agent_signal(id, AgentInput::Exited);
                // 「准备」pane 结束：worktree 的新建接着往下走（S3c）。
                self.wt_pane_exited(id, code);
                // 排队的发送不会再有机会投递了（S3b）。
                self.pending_sends.remove(id);
                // 开着的回合按当时的工作区收尾（S3a）。
                self.git_job(crate::gitwork::GitJob::End {
                    pane: id.to_string(),
                    dir: self.pane_dir(id, None),
                    now_ms: now_unix_ms(),
                    token: None,
                });
                let Some(rt) = self.panes.get_mut(id) else {
                    return;
                };
                if let Some(conn) = rt.attach.take() {
                    self.send(
                        conn,
                        Frame::Detached(Detached {
                            reason: DetachReason::PaneExited as i32,
                        }),
                    );
                }
                let Some(rt) = self.panes.get_mut(id) else {
                    return;
                };
                if let Some((conn, cmd_id, np)) = rt.respawn.take() {
                    self.start_respawn(id, conn, cmd_id, np);
                } else if rt.closing {
                    self.remove(id);
                } else if sleeping {
                    self.fell_asleep(id);
                } else {
                    rt.io = None;
                    self.update(id, |r| {
                        r.alive = false;
                        r.ports.clear();
                        r.exit_code = Some(code);
                        r.attached = false;
                        r.size_owner = None;
                    });
                }
            }
            PaneEvent::Lost(msg) => {
                log::warn!("pane {id}: {msg}");
                // 连接断了不等于进程没了（被别的客户端接管、暂时的读错误）：重连，连不上才认为它已退出。
                // 正在关的也一样：要么再发一次结束，要么确认它没了。
                self.reconnect(id);
            }
        }
    }

    fn on_reconnected(
        &mut self,
        id: &str,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
        gone: bool,
    ) {
        let scrollback = self.scrollback();
        let closed = self.closed.contains_key(id);
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.generation != generation {
            return;
        }
        rt.connecting = false;
        match result {
            Ok((info, io)) => {
                log::info!("pane {id}: reconnected");
                rt.retries = 0;
                // 断线时知道的单元格大小，持有进程还没听说过。
                if let (Some(term), None) = (&rt.term, rt.attach)
                    && term.cell != (0, 0)
                {
                    io.set_cell_pixels(term.cell.0, term.cell.1);
                }
                rt.root_pid = Some(info.root_pid);
                if rt.closing || rt.sleeping {
                    io.kill(DEFAULT_GRACE);
                }
                rt.io = Some(io);
                // 启动时没连上的：现在才有终端，先到的事件补上。
                let mut pending = Vec::new();
                if rt.term.is_none() {
                    rt.term = Some(PaneTerm::new_resumed(&info, scrollback));
                    pending = std::mem::take(&mut rt.pending);
                }
                self.update(id, |r| {
                    r.alive = true;
                    (r.cols, r.rows) = (info.cols, info.rows);
                });
                for ev in pending {
                    self.on_pane(id, generation, ev);
                }
            }
            Err(e) if !gone => {
                // 没有回音不等于没了：隔一阵再试，越试越慢，直到连上或者确认它不在。
                rt.retries += 1;
                let wait = (RECONNECT_TIMEOUT * (1 << rt.retries.min(5))).min(RETRY_MAX);
                log::warn!("pane {id}: holder does not answer ({e}); trying again in {wait:?}");
                let tx = self.tx.clone();
                let id = id.to_string();
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let _ = tx.send(ToDaemon::Reconnect { id, generation });
                });
            }
            Err(_) if rt.respawn.is_some() => {
                let (conn, cmd_id, np) = rt.respawn.take().expect("checked");
                self.start_respawn(id, conn, cmd_id, np);
            }
            Err(_) if rt.closing || closed => self.remove(id),
            Err(_) if rt.sleeping => self.fell_asleep(id),
            Err(e) => {
                log::warn!("pane {id}: holder is gone ({e})");
                if let Some(conn) = rt.attach.take() {
                    self.send(
                        conn,
                        Frame::Detached(Detached {
                            reason: DetachReason::PaneExited as i32,
                        }),
                    );
                }
                // 没收到过退出码就没了（机器重启过）：可以恢复（S6c）。
                let exited = self.extras.get(id).is_some_and(|e| e.exited);
                self.update(id, |r| {
                    r.alive = false;
                    r.ports.clear();
                    r.attached = false;
                    r.size_owner = None;
                    r.restorable = r.exit_code.is_none() && !exited;
                });
                let auto = self
                    .state
                    .pane(id)
                    .is_some_and(|p| p.restorable && self.auto_resume.contains(&p.resume));
                if auto {
                    self.restore_pane(id);
                }
            }
        }
    }

    fn attach_reply(&self, conn: u64, reason: Reason, message: impl Into<String>) {
        self.send(
            conn,
            Frame::AttachReply(AttachReply {
                accepted: false,
                reason: reason as i32,
                message: message.into(),
            }),
        );
    }

    fn on_attach(&mut self, conn: u64, a: Attach) {
        let id = match self.find(&a.pane) {
            Ok(id) => id,
            Err((reason, msg)) => return self.attach_reply(conn, reason, msg),
        };
        let alive = self.state.pane(&id).is_some_and(|r| r.alive);
        let Some(rt) = self.panes.get_mut(&id) else {
            return self.attach_reply(conn, Reason::Invalid, tr!("pane 已退出"));
        };
        rt.wake |= rt.sleeping;
        if !alive || rt.io.is_none() || rt.term.is_none() {
            return self.attach_reply(conn, Reason::Invalid, tr!("pane 已退出"));
        }
        if let Some(old) = rt.attach
            && old != conn
        {
            if !a.force {
                return self.attach_reply(
                    conn,
                    Reason::Busy,
                    tr!("pane 正被另一个终端 attach（用 --force 接管）"),
                );
            }
            rt.attach = None;
            self.send(
                old,
                Frame::Detached(Detached {
                    reason: DetachReason::TakenOver as i32,
                }),
            );
        }
        let Some(rt) = self.panes.get_mut(&id) else {
            return;
        };
        let (Some(io), Some(term)) = (&rt.io, rt.term.as_mut()) else {
            return;
        };
        let cols = u16::try_from(a.cols).ok().filter(|&c| c > 0).unwrap_or(80);
        let rows = u16::try_from(a.rows).ok().filter(|&r| r > 0).unwrap_or(24);
        // 先把 pane 改成 attach 端的尺寸，再生成画面（attach_sequence 的前提）；
        // 尺寸没变时抖动一次，让全屏程序重画。
        if term.term.size() == (cols, rows) {
            io.resize(cols, if rows > 1 { rows - 1 } else { rows + 1 });
        }
        term.term.resize(cols, rows);
        // 外层终端的单元格多大不知道：别让程序拿窗口的去算图片该画多大。脱离时恢复。
        io.set_cell_pixels(0, 0);
        io.resize(cols, rows);
        let screen = term_core::attach::attach_sequence(&term.term);
        rt.attach = Some(conn);
        self.send(
            conn,
            Frame::AttachReply(AttachReply {
                accepted: true,
                reason: Reason::Unknown as i32,
                message: String::new(),
            }),
        );
        self.send(conn, Frame::AttachOutput(AttachOutput { bytes: screen }));
        self.update(&id, |r| {
            r.attached = true;
            r.size_owner = Some(conn);
            r.cols = cols;
            r.rows = rows;
        });
    }

    /// attach 端脱离或断开：`reply` 为 Some 时回一个 Detached。
    fn end_attach(&mut self, conn: u64, reply: Option<DetachReason>) {
        let ids: Vec<String> = self
            .panes
            .iter()
            .filter(|(_, rt)| rt.attach == Some(conn))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(rt) = self.panes.get_mut(&id) {
                rt.attach = None;
                if let (Some(io), Some(term)) = (&rt.io, &rt.term) {
                    io.set_cell_pixels(term.cell.0, term.cell.1);
                }
            }
            self.update(&id, |r| {
                r.attached = false;
                if r.size_owner == Some(conn) {
                    r.size_owner = None;
                }
            });
        }
        if let Some(reason) = reply {
            self.send(
                conn,
                Frame::Detached(Detached {
                    reason: reason as i32,
                }),
            );
        }
    }

    fn on_request(&mut self, conn: u64, req: Request) {
        let resp = match req.req {
            Some(request::Req::Capture(c)) => match self.find(&c.pane) {
                Ok(id) => response::Resp::CaptureText(
                    self.panes
                        .get(&id)
                        .and_then(|rt| rt.term.as_ref())
                        .map(|t| t.capture_with(c.lines, c.keep_blank))
                        .unwrap_or_default(),
                ),
                Err((reason, message)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: reason as i32,
                    message,
                    epoch: self.state.epoch(),
                }),
            },
            Some(request::Req::Diff(d)) => {
                use crate::turns::Base;
                use diff_request::Base as B;
                let base = match d.base {
                    Some(B::Turn(n)) => Base::Turn(n),
                    Some(B::SinceTurn(n)) => Base::SinceTurn(n),
                    Some(B::Uncommitted(_)) => Base::Uncommitted,
                    Some(B::Reference(r)) => Base::Ref(r),
                    Some(B::LatestTurn(_)) | None => Base::LatestTurn,
                };
                match self.git_target(&d.pane, &d.dir) {
                    Ok((pane, dir)) => {
                        self.git_job(crate::gitwork::GitJob::Diff {
                            conn,
                            req_id: req.req_id,
                            pane,
                            dir,
                            base,
                            stat_only: d.stat_only,
                            explicit_dir: !d.dir.is_empty(),
                        });
                        return;
                    }
                    Err((reason, message)) => response::Resp::Error(Rejected {
                        cmd_id: req.req_id,
                        reason: reason as i32,
                        message,
                        epoch: self.state.epoch(),
                    }),
                }
            }
            Some(request::Req::Prompt(p)) => match self.on_prompt(conn, req.req_id, &p) {
                Some(resp) => resp,
                // 等这一轮做完再回（`prompt_waiters`）。
                None => return,
            },
            Some(request::Req::Task(t)) => self.on_task(conn, req.req_id, t),
            Some(request::Req::Chat(c)) => self.on_chat(conn, req.req_id, c),
            Some(request::Req::Browser(b)) => match self.on_browser(conn, req.req_id, b) {
                Some(resp) => resp,
                None => return,
            },
            Some(request::Req::Commands(c)) => return self.on_commands(conn, req.req_id, c),
            Some(request::Req::PutFile(f)) => {
                if self.conn_kinds.get(&conn) == Some(&ClientKind::App) {
                    return self.put_file(conn, req.req_id, f.data);
                }
                self.reject(req.req_id, Reason::Unsupported, tr!("只有窗口能附图片"))
            }
            Some(request::Req::Open(o)) => self.on_open(o),
            Some(request::Req::Explain(e)) => match self.find(&e.pane) {
                Ok(id) => response::Resp::Explain(self.explain(id)),
                Err((reason, message)) => self.reject(req.req_id, reason, message),
            },
            Some(request::Req::Prompts(p)) => {
                // 全局的，再加这个 pane 所在仓库的（同名仓库的优先）。
                let mut dirs: Vec<PathBuf> =
                    berth_client::prompts::global_dir().into_iter().collect();
                if p.pane.is_empty()
                    && !p.dir.is_empty()
                    && let Some(root) = self.state.repo_root(&p.dir)
                {
                    dirs.push(berth_client::prompts::repo_dir(std::path::Path::new(&root)));
                }
                if !p.pane.is_empty() {
                    match self.find(&p.pane) {
                        Ok(id) => {
                            let dir = self.pane_dir(&id, None);
                            if let Some(root) = self.state.repo_root(&dir.to_string_lossy()) {
                                dirs.push(berth_client::prompts::repo_dir(std::path::Path::new(
                                    &root,
                                )));
                            }
                        }
                        Err((reason, message)) => {
                            let r = self.reject(req.req_id, reason, message);
                            self.send(
                                conn,
                                Frame::Response(Response {
                                    req_id: req.req_id,
                                    resp: Some(r),
                                }),
                            );
                            return;
                        }
                    }
                }
                // 读文件不占 daemon 线程。
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let items = berth_client::prompts::load(&dirs)
                        .into_iter()
                        .map(|p| term_proto::msg::PromptItem {
                            name: p.name,
                            description: p.description,
                            body: p.body,
                        })
                        .collect();
                    let resp = response::Resp::Prompts(term_proto::msg::PromptsReply { items });
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::RemoteControl(r)) => self.on_remote_control(conn, req.req_id, r),
            Some(request::Req::Stats(_)) => response::Resp::Stats(self.stats_reply()),
            Some(request::Req::History(h)) => {
                let limit = (h.limit as usize).clamp(1, 2000);
                response::Resp::History(term_proto::msg::HistoryReply {
                    entries: self.history.search(&h.query, limit),
                })
            }
            Some(request::Req::Complete(c)) => {
                let dir = match self.find(&c.pane) {
                    Ok(id) => self.pane_dir(&id, None),
                    Err(_) => std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .unwrap_or_default(),
                };
                // 读目录、跑 git 不占 daemon 线程。
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let (from, items) = crate::complete::complete(&c.text, c.caret as usize, &dir);
                    let resp = response::Resp::Complete(term_proto::msg::CompleteReply {
                        from: u32::try_from(from).unwrap_or(0),
                        items,
                    });
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::Issues(i)) => {
                // gh 在 daemon 这台机器上跑（不占 daemon 线程）。
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let resp = match crate::prs::issues(std::path::Path::new(&i.dir), i.number) {
                        Ok(issues) => {
                            response::Resp::Issues(term_proto::msg::IssuesReply { issues })
                        }
                        Err(message) => response::Resp::Error(Rejected {
                            cmd_id: req_id,
                            reason: Reason::Internal as i32,
                            message,
                            epoch: 0,
                        }),
                    };
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::Files(f)) => match self.find(&f.pane) {
                Ok(id) => {
                    self.list_files(conn, req.req_id, self.pane_dir(&id, None));
                    return;
                }
                Err((reason, message)) => self.reject(req.req_id, reason, message),
            },
            Some(request::Req::Blame(b)) => match self.git_target(&b.pane, &b.dir) {
                Ok((Some(pane), dir)) => return self.blame(conn, req.req_id, pane, dir, b),
                Ok((None, _)) => self.reject(req.req_id, Reason::Invalid, tr!("要指定 --pane")),
                Err((reason, message)) => self.reject(req.req_id, reason, message),
            },
            Some(request::Req::Turns(t)) => match self.git_target(&t.pane, &t.dir) {
                Ok((Some(pane), dir)) => {
                    self.git_job(crate::gitwork::GitJob::Turns {
                        conn,
                        req_id: req.req_id,
                        pane,
                        dir,
                        explicit_dir: !t.dir.is_empty(),
                    });
                    return;
                }
                Ok((None, _)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: Reason::Invalid as i32,
                    message: tr!("要指定 --pane").into(),
                    epoch: self.state.epoch(),
                }),
                Err((reason, message)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: reason as i32,
                    message,
                    epoch: self.state.epoch(),
                }),
            },
            Some(request::Req::Review(r)) => match self.on_review(conn, req.req_id, r) {
                Some(err) => err,
                None => return,
            },
            Some(request::Req::Worktree(w)) => {
                self.on_worktree(conn, req.req_id, w);
                return;
            }
            None => response::Resp::Error(Rejected {
                cmd_id: req.req_id,
                reason: Reason::Unsupported as i32,
                message: "unknown request".into(),
                epoch: self.state.epoch(),
            }),
        };
        self.send(
            conn,
            Frame::Response(Response {
                req_id: req.req_id,
                resp: Some(resp),
            }),
        );
    }

    pub(crate) fn reject(
        &self,
        req_id: u64,
        reason: Reason,
        message: impl Into<String>,
    ) -> response::Resp {
        response::Resp::Error(Rejected {
            cmd_id: req_id,
            reason: reason as i32,
            message: message.into(),
            epoch: self.state.epoch(),
        })
    }

    pub(crate) fn agent_state(&self, pane: &str) -> AgentState {
        self.panes
            .get(pane)
            .map(|rt| rt.agent.status().state)
            .and_then(|s| AgentState::try_from(s).ok())
            .unwrap_or(AgentState::None)
    }

    /// 审查请求（S3b）。返回 None：已经排给 git 线程（结果到了再回复）；Some：立即回复的错误。
    fn on_review(&mut self, conn: u64, req_id: u64, r: ReviewRequest) -> Option<response::Resp> {
        use crate::gitwork::{GitJob, ReviewIntent};
        use crate::turns::ReviewOp;
        use review_request::Op;
        let (pane, dir) = match self.git_target(&r.pane, &r.dir) {
            Ok(t) => t,
            Err((reason, msg)) => return Some(self.reject(req_id, reason, msg)),
        };
        let explicit_dir = !r.dir.is_empty();
        let base_of = |d: Option<DiffRequest>| -> crate::turns::Base {
            use crate::turns::Base;
            use diff_request::Base as B;
            match d.and_then(|d| d.base) {
                Some(B::Turn(n)) => Base::Turn(n),
                Some(B::SinceTurn(n)) => Base::SinceTurn(n),
                Some(B::Uncommitted(_)) => Base::Uncommitted,
                Some(B::Reference(x)) => Base::Ref(x),
                Some(B::LatestTurn(_)) | None => Base::LatestTurn,
            }
        };
        let op = match r.op {
            Some(Op::Send(s)) => {
                let Some(pane) = pane else {
                    return Some(self.reject(req_id, Reason::Invalid, tr!("要指定 --pane")));
                };
                return self.start_send(conn, req_id, pane, dir, explicit_dir, s.no_submit);
            }
            Some(Op::CancelSend(_)) => {
                let Some(pane) = pane else {
                    return Some(self.reject(req_id, Reason::Invalid, tr!("要指定 --pane")));
                };
                let message = if self.pending_sends.remove(&pane).is_some() {
                    tr!("已取消")
                } else {
                    tr!("没有排队中的发送")
                };
                self.git_job(GitJob::Review {
                    conn: Some(conn),
                    req_id,
                    pane: Some(pane),
                    dir,
                    explicit_dir,
                    op: ReviewOp::List,
                    agent_working: false,
                    intent: ReviewIntent::Reply {
                        message: Some(message.into()),
                    },
                });
                return None;
            }
            Some(Op::List(_)) | None => ReviewOp::List,
            Some(Op::Annotate(a)) => {
                use review_scope::Kind;
                let scope = match a.scope.and_then(|s| s.kind) {
                    Some(Kind::Line(n)) => crate::review::Scope::Line(n),
                    Some(Kind::Lines(l)) => crate::review::Scope::Lines(l.start, l.end),
                    Some(Kind::File(_)) | None => crate::review::Scope::File,
                };
                ReviewOp::Annotate {
                    path: a.path,
                    scope,
                    text: a.text,
                    base: base_of(a.base),
                }
            }
            Some(Op::Edit(e)) => ReviewOp::Edit {
                id: e.id,
                text: e.text,
            },
            Some(Op::Remove(x)) => ReviewOp::Remove { id: x.id },
            Some(Op::Resolve(x)) => ReviewOp::Resolve {
                id: x.id,
                resolved: x.resolved,
            },
            Some(Op::Revert(x)) => ReviewOp::Revert {
                base: base_of(x.base),
                path: x.path,
                hunk: x.hunk.unwrap_or_default(),
                hunk_index: x.hunk_index,
                check_only: x.check_only,
            },
            Some(Op::Undo(_)) => ReviewOp::Undo,
        };
        let agent_working = pane
            .as_deref()
            .is_some_and(|p| self.agent_state(p) == AgentState::Working);
        self.git_job(GitJob::Review {
            conn: Some(conn),
            req_id,
            pane,
            dir,
            explicit_dir,
            op,
            agent_working,
            intent: ReviewIntent::Reply { message: None },
        });
        None
    }

    /// `berth agent explain`（S5d）。
    fn explain(&self, id: String) -> term_proto::msg::ExplainReply {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        let refusal = self.deliverable(&id).err().unwrap_or_default();
        let mut out = term_proto::msg::ExplainReply {
            refusal,
            ..Default::default()
        };
        if let Some(rt) = self.panes.get(&id) {
            let (status, seen) = (rt.agent.status(), rt.agent.evidence(Instant::now()));
            (out.state, out.kind, out.source) = (status.state, status.kind, status.source);
            match seen.rule {
                Some((rule, ago)) => {
                    out.rule = rule.code().into();
                    out.why = rule.why().into();
                    out.decided_ms_ago = ms(ago);
                }
                None => out.why = tr!("还没有收到过任何信号").into(),
            }
            out.heard = ["hook", "osc7501", "osc9"]
                .into_iter()
                .zip(seen.heard)
                .filter_map(|(source, heard)| {
                    let (what, ago) = heard?;
                    Some(term_proto::msg::Heard {
                        source: source.into(),
                        what,
                        ms_ago: ms(ago),
                    })
                })
                .collect();
            out.waiting = u32::try_from(seen.waiting).unwrap_or(u32::MAX);
            out.recheck_ms = seen.recheck.map(ms);
            out.foreground = rt
                .root_pid
                .and_then(crate::procs::foreground_name)
                .map(|name| name.chars().filter(|c| !c.is_control()).take(64).collect())
                .unwrap_or_default();
            out.bracketed_paste = rt
                .term
                .as_ref()
                .is_some_and(|t| term_core::TermEngine::modes(&t.term).bracketed_paste);
        }
        out.pane = id;
        out
    }

    /// Compose 框（S5d）：检查与写入在这一步里做完，中间状态不会变。agent 正在干活时也发：它自己会排队或插进这一轮。
    /// 远程控制网页的「补一句话」：与 Compose 同一个检查与写入。
    pub(crate) fn prompt_for_web(&mut self, p: &term_proto::msg::PromptRequest) -> response::Resp {
        // 网页不等（它自己看状态）。
        let p = term_proto::msg::PromptRequest {
            wait: false,
            ..p.clone()
        };
        self.on_prompt(0, 0, &p)
            .unwrap_or_else(|| response::Resp::Prompt(Default::default()))
    }

    /// 把话交给 pane 里的 agent。`wait`：登记一个等待者，这一轮做完（或超时）再回复——返回 None。
    fn on_prompt(
        &mut self,
        conn: u64,
        req_id: u64,
        p: &term_proto::msg::PromptRequest,
    ) -> Option<response::Resp> {
        let resp = self.prompt_now(req_id, p);
        if !p.wait || !matches!(resp, response::Resp::Prompt(_)) {
            return Some(resp);
        }
        let id = self.find(&p.pane).ok()?;
        let turn = self.panes.get(&id).map_or(0, |rt| rt.agent.status().turn);
        let ms = if p.timeout_ms == 0 {
            600_000
        } else {
            p.timeout_ms
        };
        self.prompt_waiters.push(PromptWaiter {
            conn,
            req_id,
            pane: id,
            turn,
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(u64::from(ms)));
            let f: Cont = Box::new(move |d: &mut Daemon| d.prompt_timed_out(conn, req_id));
            let _ = tx.send(ToDaemon::Continue(f));
        });
        None
    }

    /// 等的这一轮做完了没有：回合号往前走了、agent 不在干活（完成、出错、停下来等确认）——回复。
    fn check_prompt_waiters(&mut self, id: &str) {
        if !self.prompt_waiters.iter().any(|w| w.pane == id) {
            return;
        }
        let Some(st) = self.panes.get(id).map(|rt| rt.agent.status()) else {
            return;
        };
        let state = AgentState::try_from(st.state).unwrap_or(AgentState::None);
        if state == AgentState::Working {
            return;
        }
        let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.prompt_waiters)
            .into_iter()
            .partition(|w| w.pane == id && st.turn > w.turn);
        self.prompt_waiters = rest;
        for w in done {
            self.answer_prompt_waiter(&w, false);
        }
    }

    /// 等太久了：照样回复（`timed_out`），带上现在的状态和最后几行。
    fn prompt_timed_out(&mut self, conn: u64, req_id: u64) {
        let Some(at) = self
            .prompt_waiters
            .iter()
            .position(|w| w.conn == conn && w.req_id == req_id)
        else {
            return;
        };
        let w = self.prompt_waiters.remove(at);
        self.answer_prompt_waiter(&w, true);
    }

    fn answer_prompt_waiter(&mut self, w: &PromptWaiter, timed_out: bool) {
        let (turn, state, tail) = match self.panes.get(&w.pane) {
            Some(rt) => {
                let st = rt.agent.status();
                let tail = rt.term.as_ref().map(|t| t.capture(20)).unwrap_or_default();
                (st.turn, st.state, tail)
            }
            None => (0, AgentState::None as i32, String::new()),
        };
        let resp = Some(response::Resp::Prompt(term_proto::msg::PromptReply {
            turn,
            state,
            tail,
            timed_out,
        }));
        self.send(
            w.conn,
            Frame::Response(Response {
                req_id: w.req_id,
                resp,
            }),
        );
    }

    fn prompt_now(&mut self, req_id: u64, p: &term_proto::msg::PromptRequest) -> response::Resp {
        if p.text.len() > MAX_PROMPT {
            return self.reject(req_id, Reason::Invalid, tr!("文字太长（最多 256 KiB）"));
        }
        if p.text.trim().is_empty() {
            return self.reject(req_id, Reason::Invalid, tr!("没有内容"));
        }
        let id = match self.find(&p.pane) {
            Ok(id) => id,
            Err((reason, message)) => return self.reject(req_id, reason, message),
        };
        match self.deliverable(&id) {
            Err(why) => return self.reject(req_id, Reason::Busy, why),
            // 要等这一轮：agent 正停着等你确认时送进去只会被当成对确认的回答。
            Ok(AgentState::Blocked) if p.wait => {
                return self.reject(
                    req_id,
                    Reason::Busy,
                    tr!("agent 正在等你确认，先处理它再送"),
                );
            }
            Ok(_) => {}
        }
        // Chat pane：话交给 ACP（「只放进输入框」就放进它的输入框）。
        if self.chats.contains_key(&id) {
            match p.no_submit {
                true => self.chat_input(&id, Some(pane_input::Event::Paste(p.text.clone()))),
                false => {
                    self.chat_say(&id, &p.text);
                }
            }
            return response::Resp::Prompt(term_proto::msg::PromptReply::default());
        }
        if !self.write_paste(&id, &p.text, !p.no_submit) {
            return self.reject(req_id, Reason::Busy, tr!("pane 还没有接上"));
        }
        response::Resp::Prompt(term_proto::msg::PromptReply::default())
    }

    /// `dir` 底下的文件名单。不占 git 线程（那里还有 agent 在等快照）：自己一个线程，git 卡住也只耽误这一个请求。
    fn list_files(&mut self, conn: u64, req_id: u64, dir: PathBuf) {
        // 断了的网络盘上 git 会卡到时限：别攒出一堆。
        if self.listing >= MAX_LISTING {
            let resp = self.reject(req_id, Reason::Busy, tr!("还有几份文件名单没取完"));
            let resp = Some(resp);
            return self.send(conn, Frame::Response(Response { req_id, resp }));
        }
        self.listing += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let found = berth_git::Git::probe()
                .and_then(|git| berth_git::list_files(&git, &dir, MAX_FILES, MAX_FILES_BYTES));
            let cont: Cont = Box::new(move |d: &mut Daemon| {
                d.listing -= 1;
                let resp = match found {
                    Ok((paths, truncated)) => {
                        response::Resp::Files(term_proto::msg::FilesReply { paths, truncated })
                    }
                    Err(e) => d.reject(req_id, Reason::Unsupported, e.to_string()),
                };
                d.send(
                    conn,
                    Frame::Response(Response {
                        req_id,
                        resp: Some(resp),
                    }),
                );
            });
            let _ = tx.send(ToDaemon::Continue(cont));
        });
    }

    fn put_file(&self, conn: u64, req_id: u64, data: Vec<u8>) {
        let (tx, dir) = (self.tx.clone(), self.paths.data_dir.clone());
        std::thread::spawn(move || {
            let saved = crate::attached::put(&dir, &data);
            let cont: Cont = Box::new(move |d: &mut Daemon| {
                let resp = match saved {
                    Ok(path) => response::Resp::PutFile(term_proto::msg::PutFileReply {
                        path: path.to_string_lossy().into_owned(),
                    }),
                    Err(why) => d.reject(req_id, Reason::Invalid, why),
                };
                let resp = Some(resp);
                d.send(conn, Frame::Response(Response { req_id, resp }));
            });
            let _ = tx.send(ToDaemon::Continue(cont));
        });
    }

    /// 按轮标注（在 git 线程上算）。
    fn blame(
        &self,
        conn: u64,
        req_id: u64,
        pane: String,
        dir: PathBuf,
        b: term_proto::msg::BlameRequest,
    ) {
        self.git_job(crate::gitwork::GitJob::Call(Box::new(move |engine| {
            let found = engine.shadow_of(&pane, &dir).map_err(|e| e.to_string());
            let lines = found.and_then(|s| {
                // 绝对路径换成相对 worktree 根的；相对的本来就是。不许跑出 worktree。
                // 根是规范化过的：父目录也规范化（cwd 经过符号链接时），文件名本身不动。
                let root = std::path::Path::new(&s.worktree().root);
                let path = std::path::Path::new(&b.path);
                let path = match (path.is_absolute(), path.parent(), path.file_name()) {
                    (true, Some(dir), Some(name)) => dir
                        .canonicalize()
                        .map_or(path.to_path_buf(), |d| d.join(name)),
                    _ => path.to_path_buf(),
                };
                let rel = match path.is_absolute() {
                    true => path
                        .strip_prefix(root)
                        .map_err(|_| tr!("文件不在这个 worktree 里"))?,
                    false => path.as_path(),
                };
                let plain = |c: std::path::Component| matches!(c, std::path::Component::Normal(_));
                let rel = rel
                    .to_str()
                    .filter(|r| !r.is_empty() && !r.contains(char::is_control))
                    .filter(|_| rel.components().all(plain))
                    .ok_or(tr!("要给 worktree 里的一个文件"))?;
                let upto = (b.turn > 0).then_some(b.turn);
                let head = Some(b.head.as_str()).filter(|h| !h.is_empty());
                let origins = s.blame(&pane, rel, upto, head).map_err(|e| e.to_string())?;
                let code = |o: &berth_git::Origin| match o {
                    berth_git::Origin::Outside => 0,
                    berth_git::Origin::Turn(n) => i64::try_from(*n).unwrap_or(i64::MAX),
                    berth_git::Origin::Unknown => -1,
                };
                Ok::<_, String>(origins.iter().map(code).collect())
            });
            Box::new(move |d: &mut Daemon| {
                let resp = match lines {
                    Ok(lines) => response::Resp::Blame(term_proto::msg::BlameReply { lines }),
                    Err(why) => d.reject(req_id, Reason::Invalid, why),
                };
                let resp = Some(resp);
                d.send(conn, Frame::Response(Response { req_id, resp }));
            })
        })));
    }

    /// 能不能现在把多行文字安全地交给这个 pane（规格 5.4）：Err 是给用户看的原因。
    /// pane 里的 agent 不在了：会话结束了、没检测到 agent，或者前台回到了 shell。
    pub(crate) fn agent_left(&self, pane: &str) -> bool {
        if self.chats.contains_key(pane) {
            return self.chat_ended(pane);
        }
        let Some(rt) = self.panes.get(pane) else {
            return true;
        };
        let shell = rt
            .root_pid
            .and_then(crate::procs::foreground_name)
            .is_some_and(|n| is_shell(&n));
        self.agent_state(pane) == AgentState::None || self.sessions_ended.contains(pane) || shell
    }

    pub(crate) fn deliverable(&self, pane: &str) -> Result<AgentState, String> {
        // Chat pane：没有终端，话直接交给 ACP。
        if let Some(ready) = self.chat_ready(pane) {
            return ready.map(|()| self.agent_state(pane));
        }
        let alive = self.state.pane(pane).is_some_and(|r| r.alive);
        let rt = self.panes.get(pane).filter(|_| alive);
        let Some(rt) = rt else {
            return Err(tr!("pane 已经不在了").into());
        };
        if rt.sleeping {
            return Err(tr!("pane 正在休眠").into());
        }
        let state = self.agent_state(pane);
        // agent 的会话已经结束（SessionEnd 之后还没开始新的）：pane 里多半回到了 shell（审查 C1）。
        if state == AgentState::None || self.sessions_ended.contains(pane) {
            return Err(tr!("这个 pane 里没有检测到 agent").into());
        }
        // 前台是 shell（agent 崩了没发 SessionEnd、或已经退出）：粘进去会被当成命令执行。
        let name = rt.root_pid.and_then(crate::procs::foreground_name);
        if let Some(name) = name.as_deref().filter(|n| is_shell(n)) {
            return Err(tr!(
                "pane 的前台是 shell（{name}），不是 agent：不发送，免得被当成命令执行",
                name = name
            ));
        }
        // 连到别处的程序：前台一直是它，里面是 agent 还是 shell 只能看对面说的。报完状态之后又出来了提示符，就是 shell。
        if rt.prompted && name.as_deref().is_some_and(is_gateway) {
            return Err(
                tr!("那边又出来了提示符，agent 可能已经退出：不发送，免得被当成命令执行").into(),
            );
        }
        let bracketed = rt
            .term
            .as_ref()
            .is_some_and(|t| term_core::TermEngine::modes(&t.term).bracketed_paste);
        if !bracketed {
            return Err(tr!("这个程序没有开启括号粘贴，没法安全地粘贴多行文字").into());
        }
        // 程序自己说在等的也算，不管仲裁听的是谁：按错回车就是替用户答了。
        let asking = rt.term.as_ref().is_some_and(|t| t.term.status_blocked());
        if state == AgentState::Blocked || asking || self.feeds.waiting(pane) {
            return Err(tr!("agent 正在等你回答，先处理它").into());
        }
        Ok(state)
    }

    fn start_send(
        &mut self,
        conn: u64,
        req_id: u64,
        pane: String,
        dir: PathBuf,
        explicit_dir: bool,
        no_submit: bool,
    ) -> Option<response::Resp> {
        use crate::gitwork::{GitJob, ReviewIntent};
        use crate::turns::ReviewOp;
        let state = match self.deliverable(&pane) {
            Ok(s) => s,
            Err(why) => return Some(self.reject(req_id, Reason::Busy, why)),
        };
        if state == AgentState::Working {
            return Some(self.queue_send(pane, dir, explicit_dir, no_submit));
        }
        self.git_job(GitJob::Review {
            conn: Some(conn),
            req_id,
            pane: Some(pane.clone()),
            dir,
            explicit_dir,
            op: ReviewOp::Compose,
            agent_working: false,
            intent: ReviewIntent::Deliver {
                pane: pane.clone(),
                no_submit,
            },
        });
        self.delivering.insert(pane);
        None
    }

    /// 排队：等 agent 空闲再投递（投递时才组装内容）。返回给请求方的回复。
    fn queue_send(
        &mut self,
        pane: String,
        dir: PathBuf,
        explicit_dir: bool,
        no_submit: bool,
    ) -> response::Resp {
        let seq = self.next_send_seq;
        self.next_send_seq += 1;
        self.pending_sends.insert(
            pane.clone(),
            PendingSend {
                dir,
                explicit_dir,
                no_submit,
                seq,
            },
        );
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SEND_QUEUE_TIMEOUT).await;
            let _ = tx.send(ToDaemon::SendExpire { pane, seq });
        });
        response::Resp::Review(ReviewReply {
            pending_send: true,
            message: tr!("已排队，等 agent 空闲后发送").into(),
            ..Default::default()
        })
    }

    /// 一轮结束了：配置打开了 agent 总结、这轮的提问还没总结过，就在后台让 agent 的命令行起个名字（pane 命名规格 3.4）。
    fn maybe_summarize(&mut self, pane: &str) {
        let state = self.agent_state(pane);
        // agent 退出了：它的总结不再代表这个 pane（之后可能在跑 vim），回到程序标题。
        if matches!(state, AgentState::Idle | AgentState::None) {
            if let Some(rt) = self.panes.get_mut(pane) {
                rt.named_from = None;
            }
            if self.state.pane(pane).is_some_and(|r| !r.summary.is_empty()) {
                self.update(pane, |r| r.summary.clear());
            }
            return;
        }
        if !self.config.naming_summarize || state != AgentState::Done {
            return;
        }
        let Some(rt) = self.panes.get_mut(pane) else {
            return;
        };
        let Some(prompt) = rt.agent.prompt().map(str::to_string) else {
            return;
        };
        if rt.naming || rt.named_from.as_deref() == Some(prompt.as_str()) {
            return;
        }
        rt.naming = true;
        // 同一轮的提问只试一次：失败了也不反复调模型。
        rt.named_from = Some(prompt.clone());
        let command = self.config.naming_command.clone();
        let tx = self.tx.clone();
        let pane = pane.to_string();
        std::thread::spawn(move || {
            let name = crate::naming::summarize(&command, &prompt);
            let cont: Cont = Box::new(move |d: &mut Daemon| {
                if let Some(rt) = d.panes.get_mut(&pane) {
                    rt.naming = false;
                }
                if let Some(name) = name {
                    d.update(&pane, |r| r.summary = name);
                }
                // 跑的时候又结束了一轮（提问不同）：接着总结新的。
                d.maybe_summarize(&pane);
            });
            let _ = tx.send(ToDaemon::Continue(cont));
        });
    }

    /// agent 的状态变了：有排队的发送、而它现在空闲 / 完成 / 出错，就投递。
    fn maybe_deliver(&mut self, pane: &str) {
        use crate::gitwork::{GitJob, ReviewIntent};
        use crate::turns::ReviewOp;
        // 编排刚往里粘过一段、agent 还没接手：等它接手（P4 K）。
        if !self.pending_sends.contains_key(pane) || self.tasks_pasting(pane) {
            return;
        }
        if !matches!(
            self.agent_state(pane),
            AgentState::Idle | AgentState::Done | AgentState::Error
        ) {
            return;
        }
        let Some(p) = self.pending_sends.remove(pane) else {
            return;
        };
        self.git_job(GitJob::Review {
            conn: None,
            req_id: 0,
            pane: Some(pane.to_string()),
            dir: p.dir,
            explicit_dir: p.explicit_dir,
            op: ReviewOp::Compose,
            agent_working: false,
            intent: ReviewIntent::Deliver {
                pane: pane.to_string(),
                no_submit: p.no_submit,
            },
        });
        self.delivering.insert(pane.to_string());
    }

    /// 以括号粘贴写进 pane，再另起一次写入发回车。
    pub(crate) fn write_paste(&self, pane: &str, text: &str, submit: bool) -> bool {
        let Some(rt) = self.panes.get(pane) else {
            return false;
        };
        let (Some(io), Some(term)) = (&rt.io, &rt.term) else {
            return false;
        };
        io.write(term.term.encode_paste(text));
        if submit {
            io.write(b"\r".to_vec());
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn review_done(
        &mut self,
        conn: Option<u64>,
        req_id: u64,
        pane: Option<String>,
        dir: PathBuf,
        explicit_dir: bool,
        result: Result<crate::turns::ReviewOutcome, Rejected>,
        intent: crate::gitwork::ReviewIntent,
    ) {
        use crate::gitwork::{GitJob, ReviewIntent};
        use crate::turns::ReviewOp;
        let reply = |d: &Self, resp: response::Resp| {
            if let Some(c) = conn {
                d.send(
                    c,
                    Frame::Response(Response {
                        req_id,
                        resp: Some(resp),
                    }),
                );
            }
        };
        if let ReviewIntent::Deliver { pane, .. } = &intent {
            self.delivering.remove(pane);
            self.idle_since.remove(pane);
        }
        let mut outcome = match result {
            Ok(o) => o,
            Err(mut e) => {
                e.epoch = self.state.epoch();
                reply(self, response::Resp::Error(e));
                return;
            }
        };
        if outcome.changed {
            let change = self.state.review_changed(&outcome.reply.root);
            self.commit(Some(change));
        }
        match intent {
            ReviewIntent::Reply { message } => {
                if let Some(m) = message {
                    outcome.reply.message = m;
                }
                outcome.reply.pending_send = pane
                    .as_deref()
                    .is_some_and(|p| self.pending_sends.contains_key(p));
                reply(self, response::Resp::Review(outcome.reply));
            }
            ReviewIntent::Deliver {
                pane: target,
                no_submit,
            } => {
                let Some(batch) = outcome.batch else {
                    reply(
                        self,
                        self.reject(req_id, Reason::Busy, tr!("没有要发送的批注")),
                    );
                    return;
                };
                // 组装期间状态可能变了：再检查一次。
                match self.deliverable(&target) {
                    Err(why) => {
                        reply(self, self.reject(req_id, Reason::Busy, why));
                        return;
                    }
                    // agent 又开始跑了：重新排队，不往一个正在跑的 agent 里粘（审查 I2）。
                    Ok(AgentState::Working) => {
                        let resp = self.queue_send(target, dir, explicit_dir, no_submit);
                        reply(self, resp);
                        return;
                    }
                    Ok(_) => {}
                }
                if !self.write_paste(&target, &batch.text, !no_submit) {
                    reply(
                        self,
                        self.reject(req_id, Reason::Busy, tr!("pane 已经不在了")),
                    );
                    return;
                }
                self.git_job(GitJob::Review {
                    conn,
                    req_id,
                    pane: Some(target),
                    dir,
                    explicit_dir,
                    op: ReviewOp::MarkSent {
                        batch,
                        at_ms: now_unix_ms(),
                    },
                    agent_working: false,
                    intent: ReviewIntent::Reply {
                        message: Some(tr!("已发送").into()),
                    },
                });
            }
        }
    }

    /// diff / turns 请求指的是哪个 pane、哪个目录。pane 还在：目录默认是它当前所在的目录；
    /// pane 已经不在但给了目录：按原样用（看一个已关闭的 pane 留下的回合）。
    pub(crate) fn git_target(
        &self,
        pane: &str,
        dir: &str,
    ) -> Result<(Option<String>, PathBuf), (Reason, String)> {
        if pane.is_empty() {
            if dir.is_empty() {
                return Err((Reason::Invalid, tr!("要指定 --pane").into()));
            }
            return Ok((None, PathBuf::from(dir)));
        }
        match self.find(pane) {
            Ok(id) => {
                let d = if dir.is_empty() {
                    self.pane_dir(&id, None)
                } else {
                    PathBuf::from(dir)
                };
                Ok((Some(id), d))
            }
            Err(_) if !dir.is_empty() => Ok((Some(pane.to_string()), PathBuf::from(dir))),
            Err(e) => Err(e),
        }
    }

    fn on_input(&mut self, input: PaneInput) {
        let Ok(id) = self.state.find(&input.pane) else {
            return;
        };
        // Chat pane：键是给输入框的。
        if self.chats.contains_key(&id) {
            return self.chat_input(&id, input.event);
        }
        let Some(rt) = self.panes.get_mut(&id) else {
            return;
        };
        // 恢复出来的 pane：用户已经自己打字了，不再替他打那一行。鼠标、焦点不算。
        let typed = match &input.event {
            Some(pane_input::Event::Mouse(_) | pane_input::Event::Focus(_)) | None => false,
            Some(_) => true,
        };
        if typed {
            rt.type_line = None;
            rt.wake |= rt.sleeping;
        }
        self.idle_since.remove(&id);
        let (Some(io), Some(term)) = (&rt.io, rt.term.as_mut()) else {
            return;
        };
        let bytes = match input.event {
            Some(pane_input::Event::Text(t)) => t.into_bytes(),
            Some(pane_input::Event::Raw(b)) => b,
            Some(pane_input::Event::Paste(t)) => term.term.encode_paste(&t),
            Some(pane_input::Event::Key(k)) => match to_term_key(&k) {
                Some(ev) => term.term.encode_key(&ev),
                None => return,
            },
            // 鼠标：程序开了鼠标上报才有字节；没开的话这个事件不归程序（丢掉）。
            Some(pane_input::Event::Mouse(m)) => {
                match to_term_mouse(&m).and_then(|ev| term.term.encode_mouse(&ev)) {
                    Some(bytes) => bytes,
                    None => return,
                }
            }
            // 焦点：程序开了焦点上报（`?1004`）才有字节。
            Some(pane_input::Event::Focus(focused)) => match term.term.encode_focus(focused) {
                Some(bytes) => bytes,
                None => return,
            },
            None => return,
        };
        // 松开事件、legacy 下的修饰键等编码出来是空的：不写。
        if bytes.is_empty() {
            return;
        }
        // 太大的一次输入（粘贴了几十 MB）：不写——持有进程的输入缓冲会溢出、断开 daemon。
        if !input_fits(bytes.len()) {
            log::warn!(
                "pane {id}: input of {} bytes refused (max {MAX_INPUT})",
                bytes.len()
            );
            return;
        }
        io.write(bytes);
    }

    /// 连接断开：结束它的 attach、删掉它的所有订阅。
    fn forget_conn(&mut self, conn: u64) {
        self.end_attach(conn, None);
        self.peer_pids.remove(&conn);
        self.wires.remove(&conn);
        self.conn_kinds.remove(&conn);
        self.wt.claimed.remove(&conn);
        self.focus.remove(&conn);
        // 挂着的 `berth hook --wait` 断开了（Claude 自己的提示先被回答、超时杀掉）：卡片收起。
        let gone = self.feeds.take_conn(conn);
        self.feed_close(gone, "withdrawn");
        for rt in self.panes.values_mut() {
            rt.screen.subs.remove(&conn);
        }
        if self.image_conns.remove(&conn) {
            self.refresh_images();
        }
    }

    /// 图片该不该开着：有能画图的客户端连着、并且知道单元格多大。状态变了就开关，关的时候图都清掉。
    /// Windows 上不开：ConPTY 会不会把图片命令原样送过来还没有验证过。
    fn refresh_images(&mut self) {
        let wanted = !self.image_conns.is_empty();
        let (cell, files) = (self.cell, self.image_files);
        let mut changed = Vec::new();
        for (id, rt) in &mut self.panes {
            let Some(term) = rt.term.as_mut() else {
                continue;
            };
            if term.cell == (0, 0) && cell != (0, 0) {
                term.cell = cell;
                term.term.set_cell_pixels(cell.0, cell.1);
                if let (Some(io), None) = (&rt.io, rt.attach) {
                    io.set_cell_pixels(cell.0, cell.1);
                }
            }
            let on = wanted && term.cell != (0, 0);
            if on == term.images.is_some() {
                continue;
            }
            term.images = on.then(|| crate::images::PaneImages::new(files));
            let host = term
                .images
                .clone()
                .map(|i| Box::new(i) as Box<dyn term_core::graphics::ImageHost>);
            term.term
                .set_image_host(host, term_core::graphics::DEFAULT_IMAGE_QUOTA);
            changed.push(id.clone());
        }
        for id in changed {
            self.flush_pane(&id);
        }
    }

    /// 窗口取一张图的一块字节。图已经不在了也要答：窗口在等。
    fn on_image_fetch(&mut self, conn: u64, f: ImageFetch) {
        let image = self.state.find(&f.pane).ok().and_then(|id| {
            self.panes
                .get(&id)?
                .term
                .as_ref()?
                .images
                .as_ref()?
                .get(f.handle)
        });
        let mut reply = ImageData {
            pane: f.pane,
            handle: f.handle,
            ..Default::default()
        };
        if let Some(image) = image {
            use term_core::graphics::ImageFormat as Kernel;
            reply.format = match image.format {
                Kernel::Rgb => ImageFormat::Rgb,
                Kernel::Rgba => ImageFormat::Rgba,
                Kernel::Png => ImageFormat::Png,
            } as i32;
            (reply.width, reply.height) = (image.width, image.height);
            reply.total = image.data.len() as u64;
            // 越界的偏移：从末尾起，就是没有字节。
            let start = usize::try_from(f.offset)
                .unwrap_or(usize::MAX)
                .min(image.data.len());
            let end = image.data.len().min(start + IMAGE_CHUNK);
            reply.offset = start as u64;
            reply.bytes = image.data[start..end].to_vec();
        }
        self.send_bulk(conn, Frame::ImageData(reply));
    }

    /// 窗口翻看历史。每个请求都要答一条：窗口在等。
    fn on_history_fetch(&mut self, conn: u64, f: HistoryFetch) {
        let term = self
            .state
            .find(&f.pane)
            .ok()
            .and_then(|id| self.panes.get(&id)?.term.as_ref());
        let reply = match term {
            Some(term) => term_proto::screen::history_rows(&f.pane, &term.term, &f),
            None => HistoryRows {
                pane: f.pane,
                ..Default::default()
            },
        };
        self.send_bulk(conn, Frame::HistoryRows(reply));
    }

    /// 有 pane 可能在跑东西：转起「每 10 秒扫一次」的链条（已经在转就不动）。
    fn ports_watch(&mut self) {
        if !self.port_scan.ticking {
            self.port_scan.ticking = true;
            self.port_tick_later();
        }
    }

    fn port_tick_later(&self) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PORT_TICK).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(|d: &mut Daemon| d.port_tick())));
        });
    }

    /// 有命令在跑就扫，接着等下一次；都歇着了链条就停，等下一个命令开始。
    fn port_tick(&mut self) {
        if self.panes.values().any(|rt| rt.busy && rt.io.is_some()) {
            self.scan_ports();
            self.port_tick_later();
        } else {
            self.port_scan.ticking = false;
        }
    }

    /// 命令开始了：过 1、3、10 秒各扫一次（服务起来要时间），之后有命令在跑就每 10 秒一次。
    /// 程序可以不停地发「命令开始」：只挪开始的时刻，任何时候只有一条等着的链条。
    fn ports_command_started(&mut self) {
        let chain = self.port_scan.started.is_none();
        self.port_scan.started = Some(Instant::now());
        if chain {
            self.port_burst_later(Duration::from_secs(PORT_AFTER_START[0]));
        }
        self.ports_watch();
    }

    fn port_burst_later(&self, after: Duration) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(|d: &mut Daemon| {
                d.port_burst()
            })));
        });
    }

    /// 「开始后 1、3、10 秒」到了一个：扫，再等下一个（按最近一次开始算）。
    fn port_burst(&mut self) {
        let Some(started) = self.port_scan.started else {
            return;
        };
        let since = started.elapsed();
        // 还没到第一个（期间又有命令开始）：等到它。
        let next = PORT_AFTER_START
            .iter()
            .map(|s| Duration::from_secs(*s))
            .find(|at| *at > since + Duration::from_millis(100));
        if since + Duration::from_millis(100) >= Duration::from_secs(PORT_AFTER_START[0]) {
            self.scan_ports();
        }
        match next {
            Some(at) => self.port_burst_later(at - since),
            None => self.port_scan.started = None,
        }
    }

    /// 扫一次本机的监听端口，按父进程链归到 pane（在别的线程里扫，扫完回来更新）。
    fn scan_ports(&mut self) {
        if self.port_scan.running {
            self.port_scan.again = true;
            return;
        }
        self.port_scan.running = true;
        // 只算还连着的：退出了的 pane，它的 pid 可能已经给了别的进程。
        let roots: HashMap<u32, String> = self
            .panes
            .iter()
            .filter(|(_, rt)| rt.io.is_some())
            .filter_map(|(id, rt)| rt.root_pid.map(|p| (p, id.clone())))
            .collect();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let found = tokio::task::spawn_blocking(move || pane_ports(&roots))
                .await
                .unwrap_or_default();
            let done: Cont = Box::new(move |d: &mut Daemon| d.ports_found(found));
            let _ = tx.send(ToDaemon::Continue(done));
        });
    }

    fn ports_found(&mut self, mut found: HashMap<String, Vec<term_proto::msg::ListenPort>>) {
        self.port_scan.running = false;
        let ids: Vec<String> = self.panes.keys().cloned().collect();
        for id in ids {
            let ports = found.remove(&id).unwrap_or_default();
            if self.state.pane(&id).is_some_and(|r| r.ports != ports) {
                self.update(&id, |r| r.ports = ports);
            }
        }
        if std::mem::take(&mut self.port_scan.again) {
            self.scan_ports();
        }
    }

    /// `berth open`（S6d）：交给正显示这个 pane 的窗口，没有就交给随便一个窗口；窗口按链接的规矩判断。
    /// 一个窗口都没有：告诉调用方，它自己处理。
    fn on_open(&mut self, o: term_proto::msg::OpenRequest) -> response::Resp {
        // 太长的、带控制字符的不是正常的链接。
        if o.url.len() > 8192 || o.url.chars().any(char::is_control) {
            return response::Resp::Open(term_proto::msg::OpenReply { delivered: false });
        }
        let pane = self.find(&o.pane).unwrap_or_default();
        let apps = |want: &dyn Fn(u64, &str) -> bool| -> Option<u64> {
            self.focus
                .iter()
                .filter(|(c, p)| self.conn_kinds.get(c) == Some(&ClientKind::App) && want(**c, p))
                .map(|(c, _)| *c)
                .min()
        };
        let to = apps(&|_, p| !pane.is_empty() && p == pane.as_str()).or_else(|| {
            apps(&|_, _| true).or_else(|| {
                self.conn_kinds
                    .iter()
                    .filter(|(_, k)| **k == ClientKind::App)
                    .map(|(c, _)| *c)
                    .min()
            })
        });
        let Some(conn) = to else {
            return response::Resp::Open(term_proto::msg::OpenReply { delivered: false });
        };
        self.send(
            conn,
            Frame::OpenUrl(term_proto::msg::OpenUrl {
                pane: pane.clone(),
                url: o.url,
            }),
        );
        response::Resp::Open(term_proto::msg::OpenReply { delivered: true })
    }

    /// pane 里的程序要写剪贴板（OSC 52）。只有它正显示在有焦点的窗口里才转过去：后台的 pane 不能悄悄改
    /// 用户的剪贴板。太频繁的丢掉。丢掉的只记一句，不记内容。
    fn on_clipboard(&mut self, id: &str, selection: term_core::ClipboardSelection, data: Vec<u8>) {
        // 空的是「清空剪贴板」的请求；不是文字的没法写。
        let Some(text) = String::from_utf8(data).ok().filter(|t| !t.is_empty()) else {
            return;
        };
        let viewers: Vec<u64> = self
            .focus
            .iter()
            .filter(|(conn, pane)| {
                pane.as_str() == id && self.conn_kinds.get(conn) == Some(&ClientKind::App)
            })
            .map(|(conn, _)| *conn)
            .collect();
        let allowed = !viewers.is_empty()
            && self
                .panes
                .get_mut(id)
                .is_some_and(|rt| rt.clipboard.take(Instant::now()));
        if !allowed {
            // 用 debug：程序可以一直发，默认级别的话日志会被它写满磁盘。
            log::debug!("pane {id}: clipboard write refused");
            return;
        }
        for conn in viewers {
            let f = Frame::ClipboardWrite(ClipboardWrite {
                pane: id.to_string(),
                text: text.clone(),
                primary: selection == term_core::ClipboardSelection::Primary,
            });
            self.send(conn, f);
        }
    }

    /// 窗口要复制一块选区。每个请求都要答一条。
    fn on_text_fetch(&mut self, conn: u64, f: TextFetch) {
        let term = self
            .state
            .find(&f.pane)
            .ok()
            .and_then(|id| self.panes.get(&id)?.term.as_ref());
        let reply = match term {
            Some(term) => term_proto::screen::selection_text(&f.pane, &term.term, &f),
            None => TextData {
                pane: f.pane,
                ..Default::default()
            },
        };
        self.send_bulk(conn, Frame::TextData(reply));
    }

    fn on_find(&mut self, conn: u64, f: FindFetch) {
        let term = self
            .state
            .find(&f.pane)
            .ok()
            .and_then(|id| self.panes.get(&id)?.term.as_ref());
        let reply = match term {
            Some(term) => term_proto::screen::find_hits(&f.pane, &term.term, &f),
            None => FindHits {
                pane: f.pane,
                id: f.id,
                from: f.end,
                ..Default::default()
            },
        };
        self.send_bulk(conn, Frame::FindHits(reply));
    }

    fn on_command_fetch(&mut self, conn: u64, f: CommandFetch) {
        let term = self
            .state
            .find(&f.pane)
            .ok()
            .and_then(|id| self.panes.get(&id)?.term.as_ref());
        let reply = match term {
            Some(term) => term_proto::screen::command_info(&f.pane, &term.term, &f),
            None => CommandInfo {
                pane: f.pane,
                ..Default::default()
            },
        };
        self.send_bulk(conn, Frame::CommandInfo(reply));
    }

    /// 发一条窗口要来的大块数据（图片、历史、选区文本）。正常的窗口收到一块才要下一块；只要不读的断开，
    /// 别让它把内存占满。
    fn send_bulk(&mut self, conn: u64, f: Frame) {
        let n = f.bulk_bytes();
        if let Some(wire) = self.wires.get(&conn)
            && wire.bulk_bytes.fetch_add(n, Ordering::Relaxed) + n > MAX_QUEUED_BULK_BYTES
        {
            self.slow.borrow_mut().push(conn);
            return;
        }
        self.send(conn, f);
    }

    fn on_subscribe(&mut self, conn: u64, s: Subscribe) {
        let Ok(id) = self.state.find(&s.pane) else {
            return;
        };
        let Some(rt) = self.panes.get_mut(&id) else {
            return;
        };
        if s.unsubscribe {
            rt.screen.subs.remove(&conn);
            return;
        }
        // 正在停的时候有人来看：停好了马上醒。
        rt.wake |= rt.sleeping;
        self.idle_since.remove(&id);
        if s.images && self.image_conns.insert(conn) {
            self.refresh_images();
        }
        let Some(rt) = self.panes.get_mut(&id) else {
            return;
        };
        // 订阅的一方说了它的主题色：程序查询颜色（OSC 10 / 11 / 12）时答用户实际看到的。
        // 几个订阅者主题不同时以最后说的为准。
        if let (Some(theme), Some(term)) = (&s.theme, rt.term.as_mut()) {
            let rgb = |v: u32| ((v >> 16) as u8, (v >> 8) as u8, v as u8);
            term.term
                .set_default_colors(rgb(theme.fg), rgb(theme.bg), rgb(theme.cursor));
        }
        // 重复订阅：seq 继续递增，下一帧改为快照（S1b 计划 1 Global Constraints）。
        rt.screen
            .subs
            .entry(conn)
            .or_insert_with(Subscription::new)
            .force_snapshot();
        self.send_screen(&id, conn, None);
    }

    /// 一块新输出之后：输出计数加 1，按节流广播 `PaneActivity`、推送屏幕。
    fn after_output(&mut self, id: &str) {
        let now = Instant::now();
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        rt.screen.out_seq += 1;
        let (syncing, ends) = rt.term.as_ref().map_or((false, 0), |t| {
            (t.term.modes().synchronized_output, t.term.sync_ends())
        });
        let ended = ends != rt.screen.sync_ends_seen;
        rt.screen.sync_ends_seen = ends;
        rt.screen.sync_since = sync_since_after(rt.screen.sync_since, syncing, ended, now);
        rt.screen.activity_pending = true;
        self.screen_check(id, now);
        self.on_tick_at(id, now);
    }

    /// 读屏幕兜底（N12）：前台是认得的 agent CLI、又没有 hook 和 OSC 7501 时，每半秒看一眼屏幕底部；
    /// 输出停下之后再看一次（防抖要连着两次一样）。
    fn screen_check(&mut self, id: &str, now: Instant) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.agent.hooked(now) || rt.agent.heard_osc() {
            return;
        }
        if rt.screen_seen.is_some_and(|at| now < at + SCREEN_EVERY) {
            return;
        }
        rt.screen_seen = Some(now);
        let names = rt
            .root_pid
            .map(crate::procs::foreground_programs)
            .unwrap_or_default();
        let Some(program) = names
            .into_iter()
            .find(|n| crate::screen_rules::covers(n, &self.agent_rules))
        else {
            return;
        };
        let tail = rt.term.as_ref().map(|t| t.capture(12)).unwrap_or_default();
        let g = crate::screen_rules::guess(&program, &tail, &self.agent_rules);
        let Some(g) = rt.screen_guess.feed(g) else {
            // 还没连着两次：过一会儿再看（输出可能已经停了）。
            self.schedule_tick(id, now + SCREEN_EVERY);
            return;
        };
        // 干完活回到等输入：算这一轮做完了。
        let state = match (g, rt.agent.status().state) {
            (crate::screen_rules::Guess::Idle, s)
                if s == AgentState::Working as i32 || s == AgentState::Blocked as i32 =>
            {
                AgentState::Done
            }
            (g, _) => g.state(),
        };
        if rt
            .agent
            .apply(crate::agent::Signal::Screen(state), now, now_unix_ms())
        {
            self.publish_status(id, true);
        }
    }

    fn on_tick(&mut self, id: &str) {
        if let Some(rt) = self.panes.get_mut(id) {
            rt.screen.tick_at = None;
        }
        let now = Instant::now();
        self.agent_tick(id, now);
        self.screen_check(id, now);
        self.publish_cwd(id, now);
        self.on_tick_at(id, now);
    }

    /// 到了 `now`：该发的 `PaneActivity` 与屏幕发掉，没到时间的排一个 `Tick`。
    fn on_tick_at(&mut self, id: &str, now: Instant) {
        let Some(rt) = self.panes.get(id) else {
            return;
        };
        let mut next: Option<Instant> = None;
        if rt.screen.activity_pending {
            match rt.screen.last_activity {
                Some(last) if now < last + ACTIVITY_INTERVAL => {
                    next = Some(last + ACTIVITY_INTERVAL);
                }
                _ => self.broadcast_activity(id, now),
            }
        }
        let Some(rt) = self.panes.get(id) else {
            return;
        };
        if !rt.screen.subs.is_empty() {
            match flush_at(now, rt.screen.last_flush, rt.screen.sync_since) {
                FlushAt::Now => self.flush_pane(id),
                FlushAt::At(at) => next = Some(next.map_or(at, |n| n.min(at))),
            }
        }
        if let Some(at) = next {
            self.schedule_tick(id, at);
        }
    }

    fn broadcast_activity(&mut self, id: &str, now: Instant) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        rt.screen.activity_pending = false;
        rt.screen.last_activity = Some(now);
        let frame = Frame::PaneActivity(PaneActivity {
            pane: id.to_string(),
            out_seq: rt.screen.out_seq,
        });
        let targets: Vec<u64> = self
            .conns
            .keys()
            .copied()
            .filter(|c| !self.is_attacher(*c))
            .collect();
        for conn in targets {
            self.send(conn, frame.clone());
        }
    }

    /// 在 `at` 发一个 `Tick`；已经排了更早的就不再排。
    fn schedule_tick(&mut self, id: &str, at: Instant) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.screen.tick_at.is_some_and(|t| t <= at) {
            return;
        }
        rt.screen.tick_at = Some(at);
        let tx = self.tx.clone();
        let pane = id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep_until(at.into()).await;
            let _ = tx.send(ToDaemon::Tick { pane });
        });
    }

    /// 立即给这个 pane 的所有订阅推送一次（不看节流）。
    fn flush_pane(&mut self, id: &str) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        rt.screen.last_flush = Some(Instant::now());
        let conns: Vec<u64> = rt.screen.subs.keys().copied().collect();
        // 几个窗口看着同一个 pane：整屏只编码一次，各订阅只和自己上次发的比。
        let shared = (conns.len() > 1)
            .then(|| {
                rt.term
                    .as_ref()
                    .map(|t| term_proto::screen::frame_state(&t.term))
            })
            .flatten();
        for conn in conns {
            self.send_screen(id, conn, shared.as_ref());
        }
    }

    /// 按背压策略给一个订阅发下一帧（S1b 规格 5.3）。
    fn send_screen(
        &mut self,
        id: &str,
        conn: u64,
        shared: Option<&term_proto::screen::FrameState>,
    ) {
        let Some(out) = self.conns.get(&conn) else {
            return;
        };
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        let (Some(term), Some(sub)) = (rt.term.as_ref(), rt.screen.subs.get_mut(&conn)) else {
            return;
        };
        let queued = self.wires.get(&conn).map(|w| w.bulk_bytes.clone());
        let now_queued = queued.as_ref().map_or(0, |q| q.load(Ordering::Relaxed));
        let lag = match send_policy(out.capacity(), CONN_QUEUE, now_queued, sub.lagging) {
            SendPolicy::Lag => true,
            policy => {
                if policy == SendPolicy::Recover {
                    sub.lagging = false;
                    sub.force_snapshot();
                }
                let update = match shared {
                    Some(state) => term_proto::screen::next_update_with(id, &term.term, state, sub),
                    None => next_update(id, &term.term, sub),
                };
                match update {
                    Some(update) => {
                        let frame = match update {
                            Update::Snapshot(s) => Frame::ScreenSnapshot(s),
                            Update::Delta(d) => Frame::ScreenDelta(d),
                        };
                        // 先记上排着的字节（写端写出去时减掉）；没排进去的退回来。
                        let n = frame.queued_bytes();
                        if let Some(q) = &queued {
                            q.fetch_add(n, Ordering::Relaxed);
                        }
                        let full = matches!(out.try_send(frame), Err(TrySendError::Full(_)));
                        if full && let Some(q) = &queued {
                            q.fetch_sub(n, Ordering::Relaxed);
                        }
                        full
                    }
                    None => false,
                }
            }
        };
        if lag {
            self.lag_conn(conn);
        }
    }

    /// 连接的队列不够了：它的所有订阅一起落后，各自过一会儿再看能不能恢复。
    fn lag_conn(&mut self, conn: u64) {
        let retry = Instant::now() + FRAME_INTERVAL * 4;
        let ids: Vec<String> = self
            .panes
            .iter_mut()
            .filter_map(|(id, rt)| {
                let sub = rt.screen.subs.get_mut(&conn)?;
                if !sub.lagging {
                    log::info!("pane {id}: conn {conn} is behind; pausing screen updates");
                }
                sub.lagging = true;
                Some(id.clone())
            })
            .collect();
        for id in ids {
            self.schedule_tick(&id, retry);
        }
    }

    fn on_resize(&mut self, conn: u64, r: PaneResize) {
        let Ok(id) = self.state.find(&r.pane) else {
            return;
        };
        // 有 attach 端时只有它能改尺寸（规格 5.5：attach 端是 size_owner）。
        if self
            .panes
            .get(&id)
            .and_then(|rt| rt.attach)
            .is_some_and(|a| a != conn)
        {
            log::debug!("pane {id}: resize from conn {conn} ignored while attached");
            return;
        }
        let (Ok(cols), Ok(rows)) = (u16::try_from(r.cols), u16::try_from(r.rows)) else {
            return;
        };
        if cols == 0 || rows == 0 {
            return;
        }
        if self.chats.contains_key(&id) {
            return self.chat_resize(&id, cols, rows);
        }
        if let Some(rt) = self.panes.get_mut(&id)
            && let (Some(io), Some(term)) = (&rt.io, rt.term.as_mut())
        {
            term.term.resize(cols, rows);
            // 窗口告诉了单元格多大：程序问文字区的像素大小（`CSI 14 t` / `16 t`）时用。
            if let (Ok(w), Ok(h)) = (u16::try_from(r.cell_width), u16::try_from(r.cell_height))
                && w > 0
                && h > 0
            {
                self.cell = (w, h);
                if term.cell != (w, h) {
                    term.cell = (w, h);
                    term.term.set_cell_pixels(w, h);
                    io.set_cell_pixels(w, h);
                }
            }
            io.resize(cols, rows);
        }
        self.refresh_images();
        // 尺寸变了：订阅端下一帧是新尺寸的快照。
        self.flush_pane(&id);
        self.update(&id, |rec| {
            rec.cols = cols;
            rec.rows = rows;
        });
    }
}

/// 本机的监听端口按 pane 分好：同一个端口（IPv4、IPv6 各一个）只留一个，按端口号排，每个 pane 最多 `MAX_PORTS` 个。
fn pane_ports(roots: &HashMap<u32, String>) -> HashMap<String, Vec<term_proto::msg::ListenPort>> {
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut out: HashMap<String, Vec<term_proto::msg::ListenPort>> = HashMap::new();
    // 父进程一次读全（Windows 上每问一个就是一次全系统快照）。
    let parents = crate::procs::parent_map();
    let parent = |p: u32| match &parents {
        Some(m) => m.get(&p).copied(),
        None => crate::procs::parent_pid(p),
    };
    for l in crate::ports::listeners() {
        let Some(pane) = crate::procs::owner_pane(l.pid, roots, parent) else {
            continue;
        };
        let name = names
            .entry(l.pid)
            .or_insert_with(|| crate::procs::process_name(l.pid).unwrap_or_default())
            .clone();
        out.entry(pane.clone())
            .or_default()
            .push(term_proto::msg::ListenPort {
                port: u32::from(l.port),
                addr: l.addr.to_string(),
                name,
            });
    }
    for ports in out.values_mut() {
        // IPv4 在前：显示的地址用它。
        ports.sort_by(|a, b| {
            (a.port, a.addr.contains(':'), &a.addr).cmp(&(b.port, b.addr.contains(':'), &b.addr))
        });
        ports.dedup_by_key(|p| p.port);
        ports.truncate(MAX_PORTS);
    }
    out
}

/// 名字、标签只用来显示：去掉控制字符与改书写方向的字符，最多 80 个字。
fn clean_name(text: &str) -> String {
    let bidi = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.trim()
        .chars()
        .filter(|c| !c.is_control() && !bidi(*c))
        .take(80)
        .collect()
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;

    #[test]
    fn a_few_writes_in_a_row_then_one_a_second() {
        let (mut q, t) = (ClipboardQuota::default(), Instant::now());
        let ms = |n| t + Duration::from_millis(n);
        let taken = (0..20).filter(|n| q.take(ms(n * 10))).count();
        assert_eq!(taken, 5);
        assert!(!q.take(ms(900)) && q.take(ms(1100)) && !q.take(ms(1200)));
        // 歇久了：又能连着几次，不会越攒越多。
        let taken = (0..20).filter(|n| q.take(ms(60_000 + n))).count();
        assert_eq!(taken, 5);
    }
}

/// 读屏幕兜底多久看一次。
const SCREEN_EVERY: Duration = Duration::from_millis(500);

/// 一个在等 agent 做完这一轮的请求：哪条连接、哪个请求、哪个 pane、送进去时的回合号。
pub(crate) struct PromptWaiter {
    conn: u64,
    req_id: u64,
    pane: String,
    turn: u64,
}

/// daemon 的运行计数：处理过多少条消息、排着多少条、上次问以来最慢的一条、上次存检查点花了多久。
pub(crate) struct RunStats {
    pub started: Instant,
    pub handled: u64,
    pub inbound: usize,
    pub slowest: (Duration, String),
    /// 上次存检查点花了多少毫秒（后台线程写）。
    pub checkpoint: Arc<std::sync::atomic::AtomicU64>,
}

impl Default for RunStats {
    fn default() -> Self {
        RunStats {
            started: Instant::now(),
            handled: 0,
            inbound: 0,
            slowest: (Duration::ZERO, String::new()),
            checkpoint: Default::default(),
        }
    }
}

/// 处理一条消息超过多久打一条警告（daemon 线程卡住了：所有 pane 的输入、画面都在等）。
const SLOW_MESSAGE: Duration = Duration::from_millis(50);

impl RunStats {
    fn note(&mut self, kind: MsgLabel, took: Duration) {
        self.handled += 1;
        if took >= SLOW_MESSAGE {
            log::warn!("daemon thread busy {took:?} on {kind}");
        }
        if took > self.slowest.0 {
            self.slowest = (took, kind.to_string());
        }
    }
}

/// 一条消息是什么（计时用；不拷贝内容）。
#[derive(Clone, Copy)]
pub(crate) enum MsgLabel {
    Frame(term_proto::frame::FrameKind),
    Other(&'static str),
}

impl std::fmt::Display for MsgLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MsgLabel::Frame(k) => write!(f, "Frame({k:?})"),
            MsgLabel::Other(s) => f.write_str(s),
        }
    }
}

impl ToDaemon {
    pub(crate) fn label(&self) -> MsgLabel {
        MsgLabel::Other(match self {
            ToDaemon::Frame { frame, .. } => return MsgLabel::Frame(frame.kind()),
            ToDaemon::Continue(_) => "Continue",
            ToDaemon::Connect { .. } => "Connect",
            ToDaemon::Disconnect { .. } => "Disconnect",
            ToDaemon::Pane { .. } => "Pane",
            ToDaemon::CloseExpire { .. } => "CloseExpire",
            ToDaemon::NewPane { .. } => "NewPane",
            ToDaemon::HolderStarted { .. } => "HolderStarted",
            ToDaemon::FeedExpire { .. } => "FeedExpire",
            ToDaemon::GitDone { .. } => "GitDone",
            ToDaemon::GitWait { .. } => "GitWait",
            ToDaemon::GitReply { .. } => "GitReply",
            ToDaemon::GitMaintain => "GitMaintain",
            ToDaemon::ReviewDone { .. } => "ReviewDone",
            ToDaemon::SendExpire { .. } => "SendExpire",
            ToDaemon::Reconnected { .. } => "Reconnected",
            ToDaemon::Reconnect { .. } => "Reconnect",
            ToDaemon::Spawned { .. } => "Spawned",
            ToDaemon::Tick { .. } => "Tick",
        })
    }
}

impl Daemon {
    /// 运行状况；最慢的那条读过就清（下次报的是这之后的）。
    fn stats_reply(&mut self) -> term_proto::msg::StatsReply {
        let lagging: std::collections::HashSet<u64> = self
            .panes
            .values()
            .flat_map(|rt| {
                rt.screen
                    .subs
                    .iter()
                    .filter(|(_, s)| s.lagging)
                    .map(|(c, _)| *c)
            })
            .collect();
        let pane_stats = self
            .panes
            .iter()
            .filter_map(|(id, rt)| {
                let st = term_core::TermEngine::scrollback(&rt.term.as_ref()?.term);
                Some(term_proto::msg::PaneStats {
                    pane: id.clone(),
                    history_bytes: st.bytes as u64,
                    history_limit: st.limit as u64,
                    subscribers: rt.screen.subs.len() as u32,
                })
            })
            .collect();
        let (slow, kind) =
            std::mem::replace(&mut self.run_stats.slowest, (Duration::ZERO, String::new()));
        term_proto::msg::StatsReply {
            version: env!("CARGO_PKG_VERSION").into(),
            uptime_s: self.run_stats.started.elapsed().as_secs(),
            panes: self.panes.len() as u32,
            conns: self.conns.len() as u32,
            lagging_conns: lagging.len() as u32,
            handled: self.run_stats.handled,
            inbound_queue: self.run_stats.inbound as u64,
            slowest_ms: slow.as_millis().min(u128::from(u32::MAX)) as u32,
            slowest_kind: kind,
            checkpoint_ms: self
                .run_stats
                .checkpoint
                .load(Ordering::Relaxed)
                .min(u64::from(u32::MAX)) as u32,
            pane_stats,
        }
    }
}

/// 历史总量超了 `budget`（0 = 不限）：哪些 pane 砍到多少。只砍没人在看的，大的先砍，每个砍一半，
/// 够了就停（正看着的不动）。`panes`：(pane, 历史字节, 有窗口在看)。
fn budget_plan(panes: &[(String, usize, bool)], budget: usize) -> Vec<(String, usize)> {
    let mut total: usize = panes.iter().map(|p| p.1).sum();
    if budget == 0 || total <= budget {
        return Vec::new();
    }
    let mut cold: Vec<&(String, usize, bool)> = panes.iter().filter(|p| !p.2).collect();
    cold.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut plan = Vec::new();
    for (id, bytes, _) in cold {
        if total <= budget {
            break;
        }
        let target = bytes / 2;
        total -= bytes - target;
        plan.push((id.clone(), target));
    }
    plan
}

/// 一次输入最多多少字节（持有进程的输入缓冲 8 MiB，留一半余量）。
const MAX_INPUT: usize = 4 * 1024 * 1024;

fn input_fits(len: usize) -> bool {
    len <= MAX_INPUT
}

/// 下一块输出从 `offset` 开始、期望从 `next` 开始：中间丢了多少字节（接得上、重放旧的都是 None）。
fn output_gap(next: u64, offset: u64) -> Option<u64> {
    offset.checked_sub(next).filter(|n| *n > 0)
}

/// 输出缺口的提示：整屏重置（RIS），再一行暗色的说明。
fn gap_notice(lost: u64) -> Vec<u8> {
    format!(
        "\x1bc\x1b[2m[Berth] {}\x1b[0m\r\n",
        tr!(
            "daemon 停着时这里的输出太多，丢了 {n} 字节；程序会重画",
            n = lost
        )
    )
    .into_bytes()
}

#[cfg(test)]
mod gap_tests {
    use super::*;

    /// 接回持有进程时，它从缓冲开头续传、中间丢了字节：认出缺口多大；接得上的、重复的不算。
    #[test]
    fn output_gap_is_detected() {
        assert_eq!(output_gap(100, 100), None);
        assert_eq!(output_gap(100, 50), None, "重放已经喂过的");
        assert_eq!(output_gap(100, 4196), Some(4096));
        assert_eq!(output_gap(0, 0), None);
    }

    /// 历史总量超了预算：先砍没人看的、再砍占得多的，每个砍一半，直到不超。
    #[test]
    fn history_budget_trims_cold_panes_first() {
        let mib = 1 << 20;
        let panes = vec![
            ("hot".to_string(), 100 * mib, true),
            ("cold-small".to_string(), 50 * mib, false),
            ("cold-big".to_string(), 300 * mib, false),
        ];
        assert!(budget_plan(&panes, 600 * mib).is_empty());
        let plan = budget_plan(&panes, 300 * mib);
        assert_eq!(plan, vec![("cold-big".to_string(), 150 * mib)]);
        let plan = budget_plan(&panes, 200 * mib);
        assert_eq!(
            plan,
            vec![
                ("cold-big".to_string(), 150 * mib),
                ("cold-small".to_string(), 25 * mib)
            ]
        );
        assert!(budget_plan(&panes, 0).is_empty(), "0 = no budget");
    }

    /// 一次输入（粘贴）最多 4 MiB：再大持有进程的输入缓冲会溢出、断开 daemon。
    #[test]
    fn huge_input_is_refused() {
        assert!(input_fits(4 * 1024 * 1024));
        assert!(!input_fits(4 * 1024 * 1024 + 1));
    }

    /// 缺口提示：先整屏重置，再一行说明丢了多少。
    #[test]
    fn gap_notice_resets_then_explains() {
        let n = gap_notice(4096);
        assert!(n.starts_with(b"\x1bc"));
        assert!(String::from_utf8_lossy(&n).contains("4096"));
    }
}
