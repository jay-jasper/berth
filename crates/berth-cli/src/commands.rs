//! 子命令的实现。

use berth_i18n::tr;
use std::ffi::OsString;
use std::io::Read;
use std::time::Duration;

use berth_client::client::{Client, ClientError};
use berth_client::paths::Paths;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::command_reply::Reply;
use term_proto::msg::{
    AgentBlockedKind, AgentState, ClientKind, ClosePane, EnvVar, MarkSeen, NewPane, Notify,
    NotifyTest, PaneStatus, Reason, SetTitle, SleepPane, StatusSource, UndoClose, WakePane,
    pane_input,
};

use crate::cli::{Cmd, DaemonCmd, InboxCmd, LayoutCmd, PaneCmd, RemoteCmd, SkillCmd};
use crate::tty;
use berth_client::launch;

/// 退出码（docs/10 第 4 节的 S1 子集）。
pub mod exit {
    pub const ERROR: i32 = 1;
    pub const USAGE: i32 = 2;
    /// 冲突（pane 已有 attach 端）。
    pub const CONFLICT: i32 = 3;
    pub const NOT_FOUND: i32 = 4;
    /// daemon 不可达或协议版本不兼容。
    pub const UNREACHABLE: i32 = 5;
    /// 等到时限也没等到（`--wait`）。
    pub const TIMEOUT: i32 = 6;
    /// agent 正停着等用户确认（`pane prompt` 不送）。
    pub const BLOCKED: i32 = 9;
}

#[derive(Debug)]
pub struct Fail {
    pub code: i32,
    pub msg: String,
}

impl Fail {
    pub fn new(msg: impl Into<String>) -> Fail {
        Fail {
            code: exit::ERROR,
            msg: msg.into(),
        }
    }

    pub fn usage(msg: impl Into<String>) -> Fail {
        Fail {
            code: exit::USAGE,
            msg: msg.into(),
        }
    }

    pub fn unreachable(msg: impl Into<String>) -> Fail {
        Fail {
            code: exit::UNREACHABLE,
            msg: msg.into(),
        }
    }
}

/// daemon 拒绝的原因 → 退出码（docs/10 第 4 节）。
pub fn exit_for(reason: Reason) -> i32 {
    match reason {
        Reason::NotFound => exit::NOT_FOUND,
        Reason::Busy => exit::CONFLICT,
        Reason::AgentBlocked => exit::BLOCKED,
        _ => exit::ERROR,
    }
}

impl From<ClientError> for Fail {
    fn from(e: ClientError) -> Fail {
        let code = match &e {
            ClientError::Rejected { reason, .. } => exit_for(*reason),
            ClientError::Connect(_) | ClientError::Closed | ClientError::Refused(_) => {
                exit::UNREACHABLE
            }
            _ => exit::ERROR,
        };
        Fail {
            code,
            msg: match e {
                ClientError::Rejected { message, .. } => message,
                other => other.to_string(),
            },
        }
    }
}

pub fn reply(r: term_proto::msg::CommandReply) -> Result<String, Fail> {
    match r.reply {
        Some(Reply::Ack(a)) => Ok(a.pane),
        Some(Reply::Rejected(x)) => Err(ClientError::Rejected {
            reason: Reason::try_from(x.reason).unwrap_or(Reason::Unknown),
            message: x.message,
        }
        .into()),
        None => Err(Fail::new("empty reply")),
    }
}

/// 连上 daemon，不在时自动拉起。
pub fn connect(paths: &Paths) -> Result<Client, Fail> {
    launch::ensure_daemon(paths).map_err(Fail::unreachable)
}

