//! `.berthrec` 录制格式（docs/11 第 1.1 节）与 agent 信号扫描（docs/15 第 2 节）。
//! 扫描器是手写的小状态机，只认本工具关心的序列，不是完整的 VT 解析器。

use std::ffi::OsString;
use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::time::Instant;

#[cfg(unix)]
pub mod host;
pub mod replay;
pub mod snapshot;

pub const DIR_OUTPUT: u8 = 0;
pub const DIR_INPUT: u8 = 1;
pub const DIR_RESIZE: u8 = 2;

/// 单条记录正文的上限；读到更大的长度字段视为文件损坏。
pub const MAX_RECORD_LEN: usize = 1 << 20;

/// 头里 `env` 只记录这几个公开变量：agent 发什么取决于外层终端是谁。
pub const HEADER_ENV: [&str; 6] = [
    "TERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "COLORTERM",
    "LANG",
    "LC_ALL",
];

const MAX_HEADER_LEN: u64 = 64 * 1024;
/// OSC / DCS 正文上限（OSC 7501 规定整条序列不超过 4096 字节）。
const MAX_STRING_LEN: usize = 4096;
const MAX_CSI_LEN: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub app: String,
    pub version: String,
    pub cols: u16,
    pub rows: u16,
    pub platform: String,
    pub env: Vec<(String, String)>,
}

/// 从完整环境里挑出 `HEADER_ENV` 列出的变量，其余一律不进录制文件。
pub fn public_env(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = vars
        .into_iter()
        .filter(|(k, _)| HEADER_ENV.iter().any(|allowed| k == allowed))
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    env.sort();
    env
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub t_ms: u32,
    pub dir: u8,
    pub bytes: Vec<u8>,
}

/// 头和每条记录都是一次 `write_all` 加一次 `flush`：
/// 录制进程在任何时刻被杀，文件里都是完整的头和完整的记录。
pub struct RecWriter<W: Write> {
    w: W,
    start: Instant,
}

impl<W: Write> RecWriter<W> {
    pub fn new(mut w: W, h: &Header) -> io::Result<RecWriter<W>> {
        let env: serde_json::Map<String, serde_json::Value> = h
            .env
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::from(v.as_str())))
            .collect();
        let head = serde_json::json!({
            "v": 1,
            "app": h.app,
            "version": h.version,
            "cols": h.cols,
            "rows": h.rows,
            "env": env,
            "platform": h.platform,
        });
        w.write_all(format!("{head}\n").as_bytes())?;
        w.flush()?;
        Ok(RecWriter {
            w,
            start: Instant::now(),
        })
    }

    pub fn record(&mut self, dir: u8, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_RECORD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "record too large",
            ));
        }
        let t = self.start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let mut rec = Vec::with_capacity(9 + bytes.len());
        rec.extend_from_slice(&t.to_le_bytes());
        rec.push(dir);
        rec.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        rec.extend_from_slice(bytes);
        self.w.write_all(&rec)?;
        self.w.flush()
    }
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// 读出头和全部记录。头不是 `"v":1` 的 JSON 对象、方向未知、长度超限、记录被截断都是错误。
pub fn read_all(mut r: impl BufRead) -> io::Result<(serde_json::Value, Vec<Record>)> {
    let mut line = Vec::new();
    r.by_ref()
        .take(MAX_HEADER_LEN)
        .read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(invalid("missing header line"));
    }
    let head: serde_json::Value =
        serde_json::from_slice(&line).map_err(|e| invalid(format!("bad header: {e}")))?;
    if head.get("v").and_then(serde_json::Value::as_u64) != Some(1) {
        return Err(invalid("unsupported .berthrec version (expected \"v\":1)"));
    }
    let mut records = Vec::new();
    loop {
        let mut fixed = [0u8; 9];
        match r.read_exact(&mut fixed[..1]) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        r.read_exact(&mut fixed[1..])?;
        let t_ms = u32::from_le_bytes([fixed[0], fixed[1], fixed[2], fixed[3]]);
        let dir = fixed[4];
        let len = u32::from_le_bytes([fixed[5], fixed[6], fixed[7], fixed[8]]) as usize;
        if dir > DIR_RESIZE {
            return Err(invalid(format!(
                "record {}: unknown direction {dir}",
                records.len()
            )));
        }
        if len > MAX_RECORD_LEN {
            return Err(invalid(format!(
                "record {}: length {len} exceeds limit",
                records.len()
            )));
        }
        let mut bytes = vec![0u8; len];
        r.read_exact(&mut bytes)?;
        records.push(Record { t_ms, dir, bytes });
    }
    Ok((head, records))
}

