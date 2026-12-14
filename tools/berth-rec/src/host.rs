//! 让 term-core 当一回终端（S4a 规格 6.1）：在 PTY 里跑一个程序，把它的输出喂给 term-core，
//! 把 term-core 的应答写回去。两个用法：
//!
//! - `script`：按脚本喂按键并录成 `.berthrec`（不需要真实终端，语料用）；
//! - `serve`：只当终端，直到程序退出（esctest2 用）。
//!
//! 应答只来自 term-core 的 `take_replies`：这里不替它回答任何查询。

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use berth_pty::pty::Pty;
use berth_pty::spawn::SpawnSpec;
use term_core::{TermEngine, Terminal};

use crate::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Header, RecWriter};

/// `until-quiet` 最多等这么久。
const QUIET_MAX: Duration = Duration::from_secs(5);
/// 脚本跑完后等程序自己退出的时间，过了就结束它。
const EXIT_WAIT: Duration = Duration::from_secs(3);
const KILL_GRACE: Duration = Duration::from_millis(300);

/// 脚本里的一步。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// 等这么久（期间照常收输出）。
    Wait(Duration),
    /// 输出静下来这么久为止（最多 `QUIET_MAX`）。
    UntilQuiet(Duration),
    Send(Vec<u8>),
    Resize(u16, u16),
}

/// `send` 的文字：C 风格转义（`\e` `\r` `\n` `\t` `\\` `\xHH`）。
pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match it.next() {
            Some(b'e') => out.push(0x1b),
            Some(b'r') => out.push(b'\r'),
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'\\') => out.push(b'\\'),
            Some(b'x') => {
                let hex: Vec<u8> = it.by_ref().take(2).collect();
                let v = std::str::from_utf8(&hex)
                    .ok()
                    .filter(|h| h.len() == 2)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| format!("bad \\x escape in {s:?}"))?;
                out.push(v);
            }
            other => {
                return Err(format!(
                    "unknown escape \\{} in {s:?}",
                    other.map(char::from).unwrap_or(' ')
                ));
            }
        }
    }
    Ok(out)
}

/// 解析脚本：每行一步，`#` 开头与空行忽略。
pub fn parse_script(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let bad = |why: &str| format!("line {}: {why}: {raw:?}", n + 1);
        let ms = |s: &str| {
            s.trim()
                .parse::<u64>()
                .map(Duration::from_millis)
                .map_err(|_| bad("expected milliseconds"))
        };
        steps.push(match cmd {
            "wait" => Step::Wait(ms(rest)?),
            "until-quiet" => Step::UntilQuiet(ms(rest)?),
            "send" => Step::Send(unescape(rest).map_err(|e| bad(&e))?),
            "resize" => {
                let mut p = rest.split_whitespace().map(str::parse::<u16>);
                match (p.next(), p.next()) {
                    (Some(Ok(c)), Some(Ok(r))) if c > 0 && r > 0 => Step::Resize(c, r),
                    _ => return Err(bad("expected `resize COLS ROWS`")),
                }
            }
            _ => return Err(bad("unknown step")),
        });
    }
    Ok(steps)
}

/// `80x24`
pub fn parse_size(s: &str) -> Result<(u16, u16), String> {
    let bad = || format!("size must be COLSxROWS: {s:?}");
    let (c, r) = s.split_once('x').ok_or_else(bad)?;
    match (c.parse::<u16>(), r.parse::<u16>()) {
        (Ok(c), Ok(r)) if c > 0 && r > 0 => Ok((c, r)),
        _ => Err(bad()),
    }
}

pub struct Spawn {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    /// 程序的完整环境。
    pub env: Vec<(OsString, OsString)>,
    pub size: (u16, u16),
}

/// 一个跑在 PTY 里的程序和给它当终端的 term-core。
struct Hosted {
    pty: Pty,
    to_pty: Box<dyn Write + Send>,
    output: Receiver<Vec<u8>>,
    term: Terminal,
    /// 程序关掉了它那一头（退出了）。
    eof: bool,
}

impl Hosted {
    fn start(s: Spawn) -> io::Result<Hosted> {
        let (cols, rows) = s.size;
        let pty = Pty::spawn(&SpawnSpec {
            argv: s.argv,
            cwd: s.cwd,
            env: s.env,
            cols,
            rows,
        })
        .map_err(|e| io::Error::other(e.to_string()))?;
        let mut from_pty = pty.reader()?;
        let to_pty = Box::new(pty.writer()?);
        let (tx, output) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match from_pty.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Hosted {
            pty,
            to_pty,
            output,
            term: Terminal::new(cols, rows),
            eof: false,
        })
    }

    /// 等最多 `timeout` 的一块输出：喂给 term-core，把应答写回去。
    /// 返回 (输出, 应答)；超时或程序已退出时输出为空。
    fn pump(&mut self, timeout: Duration) -> (Vec<u8>, Vec<u8>) {
        if self.eof {
            std::thread::sleep(timeout.min(Duration::from_millis(20)));
            return (Vec::new(), Vec::new());
        }
        match self.output.recv_timeout(timeout) {
            Ok(chunk) => {
                let mut events = Vec::new();
                self.term.feed(&chunk, &mut events);
                let replies = self.term.take_replies();
                if !replies.is_empty() {
                    let _ = self.to_pty.write_all(&replies);
                    let _ = self.to_pty.flush();
                }
                (chunk, replies)
            }
            Err(RecvTimeoutError::Timeout) => (Vec::new(), Vec::new()),
            Err(RecvTimeoutError::Disconnected) => {
                self.eof = true;
                (Vec::new(), Vec::new())
            }
        }
    }

    fn finish(mut self) -> io::Result<i32> {
        let deadline = Instant::now() + EXIT_WAIT;
        while !self.eof && Instant::now() < deadline {
            self.pump(Duration::from_millis(50));
        }
        if !self.eof {
            let _ = self.pty.kill_tree(KILL_GRACE);
        }
        self.pty.wait().map_err(|e| io::Error::other(e.to_string()))
    }
}