/// `berth daemon proxy --stdio`（S6e）：stdin/stdout 与本机 daemon 的 socket 之间原样搬字节，不解析帧。
/// 任何一边关了就退出（SSH 断了，proxy 跟着走；daemon 与 pane 照常跑）。
fn proxy(paths: &Paths, no_start: bool) -> Result<(), Fail> {
    use std::io::{Read, Write};
    // 确保 daemon 在跑（这条连接马上就放掉）；`--no-start`：没在跑就报错退出。
    if !no_start {
        drop(connect(paths)?);
    }
    let socket = paths
        .daemon_socket()
        .map_err(|e| Fail::new(tr!("socket：{e}", e = e)))?;
    let stream =
        std::sync::Arc::new(berth_client::client::connect_stream(&socket).map_err(|e| {
            // 看着的那头（侧栏）会隔一会儿再试：别用「找不到文件」之类听起来再试也没用的话。
            match no_start {
                true => Fail::new(tr!("berthd 没在运行")),
                false => Fail::new(tr!("连不上 berthd：{e}", e = e)),
            }
        })?);
    // 退出码：一边正常读到结尾是 0；读写出错（daemon 没了、管道坏了）是 1。
    let up = stream.clone();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 64 * 1024];
        let code = loop {
            match stdin.read(&mut buf) {
                Ok(0) => break 0,
                Err(_) => break 1,
                Ok(n) => {
                    if (&*up).write_all(&buf[..n]).is_err() {
                        break 1;
                    }
                }
            }
        };
        // 客户端那头走了：整个 proxy 结束（daemon 看到连接断开）。
        std::process::exit(code);
    });
    let mut stdout = std::io::stdout().lock();
    let mut buf = [0u8; 64 * 1024];
    let code = loop {
        match (&*stream).read(&mut buf) {
            Ok(0) => break 0,
            Err(_) => break 1,
            Ok(n) => {
                if stdout
                    .write_all(&buf[..n])
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break 1;
                }
            }
        }
    };
    std::process::exit(code);
}

fn daemon(action: DaemonCmd, paths: &Paths) -> Result<(), Fail> {
    match action {
        DaemonCmd::Proxy { no_start, .. } => proxy(paths, no_start),
        DaemonCmd::Start => {
            if Client::connect(paths, ClientKind::Cli).is_ok() {
                println!("{}", tr!("berthd 已在运行"));
                return Ok(());
            }
            connect(paths)?;
            println!("{}", tr!("berthd 已启动"));
            Ok(())
        }
        DaemonCmd::Stop => {
            let Ok(mut c) = Client::connect(paths, ClientKind::Cli) else {
                println!("{}", tr!("berthd 未在运行"));
                return Ok(());
            };
            reply(c.command(Command::StopDaemon(term_proto::msg::StopDaemon {}))?)?;
            drop(c);
            // 等旧 daemon 真正退出（实例锁可以拿到）：socket 先关，锁在它收尾后才释放，
            // 只看 socket 的话紧接着的 `daemon start` 会撞上锁。
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !launch::lock_free(paths) {
                if std::time::Instant::now() >= deadline {
                    return Err(Fail::new(tr!("berthd 没有在 5 秒内退出")));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("{}", tr!("berthd 已停止（pane 里的进程继续运行）"));
            Ok(())
        }
        DaemonCmd::Stats { json } => {
            let mut c = Client::connect(paths, ClientKind::Cli)?;
            let s = match c.request(
                term_proto::msg::request::Req::Stats(term_proto::msg::StatsRequest {}),
                Duration::from_secs(10),
            )? {
                term_proto::msg::response::Resp::Stats(s) => s,
                term_proto::msg::response::Resp::Error(e) => return Err(Fail::new(e.message)),
                _ => return Err(Fail::new(tr!("意外的响应"))),
            };
            if json {
                let panes: Vec<_> = s
                    .pane_stats
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "pane": p.pane,
                            "history_bytes": p.history_bytes,
                            "history_limit": p.history_limit,
                            "subscribers": p.subscribers,
                        })
                    })
                    .collect();
                crate::json::emit(serde_json::json!({
                    "version": s.version,
                    "uptime_s": s.uptime_s,
                    "panes": s.panes,
                    "conns": s.conns,
                    "lagging_conns": s.lagging_conns,
                    "handled": s.handled,
                    "inbound_queue": s.inbound_queue,
                    "slowest_ms": s.slowest_ms,
                    "slowest_kind": s.slowest_kind,
                    "checkpoint_ms": s.checkpoint_ms,
                    "pane_stats": panes,
                }));
            } else {
                print!("{}", crate::doctor::stats_text(&s));
            }
            Ok(())
        }
        DaemonCmd::Status { json } => {
            let client = Client::connect(paths, ClientKind::Cli).ok();
            let launch = std::fs::read_to_string(launch::launch_file(paths))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let pid = std::fs::read_to_string(paths.run_dir.join("berthd.pid"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok());
            let socket = paths.daemon_socket().unwrap_or_default();
            let log = launch::log_file(paths).display().to_string();
            let running = client.is_some();
            if json {
                crate::json::emit(serde_json::json!({
                    "running": running,
                    "pid": if running { pid } else { None },
                    "instance": client.as_ref().map(|c| c.snapshot().instance.clone()),
                    "panes": client.as_ref().map(|c| c.snapshot().panes.len()),
                    "socket": socket,
                    "log": log,
                    "launch": launch,
                }));
            } else if let Some(c) = &client {
                println!("{}", tr!("berthd 正在运行"));
                if let Some(pid) = pid {
                    println!("  pid      {pid}");
                }
                println!("  instance {}", c.snapshot().instance);
                println!("  panes    {}", c.snapshot().panes.len());
                println!("  socket   {socket}");
                println!("  log      {log}");
                if !launch.is_empty() {
                    let note = if (cfg!(target_os = "linux") && launch == "setsid")
                        || launch == "windows-job"
                    {
                        tr!("（随登录会话 / 终端关闭而结束）")
                    } else {
                        ""
                    };
                    println!("  launch   {launch}{note}");
                }
            } else {
                println!("{}", tr!("berthd 未在运行"));
                if let Some(reason) = launch.strip_prefix("failed: ") {
                    println!("{}", tr!("  上次启动失败：{reason}", reason = reason));
                }
            }
            if running {
                Ok(())
            } else {
                Err(Fail {
                    code: exit::ERROR,
                    msg: tr!("berthd 未在运行").into(),
                })
            }
        }
    }
}

