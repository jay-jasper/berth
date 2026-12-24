//! `berth attach`：在用户的终端里使用 daemon 管理的 pane（S1 规格 5.5、5.6）。

use berth_i18n::tr;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::sync::mpsc::{TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use berth_client::client::AttachEvent;
use berth_client::paths::Paths;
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
    let bad = || Fail::usage(format!("脱离键应形如 ^\\\\ 或 ^X：{s:?}"));
    let c = s.strip_prefix('^').ok_or_else(bad)?;
    let mut chars = c.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if ('@'..='_').contains(&c.to_ascii_uppercase()) => {
            Ok((c.to_ascii_uppercase() as u8) & 0x1f)
        }
        _ => Err(bad()),
    }
}

/// 输入切分的单元：脱离键的一次按下（保留原样的字节，单按时照常转发），或普通字节。
#[derive(Debug, PartialEq, Eq)]
enum Unit {
    Key(Vec<u8>),
    Bytes(Vec<u8>),
}

/// 控制字节在 Kitty / modifyOtherKeys 编码里对应的码点：`^\` → `\`（92），`^X` → `x`（120）。
fn key_codepoint(key: u8) -> u32 {
    let c = (key | 0x40) as char;
    u32::from(c.to_ascii_lowercase())
}

/// 把一次读到的输入切成单元。脱离键的三种形式：原始控制字节；Kitty 键盘协议
/// `CSI <cp> ; 5 u`（可带 `:1` 事件类型）；modifyOtherKeys `CSI 27 ; 5 ; <cp> ~`。
/// 程序开了 Kitty 协议时用户的终端发的是后两种（审查发现：只认原始字节会脱离不了）。
/// 同一个键的松开（`:3`）与重复（`:2`）丢弃，不打断「连按两次」。跨两次读的序列不识别。
fn classify(input: &[u8], key: u8) -> Vec<Unit> {
    let cp = key_codepoint(key);
    let press = [
        format!("\x1b[{cp};5u"),
        format!("\x1b[{cp};5:1u"),
        format!("\x1b[27;5;{cp}~"),
    ];
    let ignore = [format!("\x1b[{cp};5:2u"), format!("\x1b[{cp};5:3u")];
    let mut units = Vec::new();
    let mut bytes = Vec::new();
    let mut i = 0;
    'scan: while i < input.len() {
        let rest = &input[i..];
        if rest[0] == key {
            if !bytes.is_empty() {
                units.push(Unit::Bytes(std::mem::take(&mut bytes)));
            }
            units.push(Unit::Key(vec![key]));
            i += 1;
            continue;
        }
        if rest[0] == 0x1b {
            for seq in &press {
                if rest.starts_with(seq.as_bytes()) {
                    if !bytes.is_empty() {
                        units.push(Unit::Bytes(std::mem::take(&mut bytes)));
                    }
                    units.push(Unit::Key(seq.as_bytes().to_vec()));
                    i += seq.len();
                    continue 'scan;
                }
            }
            for seq in &ignore {
                if rest.starts_with(seq.as_bytes()) {
                    i += seq.len();
                    continue 'scan;
                }
            }
        }
        bytes.push(rest[0]);
        i += 1;
    }
    if !bytes.is_empty() {
        units.push(Unit::Bytes(bytes));
    }
    units
}

/// 读用户的输入。Windows 上直接 ReadFile：std 的控制台 stdin 会把单独的 Ctrl+Z 当成 EOF。
#[cfg(unix)]
fn read_input(buf: &mut [u8]) -> std::io::Result<usize> {
    std::io::stdin().read(buf)
}

