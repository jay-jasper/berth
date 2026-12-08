//! daemon actor：独占全部状态，串行处理连接与 pane 的消息（单写者，ADR-0008）。

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use berth_pty::client::HolderInfo;
use berth_pty::protocol::RESUME_OLDEST;
use term_core::TermEngine;
use term_core::TermEvent;
use term_core::keys::{Key, KeyEvent, Modifiers};
use term_proto::frame_msg::Frame;
use term_proto::msg::*;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::mpsc::{Sender, UnboundedReceiver, UnboundedSender};

use crate::ids::new_pane_id;
use crate::pane::{self, PaneEvent, PaneIo, PaneSpawn, PaneTerm, build_env};
use crate::paths::Paths;
use crate::state::{CatchUp, Change, FindError, PaneRec, State};
use crate::store::Store;

const DEFAULT_GRACE: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 每个连接最多排队的帧数。普通连接排满就断开（客户端太慢）；attach 端排满时暂停转发，
/// 等它追上后发一份新画面（像 tmux 对落后的客户端那样重画），daemon 内存因此有上限。
pub(crate) const CONN_QUEUE: usize = 4096;
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub enum ToDaemon {
    Connect {
        conn: u64,
        hello: Hello,
        out: Sender<Frame>,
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
    /// 持有进程已启动（还没连上）：先把记录写下来，免得连接失败或 daemon 此刻退出时留下没人知道的 shell。
    HolderStarted {
        id: String,
    },
    /// 断线后的重连结果。
    Reconnected {
        id: String,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
    },
    Spawned {
        conn: u64,
        cmd_id: u64,
        id: String,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
    },
}

/// 一个 pane 的运行时。`term` 为 None 表示连接还没就绪（事件先进 `pending`），
/// 或 daemon 启动时连不上它（已退出）。
pub(crate) struct PaneRt {
    pub(crate) io: Option<PaneIo>,
    pub(crate) term: Option<PaneTerm>,
    pub(crate) generation: u64,
    pub(crate) closing: bool,
    pub(crate) pending: Vec<PaneEvent>,
    /// 已处理到的输出结尾偏移（断线重连从这里续上）。
    pub(crate) next_offset: u64,
    /// attach 端的连接（S1 规格 5.5：同时只有一个）。
    pub(crate) attach: Option<u64>,
    /// attach 端的队列满过：暂停转发，追上后重发画面。
    pub(crate) lagging: bool,
}

pub(crate) struct Daemon {
    pub(crate) paths: Paths,
    pub(crate) store: Store,
    pub(crate) holder_src: Result<PathBuf, String>,
    pub(crate) state: State,
    pub(crate) panes: HashMap<String, PaneRt>,
    pub(crate) conns: HashMap<u64, Sender<Frame>>,
    pub(crate) tx: UnboundedSender<ToDaemon>,
    pub(crate) next_generation: u64,
    /// 正在拉起的 pane 的记录（`Spawned` 到达后才进状态）。
    pub(crate) pending_recs: HashMap<String, PaneRec>,
    /// 队列排满的普通连接：处理完当前消息后断开。
    pub(crate) slow: std::cell::RefCell<Vec<u64>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn home() -> String {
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

fn rejected(cmd_id: u64, reason: Reason, message: impl Into<String>, epoch: u64) -> Frame {
    Frame::CommandReply(CommandReply {
        reply: Some(command_reply::Reply::Rejected(Rejected {
            cmd_id,
            reason: reason as i32,
            message: message.into(),
            epoch,
        })),
    })
}

fn to_term_key(k: &KeyInput) -> Option<KeyEvent> {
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
    };
    Some(KeyEvent {
        key,
        mods: Modifiers {
            shift: k.shift,
            alt: k.alt,
            ctrl: k.ctrl,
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
            let flow = self.handle(msg);
            self.drop_slow();
            if flow == Flow::Stop {
                break;
            }
        }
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
        // 丢弃连接（发 Bye）；持有进程继续运行（ADR-0009）。
        self.panes.clear();
    }

    /// 启动时恢复已有的 pane（在开始服务之前调用）。
    pub(crate) fn restore(&mut self, records: Vec<crate::state::DurablePane>) {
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
        let recovered = crate::recover::recover(&self.paths, records, &mut sink);
        self.next_generation = next;
        for r in recovered {
            let id = r.rec.id.clone();
            let (io, term) = match r.live {
                Some((info, io)) => (Some(io), Some(PaneTerm::new_resumed(&info))),
                None => (None, None),
            };
            if r.adopted {
                log::info!("pane {id}: adopted an unrecorded holder");
            }
            self.panes.insert(
                id,
                PaneRt {
                    io,
                    term,
                    generation: r.generation,
                    closing: false,
                    pending: Vec::new(),
                    next_offset: 0,
                    attach: None,
                    lagging: false,
                },
            );
            let change = self.state.upsert(r.rec);
            self.commit(change);
        }
    }

    fn send(&self, conn: u64, f: Frame) {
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
                self.end_attach(conn, None);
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

    fn update(&mut self, id: &str, f: impl FnOnce(&mut PaneRec)) {
        if let Some(rec) = self.state.pane(id) {
            let mut rec = rec.clone();
            f(&mut rec);
            let change = self.state.upsert(rec);
            self.commit(change);
        }
    }

    fn remove(&mut self, id: &str) {
        self.panes.remove(id);
        let change = self.state.remove(id);
        self.commit(change);
    }

    fn handle(&mut self, msg: ToDaemon) -> Flow {
        match msg {
            ToDaemon::Connect { conn, hello, out } => self.on_hello(conn, hello, out),
            ToDaemon::Frame { conn, frame } => return self.on_frame(conn, frame),
            ToDaemon::Disconnect { conn } => {
                self.conns.remove(&conn);
                self.end_attach(conn, None);
            }
            ToDaemon::Pane { id, generation, ev } => self.on_pane(&id, generation, ev),
            ToDaemon::HolderStarted { id } => {
                if let Some(rec) = self.pending_recs.get(&id).cloned() {
                    let change = self.state.upsert(rec);
                    self.commit(change);
                }
            }
            ToDaemon::Reconnected {
                id,
                generation,
                result,
            } => self.on_reconnected(&id, generation, result),
            ToDaemon::Spawned {
                conn,
                cmd_id,
                id,
                generation,
                result,
            } => self.on_spawned(conn, cmd_id, &id, generation, result),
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
        }));
        match self.state.catch_up(hello.resume.as_ref()) {
            CatchUp::Snapshot(s) => {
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

    fn find(&self, pane: &str) -> Result<String, (Reason, String)> {
        self.state.find(pane).map_err(|e| match e {
            FindError::NotFound => (Reason::NotFound, format!("no pane {pane:?}")),
            FindError::Ambiguous(ids) => (
                Reason::Invalid,
                format!("{pane:?} matches several panes: {}", ids.join(", ")),
            ),
        })
    }

    fn ack(&self, conn: u64, cmd_id: u64, pane: String) {
        self.send(
            conn,
            Frame::CommandReply(CommandReply {
                reply: Some(command_reply::Reply::Ack(Ack {
                    cmd_id,
                    epoch: self.state.epoch(),
                    pane,
                })),
            }),
        );
    }

    fn on_frame(&mut self, conn: u64, frame: Frame) -> Flow {
        match frame {
            Frame::Command(env) => return self.on_command(conn, env),
            Frame::Request(req) => self.on_request(conn, req),
            Frame::PaneInput(input) => self.on_input(input),
            Frame::PaneResize(r) => self.on_resize(conn, r),
            Frame::Ping(p) => self.send(conn, Frame::Pong(Pong { nonce: p.nonce })),
            Frame::Bye(_) => {
                self.conns.remove(&conn);
                self.end_attach(conn, None);
            }
            Frame::Attach(a) => self.on_attach(conn, a),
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
            self.new_pane(conn, cmd_id, np);
            return Flow::Continue;
        }
        let pane = match &cmd {
            Command::ClosePane(c) => &c.pane,
            Command::SetTitle(c) => &c.pane,
            Command::ClaimSizeOwner(c) => &c.pane,
            Command::NewPane(_) | Command::StopDaemon(_) => unreachable!(),
        };
        let id = match self.find(pane) {
            Ok(id) => id,
            Err((reason, msg)) => {
                self.send(conn, rejected(cmd_id, reason, msg, epoch));
                return Flow::Continue;
            }
        };
        match cmd {
            Command::ClosePane(c) => {
                let grace = match c.grace_ms {
                    0 => DEFAULT_GRACE,
                    ms => Duration::from_millis(u64::from(ms)),
                };
                let alive = self.state.pane(&id).is_some_and(|r| r.alive);
                match self.panes.get_mut(&id) {
                    Some(rt) if alive && rt.io.is_some() => {
                        rt.closing = true;
                        if let Some(io) = &rt.io {
                            io.kill(grace);
                        }
                    }
                    _ => self.remove(&id),
                }
            }
            Command::SetTitle(c) => self.update(&id, |r| r.title = c.title),
            Command::ClaimSizeOwner(_) => self.update(&id, |r| r.size_owner = Some(conn)),
            Command::NewPane(_) | Command::StopDaemon(_) => unreachable!(),
        }
        self.ack(conn, cmd_id, id);
        Flow::Continue
    }

    fn new_pane(&mut self, conn: u64, cmd_id: u64, np: NewPane) {
        let holder_src = match &self.holder_src {
            Ok(p) => p.clone(),
            Err(e) => {
                let f = rejected(cmd_id, Reason::SpawnFailed, e.clone(), self.state.epoch());
                self.send(conn, f);
                return;
            }
        };
        let id = new_pane_id();
        let generation = self.generation();
        let argv_os: Vec<OsString> = if np.argv.is_empty() {
            berth_session::locate::default_shell()
        } else {
            np.argv.into_iter().map(OsString::from).collect()
        };
        let cwd = if np.cwd.is_empty() { home() } else { np.cwd };
        let cols = u16::try_from(np.cols).ok().filter(|&c| c > 0).unwrap_or(80);
        let rows = u16::try_from(np.rows).ok().filter(|&r| r > 0).unwrap_or(24);
        let env = build_env(
            np.env
                .into_iter()
                .map(|e| (bytes_to_os(e.key), bytes_to_os(e.value)))
                .collect(),
            &id,
        );
        // 占位：连接就绪前到达的事件先缓冲（读线程可能比 Spawned 消息先送达）。
        self.panes.insert(
            id.clone(),
            PaneRt {
                io: None,
                term: None,
                generation,
                closing: false,
                pending: Vec::new(),
                next_offset: 0,
                attach: None,
                lagging: false,
            },
        );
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
            title: String::new(),
            exit_code: None,
            alive: true,
            attached: false,
            size_owner: None,
        };
        self.pending_recs.insert(id.clone(), rec);
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        let sink = self.sink(&id, generation);
        tokio::task::spawn_blocking(move || {
            let result = pane::spawn(
                &paths,
                &id,
                &holder_src,
                PaneSpawn {
                    argv: argv_os,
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
                if self.state.pane(id).is_some() {
                    // 持有进程起来了但连不上：保留记录（标为已退出），用户能看到并关闭它。
                    log::warn!("pane {id}: holder started but connect failed: {e}");
                    self.update(id, |r| r.alive = false);
                } else {
                    self.panes.remove(id);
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
        let pending = match self.panes.get_mut(id) {
            Some(rt) if rt.generation == generation => {
                rt.io = Some(io);
                rt.term = Some(PaneTerm::new_fresh(&info));
                std::mem::take(&mut rt.pending)
            }
            _ => return,
        };
        let change = self.state.upsert(rec);
        self.commit(change);
        self.ack(conn, cmd_id, id.to_string());
        for ev in pending {
            self.on_pane(id, generation, ev);
        }
    }

    pub(crate) fn on_pane(&mut self, id: &str, generation: u64, ev: PaneEvent) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.generation != generation {
            return;
        }
        let Some(term) = rt.term.as_mut() else {
            rt.pending.push(ev);
            return;
        };
        match ev {
            PaneEvent::Output { offset, bytes } => {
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
                                        .try_send(Frame::AttachOutput(AttachOutput {
                                            bytes: screen,
                                        }))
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
                let title = events.into_iter().rev().find_map(|e| match e {
                    TermEvent::Title(t) => Some(t),
                    TermEvent::Bell => None,
                });
                if let Some(t) = title {
                    self.update(id, |r| r.title = t);
                }
            }
            PaneEvent::Exited(code) => {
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
                if rt.closing {
                    self.remove(id);
                } else {
                    rt.io = None;
                    self.update(id, |r| {
                        r.alive = false;
                        r.exit_code = Some(code);
                        r.attached = false;
                        r.size_owner = None;
                    });
                }
            }
            PaneEvent::Lost(msg) => {
                log::warn!("pane {id}: {msg}");
                if rt.closing {
                    self.remove(id);
                } else {
                    // 连接断了不等于进程没了（被别的客户端接管、暂时的读错误）：重连一次，
                    // 连不上才认为它已退出。新的代次让旧连接迟到的事件被丢弃。
                    rt.io = None;
                    let resume = rt.next_offset;
                    self.next_generation += 1;
                    let generation = self.next_generation;
                    rt.generation = generation;
                    let sink = self.sink(id, generation);
                    let socket = self.paths.holder_socket(id);
                    let tx = self.tx.clone();
                    let id = id.to_string();
                    tokio::task::spawn_blocking(move || {
                        let result = socket
                            .map_err(|e| e.to_string())
                            .and_then(|s| PaneIo::connect(&s, resume, RECONNECT_TIMEOUT, sink));
                        let _ = tx.send(ToDaemon::Reconnected {
                            id,
                            generation,
                            result,
                        });
                    });
                }
            }
        }
    }

    fn on_reconnected(
        &mut self,
        id: &str,
        generation: u64,
        result: Result<(HolderInfo, PaneIo), String>,
    ) {
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        if rt.generation != generation {
            return;
        }
        match result {
            Ok((_, io)) => {
                log::info!("pane {id}: reconnected");
                rt.io = Some(io);
            }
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
                self.update(id, |r| {
                    r.alive = false;
                    r.attached = false;
                    r.size_owner = None;
                });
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
            return self.attach_reply(conn, Reason::Invalid, "pane 已退出");
        };
        if !alive || rt.io.is_none() || rt.term.is_none() {
            return self.attach_reply(conn, Reason::Invalid, "pane 已退出");
        }
        if let Some(old) = rt.attach
            && old != conn
        {
            if !a.force {
                return self.attach_reply(
                    conn,
                    Reason::Busy,
                    "pane 正被另一个终端 attach（用 --force 接管）",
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
                        .map(|t| t.capture(c.lines))
                        .unwrap_or_default(),
                ),
                Err((reason, message)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: reason as i32,
                    message,
                    epoch: self.state.epoch(),
                }),
            },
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

    fn on_input(&mut self, input: PaneInput) {
        let Ok(id) = self.state.find(&input.pane) else {
            return;
        };
        let Some(rt) = self.panes.get_mut(&id) else {
            return;
        };
        let (Some(io), Some(term)) = (&rt.io, &rt.term) else {
            return;
        };
        let bytes = match input.event {
            Some(pane_input::Event::Text(t)) => t.into_bytes(),
            Some(pane_input::Event::Raw(b)) => b,
            // S1b 计划 1 Task 3 接上。
            Some(pane_input::Event::Paste(_)) => return,
            Some(pane_input::Event::Key(k)) => match to_term_key(&k) {
                Some(ev) => term.term.encode_key(&ev),
                None => return,
            },
            None => return,
        };
        io.write(bytes);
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
        if let Some(rt) = self.panes.get_mut(&id)
            && let (Some(io), Some(term)) = (&rt.io, rt.term.as_mut())
        {
            term.term.resize(cols, rows);
            io.resize(cols, rows);
        }
        self.update(&id, |rec| {
            rec.cols = cols;
            rec.rows = rows;
        });
    }
}