fn parse_size(s: &str) -> Result<(u16, u16), Fail> {
    let bad = || Fail::usage(format!("尺寸应为 COLSxROWS：{s:?}"));
    let (c, r) = s.split_once(['x', 'X']).ok_or_else(bad)?;
    let (c, r) = (
        c.parse::<u16>().map_err(|_| bad())?,
        r.parse::<u16>().map_err(|_| bad())?,
    );
    if c == 0 || r == 0 {
        return Err(bad());
    }
    Ok((c, r))
}

fn parse_duration(s: &str) -> Result<Duration, Fail> {
    let bad = || Fail::usage(format!("时长应形如 500ms、2s：{s:?}"));
    if let Some(ms) = s.strip_suffix("ms") {
        return ms.parse().map(Duration::from_millis).map_err(|_| bad());
    }
    let secs = s.strip_suffix('s').unwrap_or(s);
    secs.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(Duration::from_secs_f64)
        .ok_or_else(bad)
}

fn parse_hex(s: &str) -> Result<Vec<u8>, Fail> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if !s.len().is_multiple_of(2) {
        return Err(Fail::usage(tr!("十六进制长度应为偶数")));
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16)
                .map_err(|_| Fail::usage(format!("不是十六进制：{s:?}")))
        })
        .collect()
}

fn os_bytes(s: OsString) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        s.into_vec()
    }
    #[cfg(windows)]
    {
        s.to_string_lossy().into_owned().into_bytes()
    }
}

fn state_name(s: &PaneStatus) -> &'static str {
    match AgentState::try_from(s.state).unwrap_or(AgentState::None) {
        AgentState::None => "none",
        AgentState::Idle => "idle",
        AgentState::Working => "working",
        AgentState::Done => "done",
        AgentState::Blocked => "blocked",
        AgentState::Error => "error",
    }
}

fn kind_name(s: &PaneStatus) -> Option<&'static str> {
    match AgentBlockedKind::try_from(s.kind).unwrap_or(AgentBlockedKind::Unspecified) {
        AgentBlockedKind::Unspecified => None,
        AgentBlockedKind::Permission => Some("permission"),
        AgentBlockedKind::Question => Some("question"),
        AgentBlockedKind::Auth => Some("auth"),
    }
}

/// `berth ls --json` 里每个 pane 的 `status`。
fn status_json(s: &PaneStatus) -> serde_json::Value {
    let source = match StatusSource::try_from(s.source).unwrap_or(StatusSource::Unknown) {
        StatusSource::Unknown => "unknown",
        StatusSource::Hook => "hook",
        StatusSource::Osc7501 => "osc7501",
        StatusSource::Osc9 => "osc9",
        StatusSource::Screen => "screen",
    };
    serde_json::json!({
        "state": state_name(s), "kind": kind_name(s), "msg": s.msg, "app": s.app,
        "source": source, "turn": s.turn, "seen_turn": s.seen_turn,
        "unread": s.turn > s.seen_turn,
    })
}