#[cfg(windows)]
fn read_input(buf: &mut [u8]) -> std::io::Result<usize> {
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
    let mut n = 0u32;
    let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    // SAFETY: 缓冲区可写，长度如实传入；同步读。
    let ok = unsafe {
        ReadFile(
            GetStdHandle(STD_INPUT_HANDLE),
            buf.as_mut_ptr(),
            len,
            &mut n,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(n as usize)
}

/// 挂起的一次脱离键：按下的时刻与它的原样字节。
type Pending = Option<(Instant, Vec<u8>)>;

/// 读到 0 字节是否表示终端没了：Unix 是；Windows 控制台的 0 字节读不是 EOF。
const ZERO_READ_IS_EOF: bool = cfg!(unix);

enum End {
    Detached,
    PaneExited,
    TakenOver,
    DaemonGone,
    Signal,
}

/// 返回退出码。attach 之前的错误（找不到 pane、正被别人 attach……）以 `Fail` 返回。
pub fn run(
    paths: &Paths,
    remote: Option<&str>,
    pane: &str,
    force: bool,
    key: u8,
) -> Result<i32, Fail> {
    let client = match remote {
        Some(name) => crate::remote::connect(name, term_proto::msg::ClientKind::Attach)?,
        None => connect(paths)?,
    };
    let (cols, rows) = tty::size().unwrap_or((80, 24));
    let mut session = client.attach(pane, cols, rows, force)?;
    let raw = RawMode::enter().map_err(|e| Fail::new(tr!("终端：{e}", e = e)))?;
    let remote_mode = remote.is_some();
    // 别的机器上的 pane 断线后会重连：连上后换成新连接的写端。
    let writer = Arc::new(Mutex::new(session.writer()));
    let send = |w: &Arc<Mutex<berth_client::client::AttachWriter>>, bytes: &[u8]| {
        w.lock()
            .unwrap_or_else(|e| e.into_inner())
            .send_input(bytes)
    };

    // 输入线程：转发按键；识别「1 秒内连按两次脱离键」。挂起的是那次按键的原样字节。
    let pending: Arc<Mutex<Pending>> = Arc::new(Mutex::new(None));
    let (detach_tx, detach_rx) = channel::<()>();
    {
        let writer = writer.clone();
        let pending = pending.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                let n = match read_input(&mut buf) {
                    Ok(0) if !ZERO_READ_IS_EOF => continue,
                    Ok(0) | Err(_) => {
                        // 终端没了：按脱离处理。
                        let _ = detach_tx.send(());
                        return;
                    }
                    Ok(n) => n,
                };
                let mut out = Vec::with_capacity(n);
                let mut detach = false;
                for unit in classify(&buf[..n], key) {
                    let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
                    match unit {
                        Unit::Key(raw) => match p.take() {
                            Some((t, _)) if t.elapsed() < DOUBLE_PRESS => {
                                detach = true;
                                break;
                            }
                            Some((_, old)) => {
                                out.extend_from_slice(&old);
                                *p = Some((Instant::now(), raw));
                            }
                            None => *p = Some((Instant::now(), raw)),
                        },
                        Unit::Bytes(b) => {
                            if let Some((_, old)) = p.take() {
                                out.extend_from_slice(&old);
                            }
                            out.extend_from_slice(&b);
                        }
                    }
                }
                // 远端：断线期间的按键丢掉，等重连（脱离键照常认）。
                if !out.is_empty() && send(&writer, &out).is_err() && !remote_mode {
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
            if p.as_ref().is_some_and(|(t, _)| t.elapsed() >= DOUBLE_PRESS)
                && let Some((_, raw)) = p.take()
            {
                let _ = send(&writer, &raw);
            }
        }
        if RawMode::signalled() {
            break End::Signal;
        }
        if detaching.is_none() {
            match detach_rx.try_recv() {
                Ok(()) => {
                    let _ = writer.lock().unwrap_or_else(|e| e.into_inner()).detach();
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
                let _ = writer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .resize(now.0, now.1);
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
                if detaching.is_some() {
                    break End::Detached;
                }
                let Some(name) = remote else {
                    break End::DaemonGone;
                };
                let _ = write!(
                    stdout,
                    "\r\n[{}]\r\n",
                    tr!(
                        "和 {name} 的连接断了，重连中…（连按两次脱离键放弃）",
                        name = name
                    )
                );
                let _ = stdout.flush();
                // 隔一会儿再试；用户连按两次脱离键、收到终止信号、pane 没了就不试了。
                let mut wait = Duration::from_secs(1);
                let mut gave_up = false;
                let again = loop {
                    let until = Instant::now() + wait;
                    while Instant::now() < until {
                        if RawMode::signalled() || detach_rx.try_recv().is_ok() {
                            gave_up = true;
                            break;
                        }
                        std::thread::sleep(TICK);
                    }
                    if gave_up {
                        break None;
                    }
                    let tried = crate::remote::connect(name, term_proto::msg::ClientKind::Attach)
                        .and_then(|c| Ok(c.attach(pane, size.0, size.1, true)?));
                    match tried {
                        Ok(s) => break Some(s),
                        // 连上了但 pane 没了（退出了、被关了）：不再试。
                        Err(f) if f.code == 4 => break None,
                        Err(_) => wait = (wait * 2).min(Duration::from_secs(30)),
                    }
                };
                match again {
                    Some(s) => {
                        session = s;
                        *writer.lock().unwrap_or_else(|e| e.into_inner()) = session.writer();
                        local = Terminal::new(size.0, size.1);
                    }
                    None if gave_up => break End::Detached,
                    None => break End::DaemonGone,
                }
            }
            Ok(None) => {
                if detaching.is_some_and(|t| t.elapsed() > Duration::from_secs(1)) {
                    break End::Detached;
                }
            }
        }
    };
    let _ = stdout.write_all(&detach_sequence(&local.modes(), local.size().0));
    let _ = stdout.flush();
    drop(stdout);
    drop(raw);
    let (msg, code) = match end {
        End::Detached => (tr!("已脱离 {pane}", pane = pane), 0),
        End::PaneExited => (tr!("pane {pane} 已退出", pane = pane), 0),
        End::TakenOver => (tr!("被另一个 attach 接管").to_string(), 0),
        End::DaemonGone if remote.is_some() => (
            tr!(
                "和 {name} 的连接断了，pane 仍在那边运行；在侧栏里点它重新打开",
                name = remote.unwrap_or_default()
            ),
            1,
        ),
        End::DaemonGone => (tr!("daemon 连接已断开，pane 仍在运行").to_string(), 1),
        End::Signal => (tr!("收到终止信号，已脱离 {pane}", pane = pane), 1),
    };
    eprintln!("\n[{msg}]");
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::{Unit, classify};

    fn units(input: &[u8]) -> Vec<Unit> {
        classify(input, 0x1c)
    }

    #[test]
    fn raw_byte_is_the_detach_key() {
        assert_eq!(
            units(b"a\x1cb"),
            vec![
                Unit::Bytes(b"a".to_vec()),
                Unit::Key(vec![0x1c]),
                Unit::Bytes(b"b".to_vec())
            ]
        );
    }

    #[test]
    fn kitty_and_modify_other_keys_forms_are_recognised() {
        // 程序开了 Kitty 键盘协议时，用户的终端把 Ctrl+\ 发成 CSI 92;5u（或带事件类型 :1）。
        assert_eq!(
            units(b"\x1b[92;5u"),
            vec![Unit::Key(b"\x1b[92;5u".to_vec())]
        );
        assert_eq!(
            units(b"\x1b[92;5:1u"),
            vec![Unit::Key(b"\x1b[92;5:1u".to_vec())]
        );
        assert_eq!(
            units(b"\x1b[27;5;92~"),
            vec![Unit::Key(b"\x1b[27;5;92~".to_vec())]
        );
        // 松开与重复不算一次按下。
        assert_eq!(units(b"\x1b[92;5:3u"), vec![]);
        assert_eq!(units(b"\x1b[92;5:2u"), vec![]);
        // 别的键照常是字节。
        assert_eq!(
            units(b"\x1b[97;5u"),
            vec![Unit::Bytes(b"\x1b[97;5u".to_vec())]
        );
    }

    #[test]
    fn letter_keys_use_lowercase_codepoints() {
        // ^X → 0x18；Kitty 编码里是小写 x（120）。
        assert_eq!(
            classify(b"\x1b[120;5u", 0x18),
            vec![Unit::Key(b"\x1b[120;5u".to_vec())]
        );
    }
}
