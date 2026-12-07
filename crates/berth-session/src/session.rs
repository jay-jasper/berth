//! 一个 pane 的终端会话：启动或重连持有进程，把输出喂给终端，把输入写进 PTY。
//!
//! 读连接是后台线程，事件经通道交给调用方的线程（UI 线程）；`notify` 在每个事件之后被调用，
//! 调用方据此安排一次 `pump`。丢弃 `Session` 不会结束 shell（持有进程的设计目标）。

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use berth_pty::client::{HolderEvent, HolderInput, PtyHolder, spawn_holder};
use berth_pty::protocol::RESUME_OLDEST;
use berth_pty::socket::default_socket;
use berth_pty::spawn::SpawnSpec;
use term_core::keys::KeyEvent;
use term_core::{TermEngine, Terminal};

use crate::gate::ReplyGate;
use crate::locate::holder_exe;

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub id: String,
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("berth-pty not found: {0}")]
    HolderMissing(String),
    #[error("could not start {argv}: {reason}")]
    Spawn { argv: String, reason: String },
    #[error("connection: {0}")]
    Connect(String),
}

/// 读线程转发给调用方线程的事件。
pub enum SessionEvent {
    Output { offset: u64, bytes: Vec<u8> },
    Exited(i32),
    Lost(String),
}

pub struct Session {
    term: Terminal,
    gate: ReplyGate,
    input: Option<HolderInput>,
    events: Receiver<SessionEvent>,
    next_offset: Option<u64>,
    exit: Option<i32>,
    reconnected: bool,
    /// 已调用 `shutdown`：不再写入，但连接留着，好让持有进程把 Exited 送出后立即结束。
    closing: bool,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

fn spec(cfg: &SessionConfig) -> SpawnSpec {
    let mut env: Vec<(OsString, OsString)> = SpawnSpec::current_env()
        .into_iter()
        .filter(|(k, _)| !["TERM", "COLORTERM", "TERM_PROGRAM"].iter().any(|n| k == n))
        .collect();
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env.push(("TERM_PROGRAM".into(), "Berth".into()));
    SpawnSpec {
        argv: cfg.argv.clone(),
        cwd: cfg.cwd.clone(),
        env,
        cols: cfg.cols,
        rows: cfg.rows,
    }
}

fn argv_text(argv: &[OsString]) -> String {
    argv.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Session {
    /// 先按 `cfg.id` 重连已存在的持有进程（重放缓冲里的全部历史）；没有时启动一个新的。
    pub fn open(
        cfg: &SessionConfig,
        notify: Box<dyn Fn() + Send>,
    ) -> Result<Session, SessionError> {
        let socket = default_socket(&cfg.id).map_err(|e| SessionError::Connect(e.to_string()))?;
        let (holder, reconnected) = match PtyHolder::connect(&socket, RESUME_OLDEST) {
            Ok(h) => (h, true),
            Err(_) => {
                let exe = holder_exe().map_err(SessionError::HolderMissing)?;
                let spawned =
                    spawn_holder(&exe, &spec(cfg), &socket).map_err(|e| SessionError::Spawn {
                        argv: argv_text(&cfg.argv),
                        reason: e.to_string(),
                    })?;
                spawned.detach();
                let h = PtyHolder::connect_with_retry(&socket, RESUME_OLDEST, CONNECT_TIMEOUT)
                    .map_err(|e| SessionError::Connect(e.to_string()))?;
                (h, false)
            }
        };
        let info = holder.info();
        let term = Terminal::new(info.cols.max(1), info.rows.max(1));
        let (mut output, input) = holder.split();
        let (tx, rx) = channel();
        let thread_name = format!("berth-session-{}", cfg.id);
        std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                loop {
                    let (event, last) = match output.recv() {
                        Ok(HolderEvent::Output { offset, bytes }) => {
                            (SessionEvent::Output { offset, bytes }, false)
                        }
                        Ok(HolderEvent::Exited(code)) => (SessionEvent::Exited(code), true),
                        Ok(HolderEvent::Error { code, message }) => (
                            SessionEvent::Lost(format!("holder error {code}: {message}")),
                            true,
                        ),
                        Ok(HolderEvent::Detached) => (
                            SessionEvent::Lost("taken over by another client".into()),
                            true,
                        ),
                        Err(e) => (SessionEvent::Lost(e.to_string()), true),
                    };
                    if tx.send(event).is_err() {
                        return;
                    }
                    notify();
                    if last {
                        return;
                    }
                }
            })
            .map_err(|e| SessionError::Connect(e.to_string()))?;
        let mut session = Session {
            term,
            gate: ReplyGate::new(info.history_end),
            input: Some(input),
            events: rx,
            next_offset: None,
            exit: None,
            reconnected,
            closing: false,
        };
        // 终端此刻是持有进程的尺寸；改成调用方要的尺寸时终端与 PTY 一起改（重放的历史随后
        // 按新尺寸喂进来）。已退出的持有进程不再改。
        if info.exited.is_none() {
            session.resize(cfg.cols, cfg.rows);
        }
        Ok(session)
    }