/// 人读的状态列：`working`、`blocked:permission`、`done •`（未读）。
fn agent_text(s: &PaneStatus) -> String {
    if s.state == AgentState::None as i32 {
        return String::new();
    }
    let mut t = state_name(s).to_string();
    if let Some(k) = kind_name(s) {
        t.push(':');
        t.push_str(k);
    }
    if s.turn > s.seen_turn {
        t.push_str(" •");
    }
    t
}

fn status_text(p: &term_proto::msg::PaneState) -> String {
    if p.asleep {
        "asleep".into()
    } else if p.alive {
        "alive".into()
    } else {
        match p.exit_code {
            Some(c) => format!("exited {c}"),
            None => "exited".into(),
        }
    }
}

pub fn run(cmd: Cmd, paths: &Paths) -> Result<(), Fail> {
    match cmd {
        Cmd::Ls { json, worktree } => {
            let only = match worktree {
                Some(w) => Some(crate::worktree::find(paths, &w)?.id),
                None => None,
            };
            let c = connect(paths)?;
            let panes: Vec<&term_proto::msg::PaneState> = c
                .snapshot()
                .panes
                .iter()
                .filter(|p| only.as_ref().is_none_or(|id| &p.worktree == id))
                .collect();
            if json {
                let list: Vec<serde_json::Value> = panes
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "id": p.id, "alive": p.alive, "asleep": p.asleep, "resume": p.resume, "exit_code": p.exit_code,
                            "cols": p.cols, "rows": p.rows, "attached": p.attached,
                            "argv": p.argv, "cwd": p.cwd, "title": p.title,
                            "name": p.name, "summary": p.summary,
                            "worktree": p.worktree,
                            "status": p.status.as_ref().map(status_json),
                        })
                    })
                    .collect();
                crate::json::emit(serde_json::json!({ "panes": list }));
            } else {
                for p in panes {
                    // 有名字时接在命令后面（起的 → 总结的 → 程序标题；后两样是外来的，去掉控制字符）。
                    let name: String = [&p.name, &p.summary, &p.title]
                        .into_iter()
                        .find(|n| !n.trim().is_empty())
                        .map(|n| {
                            let bidi = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
                            n.chars().filter(|c| !c.is_control() && !bidi(*c)).take(40).collect()
                        })
                        .unwrap_or_default();
                    let name = if name.is_empty() {
                        name
                    } else {
                        format!("  — {name}")
                    };
                    println!(
                        "{}  {}  {}  {}x{}  {}  {}{name}",
                        p.id,
                        status_text(p),
                        p.status.as_ref().map(agent_text).unwrap_or_default(),
                        p.cols,
                        p.rows,
                        if p.attached { "attached" } else { "-" },
                        p.argv.join(" ")
                    );
                }
            }
            Ok(())
        }
        Cmd::Pane { action } => pane(action, paths),
        Cmd::Daemon { action } => daemon(action, paths),
        Cmd::Cp { args } => crate::cp::run(&args),
        Cmd::Forward { name, port } => crate::remote::forward(&name, &port),
        Cmd::Remote {
            action: RemoteCmd::Install { name, from },
        } => crate::remote::install(&name, from),
        Cmd::Shim { .. } | Cmd::Hook { .. } => unreachable!("handled in main"),
        Cmd::Run {
            words,
            list,
            dir,
            yes,
            json,
        } => crate::run::run(
            crate::run::Args {
                words,
                list,
                dir,
                yes,
                json,
            },
            paths,
        ),
        Cmd::Task { action } => crate::task::run(paths, action),
        Cmd::Chat { action } => crate::chat::run(paths, action),
        Cmd::Prompt { action } => crate::prompt::run(paths, action),
        Cmd::Issue { action } => crate::issue::run(paths, action),
        Cmd::Try { action } => crate::tries::run(paths, action),
        Cmd::RemoteControl { action } => crate::remote_control::run(paths, action),
        Cmd::Browser {
            action,
            pane,
            snapshot,
            json,
        } => crate::browser::run(paths, action, pane, snapshot, json),
        Cmd::Layout { action } => match action {
            LayoutCmd::Save { name, dir } => crate::layout::save(paths, &name, dir),
            LayoutCmd::Open { name, dir } => crate::layout::open(paths, &name, dir),
            LayoutCmd::Ls => crate::layout::ls(paths),
            LayoutCmd::Rm { name } => crate::layout::rm(paths, &name),
        },
        Cmd::Doctor { save } => crate::doctor::run(paths, save),
        Cmd::Mcp => crate::mcp::run(paths),
        Cmd::Ai { action } => crate::ai::run(action),
        cmd @ (Cmd::AcpApi { .. } | Cmd::AcpClaude { .. }) => {
            crate::acp_api::run(acp_options(cmd).expect("matched above"))
        }
        Cmd::Pr {
            action: crate::cli::PrCmd::Fix { pane, wait },
        } => crate::pr::fix(paths, &pane, wait),
        Cmd::Schema { path } => {
            let root = <crate::cli::Cli as clap::CommandFactory>::command();
            let Some(cmd) = crate::schema::find(&root, &path) else {
                return Err(Fail::usage(tr!("没有这个命令：{c}", c = path.join(" "))));
            };
            println!("{}", crate::schema::describe(cmd));
            Ok(())
        }
        Cmd::Events { filter } => {
            // 没在跑就先拉起（和别的命令一样）。
            drop(connect(paths)?);
            crate::events::run(paths, &filter)
        }
        Cmd::Tab { action } => crate::tab::run(paths, action),
        Cmd::Workspace { action } => crate::tab::workspaces(paths, action),
        Cmd::Theme { action } => match action {
            crate::cli::ThemeCmd::Ls => crate::theme::ls(),
            crate::cli::ThemeCmd::Import { file } => crate::theme::import(&file),
        },
        Cmd::Style { action } => match action {
            crate::cli::StyleCmd::Ls => crate::style::ls(),
            crate::cli::StyleCmd::Import { file } => crate::style::import(&file),
            crate::cli::StyleCmd::Export { name, file } => {
                crate::style::export(&name, file.as_deref())
            }
        },
        Cmd::Update => {
            use berth_client::update::{CURRENT, PAGE, check};
            match check().map_err(|msg| Fail { code: 1, msg })? {
                Some(new) => println!(
                    "{}",
                    tr!(
                        "有新版本 {new}（现在是 {CURRENT}）\n下载：{PAGE}",
                        new = new,
                        CURRENT = CURRENT,
                        PAGE = PAGE
                    )
                ),
                None => println!("{}", tr!("没有比 {CURRENT} 更新的版本", CURRENT = CURRENT)),
            }
            Ok(())
        }
        Cmd::Skill {
            action: SkillCmd::Install { agent },
        } => {
            for f in crate::skill::install(agent.as_deref())? {
                println!("{}", f.display());
            }
            Ok(())
        }
        Cmd::Inbox {
            action: Some(action),
            ..
        } => {
            let (pane, unseen) = match action {
                InboxCmd::Read { pane } => (pane, false),
                InboxCmd::Unread { pane } => (pane, true),
            };
            let mut c = connect(paths)?;
            reply(c.command(Command::MarkSeen(MarkSeen { pane, unseen }))?)?;
            Ok(())
        }
        Cmd::Inbox {
            action: None,
            unread,
            json,
            follow,
        } => crate::inbox::list(paths, unread, json, follow),
        Cmd::Feed { action } => crate::feed::run(action, paths),
        Cmd::Diff {
            pane,
            dir,
            turn,
            since_turn,
            uncommitted,
            base,
            stat,
            json,
            worktree,
        } => {
            // --worktree：看那个目录的仓库；没说看什么就看未提交的改动。
            let (dir, uncommitted) = match worktree {
                Some(w) => {
                    let wt = crate::worktree::find(paths, &w)?;
                    let unspecified =
                        turn.is_none() && since_turn.is_none() && base.is_none() && pane.is_none();
                    (Some(wt.path), uncommitted || unspecified)
                }
                None => (dir, uncommitted),
            };
            crate::diff::diff(
                crate::diff::DiffArgs {
                    pane,
                    dir,
                    turn,
                    since_turn,
                    uncommitted,
                    base,
                    stat,
                    json,
                },
                paths,
            )
        }
        Cmd::Worktree { action } => crate::worktree::run(action, paths),
        Cmd::Repo { action } => crate::worktree::repo(action, paths),
        Cmd::Turns { pane, dir, json } => crate::diff::turns(pane, dir, json, paths),
        Cmd::Agent { action } => crate::agent::run(action, paths),
        Cmd::Open { urls } => crate::open::run(urls, paths),
        Cmd::Review { action } => crate::review::run(action, paths),
        Cmd::Notify {
            pane,
            title,
            body,
            test,
        } => {
            let pane = pane
                .or_else(|| std::env::var("BERTH_PANE_ID").ok())
                .unwrap_or_default();
            let mut c = connect(paths)?;
            if test {
                reply(c.command(Command::NotifyTest(NotifyTest { pane }))?)?;
                println!("{}", tr!("命令跑完了，退出码 0"));
                return Ok(());
            }
            reply(c.command(Command::Notify(Notify {
                pane,
                title: title.unwrap_or_default(),
                body: body.unwrap_or_default(),
            }))?)?;
            Ok(())
        }
        Cmd::ClaudeTeams { args } => crate::tmux::claude_teams(args, paths),
        Cmd::Tmux { args } => crate::tmux::run(args, paths),
        Cmd::Attach { .. } => unreachable!("handled in main"),
    }
}

