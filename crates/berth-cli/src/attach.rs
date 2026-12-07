//! `berth attach`：在用户的终端里使用 daemon 管理的 pane（S1 规格 5.5、5.6）。

use std::io::{Read, Write};
use std::sync::mpsc::{TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use berthd::client::AttachEvent;
use berthd::paths::Paths;
use term_core::attach::detach_sequence;
use term_core::{TermEngine, Terminal};
use term_proto::msg::DetachReason;

use crate::commands::{Fail, connect};
use crate::tty::{self, RawMode};

/// 两次脱离键之间的最长间隔；单按一次在这之后照常发给 pane。
const DOUBLE_PRESS: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(100);
const SIZE_POLL: Duration = Duration::from_millis(250);

/// `^\`（默认）、`^]`、`^X` 之类 → 控制字节。
pub fn parse_detach_key(s: &str) -> Result<u8, Fail> {
    let bad = || Fail::new(format!("脱离键应形如 ^\\\\ 或 ^X：{s:?}"));
    let c = s.strip_prefix('^').ok_or_else(bad)?;
    let mut chars = c.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if ('@'..='_').contains(&c.to_ascii_uppercase()) => {
            Ok((c.to_ascii_uppercase() as u8) & 0x1f)
        }
        _ => Err(bad()),
    }
}

enum End {
    Detached,
    PaneExited,
    TakenOver,
    DaemonGone,
    Signal,
}

/// 返回退出码。attach 之前的错误（找不到 pane、正被别人 attach……）以 `Fail` 返回。
pub fn run(paths: &Paths, pane: &str, force: bool, key: u8) -> Result<i32, Fail> {
    let client = connect(paths)?;
    let (cols, rows) = tty::size().unwrap_or((80, 24));
    let mut session = client.attach(pane, cols, rows, force)?;
    let raw = RawMode::enter().map_err(|e| Fail::new(format!("终端：{e}")))?;
    let writer = session.writer();

    // 输入线程：转发按键；识别「1 秒内连按两次脱离键」。
    let pending: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let (detach_tx, detach_rx) = channel::<()>();
    {
        let writer = writer.clone();
        let pending = pending.clone();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 4096];
            loop {
                let n = match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        // 终端没了：按脱离处理。
                        let _ = detach_tx.send(());
                        return;
                    }
                    Ok(n) => n,
                };
                let mut out = Vec::with_capacity(n);
                let mut detach = false;
                for &b in &buf[..n] {
                    let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
                    if b == key {
                        match *p {
                            Some(t) if t.elapsed() < DOUBLE_PRESS => {
                                *p = None;
                                detach = true;
                                break;
                            }
                            Some(_) => {
                                out.push(key);
                                *p = Some(Instant::now());
                            }
                            None => *p = Some(Instant::now()),
                        }
                    } else {
                        if p.take().is_some() {
                            out.push(key);
                        }
                        out.push(b);
                    }
                }
                if !out.is_empty() && writer.send_input(&out).is_err() {
                    return;
                }
                if detach {
                    let _ = detach_tx.send(());
                    return;
                }
            }
        });
    }

    // 本地终端只用来跟踪模式：脱离时据此复原用户的终端。
    let mut local = Terminal::new(cols, rows);
    let mut stdout = std::io::stdout().lock();
    let mut size = (cols, rows);
    let mut last_poll = Instant::now();
    let mut detaching: Option<Instant> = None;
    let end = loop {
        // 单按一次脱离键超过 1 秒：照常发给 pane。
        {
            let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
            if p.is_some_and(|t| t.elapsed() >= DOUBLE_PRESS) {
                *p = None;
                let _ = writer.send_input(&[key]);
            }
        }
        if RawMode::signalled() {
            break End::Signal;
        }
        if detaching.is_none() {
            match detach_rx.try_recv() {
                Ok(()) => {
                    let _ = writer.detach();
                    detaching = Some(Instant::now());
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
            }
        }
        if last_poll.elapsed() >= SIZE_POLL {
            last_poll = Instant::now();
            if let Some(now) = tty::size()
                && now != size
            {
                size = now;
                local.resize(now.0, now.1);
                let _ = writer.resize(now.0, now.1);
            }
        }
        match session.recv_timeout(TICK) {
            Ok(Some(AttachEvent::Output(bytes))) => {
                let _ = stdout.write_all(&bytes);
                let _ = stdout.flush();
                local.feed(&bytes, &mut Vec::new());
            }
            Ok(Some(AttachEvent::Detached(reason))) => {
                break match reason {
                    DetachReason::PaneExited => End::PaneExited,
                    DetachReason::TakenOver => End::TakenOver,
                    DetachReason::DaemonStopping => End::DaemonGone,
                    _ => End::Detached,
                };
            }
            Ok(Some(AttachEvent::Closed)) | Err(_) => {
                break if detaching.is_some() {
                    End::Detached
                } else {
                    End::DaemonGone
                };
            }
            Ok(None) => {
                if detaching.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
                    break End::Detached;
                }
            }
        }
    };
    let _ = stdout.write_all(&detach_sequence(&local.modes()));
    let _ = stdout.flush();
    drop(stdout);
    drop(raw);
    let (msg, code) = match end {
        End::Detached => (format!("已脱离 {pane}"), 0),
        End::PaneExited => (format!("pane {pane} 已退出"), 0),
        End::TakenOver => ("被另一个 attach 接管".to_string(), 0),
        End::DaemonGone => ("daemon 连接已断开，pane 仍在运行".to_string(), 1),
        End::Signal => (format!("收到终止信号，已脱离 {pane}"), 1),
    };
    eprintln!("\n[{msg}]");
    Ok(code)
}