/// 按脚本录制：输出、term-core 的应答（程序看到的「终端输入」）、脚本的按键与 resize 都记下来。
pub fn record_script<W: Write>(
    spawn: Spawn,
    steps: &[Step],
    header: &Header,
    out: W,
) -> io::Result<i32> {
    let mut rec = RecWriter::new(out, header)?;
    let mut host = Hosted::start(spawn)?;
    // 一块输出：先记输出，再记 term-core 对它的应答（和真实终端里的先后一致）。
    fn take<W: Write>(
        host: &mut Hosted,
        rec: &mut RecWriter<W>,
        timeout: Duration,
    ) -> io::Result<bool> {
        let (chunk, replies) = host.pump(timeout);
        if chunk.is_empty() {
            return Ok(false);
        }
        rec.record(DIR_OUTPUT, &chunk)?;
        if !replies.is_empty() {
            rec.record(DIR_INPUT, &replies)?;
        }
        Ok(true)
    }
    for step in steps {
        match step {
            Step::Wait(d) => {
                let until = Instant::now() + *d;
                while Instant::now() < until {
                    take(
                        &mut host,
                        &mut rec,
                        until.saturating_duration_since(Instant::now()),
                    )?;
                }
            }
            Step::UntilQuiet(d) => {
                let give_up = Instant::now() + QUIET_MAX;
                let mut quiet_since = Instant::now();
                while quiet_since.elapsed() < *d && Instant::now() < give_up {
                    if take(&mut host, &mut rec, Duration::from_millis(20))? {
                        quiet_since = Instant::now();
                    }
                }
                if quiet_since.elapsed() < *d {
                    // 程序一直在输出（动画、时钟）：这一步之后的检查点可能落在画了一半的屏幕上。
                    eprintln!(
                        "berth-rec: output never went quiet for {} ms within {} s; continuing",
                        d.as_millis(),
                        QUIET_MAX.as_secs()
                    );
                }
            }
            Step::Send(bytes) => {
                rec.record(DIR_INPUT, bytes)?;
                host.to_pty.write_all(bytes)?;
                host.to_pty.flush()?;
            }
            Step::Resize(c, r) => {
                rec.record(DIR_RESIZE, &[c.to_le_bytes(), r.to_le_bytes()].concat())?;
                host.term.resize(*c, *r);
                host.pty
                    .resize(*c, *r)
                    .map_err(|e| io::Error::other(e.to_string()))?;
            }
        }
    }
    // 程序收尾时的输出也要（退出备用屏、恢复光标）。
    let deadline = Instant::now() + EXIT_WAIT;
    while !host.eof && Instant::now() < deadline {
        take(&mut host, &mut rec, Duration::from_millis(50))?;
    }
    host.finish()
}

/// 只当终端，直到程序退出；返回它的退出码。
pub fn serve(spawn: Spawn, limit: Duration) -> io::Result<i32> {
    let mut host = Hosted::start(spawn)?;
    let deadline = Instant::now() + limit;
    while !host.eof {
        if Instant::now() >= deadline {
            let _ = host.pty.kill_tree(KILL_GRACE);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "time limit reached",
            ));
        }
        host.pump(Duration::from_millis(100));
    }
    host.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        assert_eq!(
            unescape(r"a\e[A\r\n\t\\\x03").unwrap(),
            b"a\x1b[A\r\n\t\\\x03"
        );
        assert!(unescape(r"\q").is_err());
        assert!(unescape(r"\x0").is_err());
    }

    #[test]
    fn script_steps() {
        let s = parse_script(
            "# 注释\n\nwait 100\nsend ihello\\e\nuntil-quiet 200\nresize 100 30\nsend  two spaces\n",
        )
        .unwrap();
        assert_eq!(
            s,
            [
                Step::Wait(Duration::from_millis(100)),
                Step::Send(b"ihello\x1b".to_vec()),
                Step::UntilQuiet(Duration::from_millis(200)),
                Step::Resize(100, 30),
                // 第一个空格是分隔符，之后的原样保留
                Step::Send(b" two spaces".to_vec()),
            ]
        );
        assert!(parse_script("jump 1").is_err());
        assert!(parse_script("resize 0 3").is_err());
        assert!(parse_script("wait soon").is_err());
        assert_eq!(parse_size("80x24"), Ok((80, 24)));
        assert!(parse_size("80").is_err());
    }
}