fn pane(action: PaneCmd, paths: &Paths) -> Result<(), Fail> {
    let mut c = connect(paths)?;
    match action {
        PaneCmd::New {
            cwd,
            worktree,
            tab,
            size,
            cmd,
        } => {
            let (cols, rows) = match size {
                Some(s) => parse_size(&s)?,
                None => tty::size().unwrap_or((80, 24)),
            };
            let cwd = match cwd {
                Some(d) => d,
                None => {
                    std::env::current_dir().map_err(|e| Fail::new(tr!("当前目录：{e}", e = e)))?
                }
            };
            let env = std::env::vars_os()
                .map(|(k, v)| EnvVar {
                    key: os_bytes(k),
                    value: os_bytes(v),
                })
                .collect();
            let id = reply(
                c.command(Command::NewPane(NewPane {
                    tab: tab.unwrap_or_default(),
                    near: String::new(),
                    title: String::new(),
                    // daemon 按 id / 路径 / 分支名找，并以它的路径为 cwd。
                    worktree: worktree
                        .map(|w| crate::worktree::key(&w))
                        .unwrap_or_default(),
                    argv: cmd,
                    cwd: cwd.to_string_lossy().into_owned(),
                    cols: u32::from(cols),
                    rows: u32::from(rows),
                    env,
                }))?,
            )?;
            println!("{id}");
        }
        PaneCmd::UndoClose { pane } => {
            let pane = pane.unwrap_or_default();
            println!(
                "{}",
                reply(c.command(Command::UndoClose(UndoClose { pane }))?)?
            );
        }
        PaneCmd::Sleep { pane } => {
            reply(c.command(Command::SleepPane(SleepPane { pane }))?)?;
        }
        PaneCmd::Wake { pane } => {
            reply(c.command(Command::WakePane(WakePane { pane }))?)?;
        }
        PaneCmd::Rename { pane, name } => {
            let name = name.trim();
            if name.chars().count() > 80 || name.chars().any(char::is_control) {
                return Err(Fail::new(tr!("名字最多 80 个字，不能有控制字符")));
            }
            reply(c.command(Command::SetTitle(SetTitle {
                pane,
                title: name.to_string(),
            }))?)?;
        }
        PaneCmd::Close { pane, grace, undo } => {
            let grace = parse_duration(&grace)?;
            reply(c.command(Command::ClosePane(ClosePane {
                pane,
                grace_ms: u32::try_from(grace.as_millis()).unwrap_or(u32::MAX).max(1),
                undo,
            }))?)?;
        }
        PaneCmd::Prompt {
            pane,
            text,
            stdin,
            wait,
            timeout,
            json,
        } => {
            let text = match (text, stdin) {
                (Some(t), _) => t,
                (None, true) => {
                    let mut buf = String::new();
                    std::io::stdin()
                        .read_to_string(&mut buf)
                        .map_err(|e| Fail::new(tr!("标准输入：{e}", e = e)))?;
                    buf
                }
                (None, false) => return Err(Fail::usage(tr!("需要 --text 或 --stdin"))),
            };
            // 0 = 和 daemon 一样等 10 分钟。
            let timeout_ms = if timeout == 0 {
                600_000
            } else {
                timeout.saturating_mul(1000)
            };
            let req = term_proto::msg::request::Req::Prompt(term_proto::msg::PromptRequest {
                pane,
                text,
                no_submit: false,
                wait,
                timeout_ms,
            });
            // 等的话，请求本身多给 10 秒（daemon 到点会先回复「没等到」）。
            let limit = Duration::from_millis(u64::from(timeout_ms) + 10_000);
            let r = match connect(paths)?
                .request(req, if wait { limit } else { Duration::from_secs(10) })?
            {
                term_proto::msg::response::Resp::Prompt(r) => r,
                term_proto::msg::response::Resp::Error(e) => {
                    let reason = Reason::try_from(e.reason).unwrap_or(Reason::Unknown);
                    return Err(Fail {
                        code: exit_for(reason),
                        msg: e.message,
                    });
                }
                _ => return Err(Fail::new(tr!("意外的响应"))),
            };
            let state = state_name(&PaneStatus {
                state: r.state,
                ..Default::default()
            });
            if json {
                crate::json::emit(serde_json::json!({
                    "turn": r.turn,
                    "state": state,
                    "tail": r.tail,
                    "timed_out": r.timed_out,
                }));
            } else if wait {
                if r.timed_out {
                    eprintln!("{}", tr!("没等到这一轮做完（agent 现在：{s}）", s = state));
                }
                print!("{}", r.tail);
                if !r.tail.ends_with('\n') {
                    println!();
                }
            }
            if r.timed_out {
                return Err(Fail {
                    code: exit::TIMEOUT,
                    msg: String::new(),
                });
            }
        }
        PaneCmd::Send {
            pane,
            text,
            stdin,
            raw,
            enter,
        } => {
            let mut bytes = if let Some(t) = text {
                t.into_bytes()
            } else if let Some(h) = raw {
                parse_hex(&h)?
            } else if stdin {
                let mut buf = Vec::new();
                std::io::stdin()
                    .read_to_end(&mut buf)
                    .map_err(|e| Fail::new(tr!("标准输入：{e}", e = e)))?;
                buf
            } else {
                return Err(Fail::usage(tr!("需要 --text、--stdin 或 --raw 之一")));
            };
            if enter {
                bytes.push(b'\r');
            }
            // 先确认 pane 存在（输入是数据流，daemon 不回应）。
            c.capture(&pane, 1)?;
            c.input(&pane, pane_input::Event::Raw(bytes))?;
            // 等 daemon 处理完再退出：一次往返。
            c.capture(&pane, 1)?;
        }
        PaneCmd::Capture { pane, lines } => {
            println!("{}", c.capture(&pane, lines)?);
        }
        PaneCmd::Resize { pane, size } => {
            let (cols, rows) = parse_size(&size)?;
            c.capture(&pane, 1)?;
            c.resize(&pane, cols, rows)?;
            c.capture(&pane, 1)?;
        }
    }
    Ok(())
}

/// `acp-api` / `acp-claude` 的选项（`acp-claude` 就是 Claude）。
pub(crate) fn acp_options(cmd: Cmd) -> Option<crate::acp_api::Options> {
    match cmd {
        Cmd::AcpApi {
            provider,
            model,
            effort,
            base_url,
        } => Some(crate::acp_api::Options {
            provider,
            model,
            effort,
            base_url,
        }),
        Cmd::AcpClaude { model, effort } => Some(crate::acp_api::Options {
            provider: "claude".into(),
            model: Some(model),
            effort,
            base_url: None,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod exit_tests {
    use super::*;

    /// 退出码按 daemon 给的原因码，不看提示文字（两边语言不同也对）。
    #[test]
    fn exit_codes_follow_the_reason() {
        assert_eq!(exit_for(Reason::AgentBlocked), exit::BLOCKED);
        assert_eq!(exit_for(Reason::NotFound), exit::NOT_FOUND);
        assert_eq!(exit_for(Reason::Busy), exit::CONFLICT);
        assert_eq!(exit_for(Reason::Internal), exit::ERROR);
    }
}