    /// `open` 时持有进程已经存在（重连）。
    pub fn reconnected(&self) -> bool {
        self.reconnected
    }

    pub fn terminal(&self) -> &Terminal {
        &self.term
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.exit
    }

    /// shell 已退出或到持有进程的连接已断：不能再写入，界面据此提供重启。
    pub fn is_dead(&self) -> bool {
        self.exit.is_some() || self.input.is_none()
    }

    fn running(&self) -> bool {
        self.exit.is_none() && self.input.is_some() && !self.closing
    }

    fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || !self.running() {
            return;
        }
        if let Some(input) = self.input.as_mut()
            && let Err(e) = input.send_input(bytes)
        {
            log::warn!("write to pty: {e}");
        }
    }

    fn banner(&mut self, text: &str) {
        let mut events = Vec::new();
        self.term
            .feed(format!("\r\n{text}\r\n").as_bytes(), &mut events);
        let _ = self.term.take_replies();
    }

    /// 取出读线程攒下的全部事件并应用到终端；返回是否有变化（需要重画）。
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.events.try_recv() {
            changed = true;
            match event {
                SessionEvent::Output { offset, bytes } => {
                    if let Some(expected) = self.next_offset
                        && offset > expected
                    {
                        log::warn!("pty output gap: {} bytes lost", offset - expected);
                    }
                    self.next_offset = Some(offset + bytes.len() as u64);
                    let replies = self.gate.feed(&mut self.term, offset, &bytes);
                    self.write(&replies);
                }
                SessionEvent::Exited(code) => {
                    self.banner(&format!("[process exited {code}]"));
                    self.exit = Some(code);
                    self.input = None;
                }
                SessionEvent::Lost(reason) => {
                    if self.exit.is_none() {
                        self.banner(&format!("[connection lost: {reason}]"));
                        self.input = None;
                    }
                }
            }
        }
        changed
    }

    /// 按键：按 term-core 当前模式编码后写入。
    pub fn key(&mut self, ev: &KeyEvent) {
        let bytes = self.term.encode_key(ev);
        self.write(&bytes);
    }

    /// 输入法提交或粘贴的文字：UTF-8 原样写入。
    pub fn text(&mut self, text: &str) {
        self.write(text.as_bytes());
    }

    /// 终端与 PTY 一起改尺寸；尺寸没变或已退出时什么也不做。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        if !self.running() || self.term.size() == (cols, rows) {
            return;
        }
        self.term.resize(cols, rows);
        if let Some(input) = self.input.as_mut()
            && let Err(e) = input.resize(cols, rows)
        {
            log::warn!("resize pty: {e}");
        }
    }

    /// 结束 shell 及其进程树（关闭 pane 时用）；只是丢弃 `Session` 不会结束 shell。
    /// 连接保留到 `Session` 被丢弃：持有进程把 Exited 送达这条连接后就结束，不再等待重连。
    pub fn shutdown(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        if self.exit.is_none()
            && let Some(input) = self.input.as_mut()
        {
            let _ = input.kill_tree(SHUTDOWN_GRACE);
        }
    }
}