/// 程序向终端发出的查询；终端的应答出现在输入方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// `OSC 7501 ; ? ST`，应答 `OSC 7501 ; ? : … ST`
    Osc7501,
    /// `CSI c` / `CSI 0 c`，应答 `CSI ? … c`
    Da1,
    /// `CSI > c` / `CSI > 0 c`，应答 `CSI > … c`
    Da2,
    /// `CSI > q` / `CSI > 0 q`，应答 `DCS > | … ST`
    XtVersion,
    /// `CSI ? Ps $ p`，应答 `CSI ? … $ y`
    Decrqm,
    /// `CSI ? u`，应答 `CSI ? … u`
    KittyKeyboard,
    /// `OSC 10/11/12 ; ? ST`，应答 `OSC 10/11/12 ; rgb:… ST`
    OscColor,
    /// `CSI 5 n` / `CSI 6 n`，应答 `CSI 0 n` / `CSI 3 n` / `CSI 行 ; 列 R`
    Dsr,
}

impl Probe {
    pub const ALL: [Probe; 8] = [
        Probe::Osc7501,
        Probe::Da1,
        Probe::Da2,
        Probe::XtVersion,
        Probe::Decrqm,
        Probe::KittyKeyboard,
        Probe::OscColor,
        Probe::Dsr,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Probe::Osc7501 => "osc-7501",
            Probe::Da1 => "da1",
            Probe::Da2 => "da2",
            Probe::XtVersion => "xtversion",
            Probe::Decrqm => "decrqm",
            Probe::KittyKeyboard => "kitty-keyboard",
            Probe::OscColor => "osc-color",
            Probe::Dsr => "dsr",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 输出方向的 OSC 7501 / 9 / 777 / 99 / 133 / 0 / 2；payload 是第一个 `;` 之后的正文。
    Osc(&'static str),
    /// DEC 2026 同步输出；payload 是 `on` 或 `off`。
    SyncOutput,
    /// 输出方向的终端查询；payload 是去掉引导符的序列原文（如 `>0q`、`?2026$p`、`11;?`）。
    Query(Probe),
    /// 输入方向的终端应答；payload 同上（如 `?62;4c`、`>|xterm(388)`）。
    Reply(Probe),
    /// 输出方向超过长度上限仍未结束的 OSC；payload 是开头 32 字节。
    OscOverlong,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// 序列最后一个字节所在记录的时间戳。
    pub t_ms: u32,
    pub kind: Kind,
    pub payload: String,
}

/// 一行一条：`t_ms<TAB>kind<TAB>payload`，payload 里的控制字符转义。
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\t", self.t_ms)?;
        match self.kind {
            Kind::Osc(code) => write!(f, "osc-{code}")?,
            Kind::SyncOutput => write!(f, "dec-2026")?,
            Kind::Query(p) => write!(f, "query-{}", p.name())?,
            Kind::Reply(p) => write!(f, "reply-{}", p.name())?,
            Kind::OscOverlong => write!(f, "osc-overlong")?,
        }
        write!(f, "\t")?;
        for c in self.payload.chars() {
            if c.is_control() {
                write!(f, "{}", c.escape_default())?;
            } else {
                write!(f, "{c}")?;
            }
        }
        Ok(())
    }
}

/// 每种查询发出了几次、收到几次应答。`scan` 子命令据此打印末尾的 summary 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeSummary {
    pub probe: Probe,
    pub queries: usize,
    pub replies: usize,
}

pub fn summarize(findings: &[Finding]) -> Vec<ProbeSummary> {
    let count = |kind: Kind| findings.iter().filter(|f| f.kind == kind).count();
    Probe::ALL
        .iter()
        .map(|&probe| ProbeSummary {
            probe,
            queries: count(Kind::Query(probe)),
            replies: count(Kind::Reply(probe)),
        })
        .collect()
}

const OSC_SIGNALS: [&str; 7] = ["7501", "9", "777", "99", "133", "0", "2"];

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    Csi,
    /// OSC 或 DCS 的正文。
    Str,
    /// 正文里遇到 ESC：后面是 `\` 则正常结束，否则这个 ESC 开始新序列。
    StrEsc,
}

/// 一个方向一台状态机，逐字节喂入，所以序列可以跨记录、跨读块。
struct Scanner {
    input: bool,
    state: State,
    dcs: bool,
    buf: Vec<u8>,
}

impl Scanner {
    fn new(input: bool) -> Scanner {
        Scanner {
            input,
            state: State::Ground,
            dcs: false,
            buf: Vec::new(),
        }
    }

    fn feed(&mut self, t_ms: u32, bytes: &[u8], found: &mut Vec<Finding>) {
        for &b in bytes {
            self.step(t_ms, b, found);
        }
    }

    fn step(&mut self, t_ms: u32, b: u8, found: &mut Vec<Finding>) {
        match self.state {
            State::Ground => {
                if b == ESC {
                    self.state = State::Esc;
                }
            }
            State::Esc => self.escape(b),
            State::Csi => match b {
                ESC => self.state = State::Esc,
                CAN | SUB => self.state = State::Ground,
                0x40..=0x7e => {
                    self.csi(t_ms, b, found);
                    self.state = State::Ground;
                }
                0x20..=0x3f if self.buf.len() < MAX_CSI_LEN => self.buf.push(b),
                // 其余 C0 控制字符在 CSI 中途不打断序列。
                0x00..=0x1f | 0x7f => {}
                _ => self.state = State::Ground,
            },
            State::Str => match b {
                BEL if !self.dcs => {
                    self.string(t_ms, found);
                    self.state = State::Ground;
                }
                ESC => self.state = State::StrEsc,
                CAN | SUB => self.state = State::Ground,
                _ if self.buf.len() < MAX_STRING_LEN => self.buf.push(b),
                _ => {
                    // 超长：放弃这条序列，回到 Ground 重新同步，不吞掉后面的内容。
                    if !self.input && !self.dcs {
                        let head = String::from_utf8_lossy(&self.buf[..32]).into_owned();
                        found.push(Finding {
                            t_ms,
                            kind: Kind::OscOverlong,
                            payload: head,
                        });
                    }
                    self.state = State::Ground;
                }
            },
            State::StrEsc => {
                if b == b'\\' {
                    self.string(t_ms, found);
                    self.state = State::Ground;
                } else {
                    self.escape(b);
                }
            }
        }
    }

    /// ESC 之后的一个字节。
    fn escape(&mut self, b: u8) {
        self.buf.clear();
        self.state = match b {
            b'[' => State::Csi,
            b']' => {
                self.dcs = false;
                State::Str
            }
            b'P' => {
                self.dcs = true;
                State::Str
            }
            ESC => State::Esc,
            _ => State::Ground,
        };
    }

    /// 一条完整的 OSC 或 DCS。
    fn string(&self, t_ms: u32, found: &mut Vec<Finding>) {
        let text = String::from_utf8_lossy(&self.buf);
        let mut push = |kind, payload: &str| {
            found.push(Finding {
                t_ms,
                kind,
                payload: payload.to_string(),
            });
        };
        if self.dcs {
            if self.input && text.starts_with(">|") {
                push(Kind::Reply(Probe::XtVersion), &text);
            }
            return;
        }
        let (code, body) = text.split_once(';').unwrap_or((&text, ""));
        let color = matches!(code, "10" | "11" | "12");
        if self.input {
            if code == "7501" && body.starts_with('?') {
                push(Kind::Reply(Probe::Osc7501), &text);
            } else if color {
                push(Kind::Reply(Probe::OscColor), &text);
            }
        } else if code == "7501" && body == "?" {
            push(Kind::Query(Probe::Osc7501), &text);
        } else if color && body.starts_with('?') {
            push(Kind::Query(Probe::OscColor), &text);
        } else if let Some(code) = OSC_SIGNALS.iter().find(|c| **c == code) {
            push(Kind::Osc(code), body);
        }
    }

    /// 一条完整的 CSI：`self.buf` 是参数与中间字节，`fin` 是终结字节。
    fn csi(&self, t_ms: u32, fin: u8, found: &mut Vec<Finding>) {
        let params = String::from_utf8_lossy(&self.buf);
        let params = params.as_ref();
        let private = params.starts_with('?');
        let kind = if self.input {
            match fin {
                b'c' if private => Kind::Reply(Probe::Da1),
                b'c' if params.starts_with('>') => Kind::Reply(Probe::Da2),
                b'y' if private && params.ends_with('$') => Kind::Reply(Probe::Decrqm),
                b'u' if private => Kind::Reply(Probe::KittyKeyboard),
                b'n' if matches!(params, "0" | "3") => Kind::Reply(Probe::Dsr),
                // 光标位置报告。带修饰键的 F3 也是这个形状，这里无法区分。
                b'R' if is_cursor_report(params) => Kind::Reply(Probe::Dsr),
                _ => return,
            }
        } else {
            match (fin, params) {
                (b'h' | b'l', _) if private && params[1..].split(';').any(|p| p == "2026") => {
                    let payload = if fin == b'h' { "on" } else { "off" }.to_string();
                    found.push(Finding {
                        t_ms,
                        kind: Kind::SyncOutput,
                        payload,
                    });
                    return;
                }
                (b'c', "" | "0") => Kind::Query(Probe::Da1),
                (b'c', ">" | ">0") => Kind::Query(Probe::Da2),
                (b'q', ">" | ">0") => Kind::Query(Probe::XtVersion),
                (b'p', _) if private && params.ends_with('$') => Kind::Query(Probe::Decrqm),
                (b'u', "?") => Kind::Query(Probe::KittyKeyboard),
                (b'n', "5" | "6") => Kind::Query(Probe::Dsr),
                _ => return,
            }
        };
        found.push(Finding {
            t_ms,
            kind,
            payload: format!("{params}{}", fin as char),
        });
    }
}

fn is_cursor_report(params: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    params
        .split_once(';')
        .is_some_and(|(row, col)| digits(row) && digits(col))
}

/// 按记录顺序扫描：输出方向找 agent 信号与终端查询，输入方向找终端应答。
pub fn scan(records: &[Record]) -> Vec<Finding> {
    let mut output = Scanner::new(false);
    let mut input = Scanner::new(true);
    let mut found = Vec::new();
    for r in records {
        match r.dir {
            DIR_OUTPUT => output.feed(r.t_ms, &r.bytes, &mut found),
            DIR_INPUT => input.feed(r.t_ms, &r.bytes, &mut found),
            _ => {}
        }
    }
    found
}
