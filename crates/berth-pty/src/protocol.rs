//! 持有进程协议 v0：客户端（P0a 为 berth-app，S1 起为 berthd）与 berth-pty 之间。
//!
//! 帧格式：`len: u32 小端（kind + payload 的字节数，不含自身）| kind: u8 | payload`，整数一律小端。
//!
//! 演进规则（ADR-0009：持有进程比 daemon 活得久，协议只能向后兼容地演进）：
//! - 帧类型只增不改：已发布的 kind 不改含义、不改 payload 布局；新能力用新的 kind。
//! - kind < 0x80 由客户端发给持有进程，kind >= 0x80 由持有进程发给客户端。
//! - 双方都跳过不认识的 kind（解码为 [`Frame::Unknown`]，不是错误）。
//! - 握手由客户端先发 [`Frame::ClientHello`] 给出自己支持的版本区间，持有进程回 [`Frame::Hello`]
//!   （选定的版本）或 [`Frame::Refused`]（没有共同版本，随后关闭连接）。

use std::io::{self, Read, Write};

/// 本实现支持的最高协议版本。
pub const PROTOCOL_VERSION: u16 = 0;
/// 本实现支持的最低协议版本。
pub const MIN_PROTOCOL_VERSION: u16 = 0;
/// `len` 字段的上限（kind + payload 的字节数）。读写两侧用同一个值：超过它的帧既写不出去也读不进来。
pub const MAX_FRAME: u32 = 1 << 20;
/// 单个 Input / Output 帧携带的最大字节数；更长的数据由发送方分成多帧。
pub const MAX_CHUNK: usize = 64 * 1024;
/// `ClientHello::resume_from`：从缓冲里最早的字节开始重放。
pub const RESUME_OLDEST: u64 = 0;
/// `ClientHello::resume_from`：不重放，只要连接之后的新输出。
pub const RESUME_LIVE: u64 = u64::MAX;

/// [`Frame::Error`] 的错误码。
pub mod error_code {
    /// 收到的帧超过 `MAX_FRAME`。
    pub const FRAME_TOO_LARGE: u16 = 1;
    /// 帧的 payload 与它的 kind 不符。
    pub const MALFORMED: u16 = 2;
    /// 连接的第一帧不是 ClientHello。
    pub const HANDSHAKE: u16 = 3;
    /// 等待写入 PTY 的输入超过了持有进程的队列上限。
    pub const INPUT_OVERFLOW: u16 = 4;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// 客户端 → 持有进程：写入 PTY 的字节（已由 term-core 编码）。单帧不超过 `MAX_CHUNK`。
    Input(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
    },
    Kill {
        grace_ms: u32,
    },
    /// 客户端 → 持有进程：一个单元格多少像素。PTY 的窗口大小据此带上像素（程序用 `TIOCGWINSZ` 算图片
    /// 该画多大）。旧的持有进程跳过它。
    CellPixels {
        width: u16,
        height: u16,
    },
    /// 客户端主动断开：持有进程收到后关闭这条连接，进程继续运行。
    Bye,
    /// 客户端 → 持有进程：连接上的第一帧。`resume_from` 是希望收到的第一个输出字节的绝对偏移，
    /// 持有进程会把它夹到自己缓冲的范围内（`RESUME_OLDEST` = 最早的字节，`RESUME_LIVE` = 只要新输出）。
    ClientHello {
        min_version: u16,
        max_version: u16,
        resume_from: u64,
    },
    /// 持有进程 → 客户端：对 ClientHello 的应答。`output_start..output_end` 是此刻缓冲里的字节范围
    /// （自根进程启动起的绝对偏移）；`exited` 为根进程的退出码（尚未退出为 `None`）。
    Hello {
        version: u16,
        root_pid: u32,
        cols: u16,
        rows: u16,
        output_start: u64,
        output_end: u64,
        exited: Option<i32>,
    },
    /// 持有进程 → 客户端：PTY 输出。`offset` 是 `bytes[0]` 自根进程启动起的绝对偏移；
    /// 相邻两帧的偏移不连续说明中间的字节已被环形缓冲覆盖。
    Output {
        offset: u64,
        bytes: Vec<u8>,
    },
    /// 持有进程 → 客户端：根进程已退出，且缓冲的输出都已发完。
    Exited {
        code: i32,
    },
    /// 持有进程 → 客户端：没有共同的协议版本；给出持有进程支持的区间后关闭连接。
    Refused {
        min_version: u16,
        max_version: u16,
    },
    /// 持有进程 → 客户端：出错（见 [`error_code`]），随后关闭连接。
    Error {
        code: u16,
        message: String,
    },
    /// 持有进程 → 客户端：这条连接已被更新的客户端取代，或因长时间不读取而被断开。
    Detached,
    /// 不认识的帧类型：按演进规则跳过。
    Unknown(u8),
}

mod kind {
    pub const INPUT: u8 = 0x01;
    pub const RESIZE: u8 = 0x02;
    pub const KILL: u8 = 0x03;
    pub const BYE: u8 = 0x04;
    pub const CLIENT_HELLO: u8 = 0x05;
    pub const CELL_PIXELS: u8 = 0x06;
    pub const HELLO: u8 = 0x81;
    pub const OUTPUT: u8 = 0x82;
    pub const EXITED: u8 = 0x83;
    pub const REFUSED: u8 = 0x84;
    pub const ERROR: u8 = 0x85;
    pub const DETACHED: u8 = 0x86;
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("frame too large: {0} bytes")]
    TooLarge(u32),
    #[error("malformed payload for frame kind 0x{0:02x}")]
    Malformed(u8),
    #[error("no common protocol version: holder supports {min}..={max}")]
    Version { min: u16, max: u16 },
    #[error("holder reported error {code}: {message}")]
    Remote { code: u16, message: String },
    #[error("unexpected frame kind 0x{0:02x} during handshake")]
    Unexpected(u8),
}

/// 按字段顺序读取 payload 的小游标。
struct Fields<'a> {
    kind: u8,
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        let (head, rest) = self
            .rest
            .split_first_chunk::<N>()
            .ok_or(ProtocolError::Malformed(self.kind))?;
        self.rest = rest;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, ProtocolError> {
        Ok(u16::from_le_bytes(self.take()?))
    }

    fn u32(&mut self) -> Result<u32, ProtocolError> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    fn i32(&mut self) -> Result<i32, ProtocolError> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    fn u64(&mut self) -> Result<u64, ProtocolError> {
        Ok(u64::from_le_bytes(self.take()?))
    }

    fn bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.rest).to_vec()
    }

    /// 定长帧必须正好读完。
    fn end(self, f: Frame) -> Result<Frame, ProtocolError> {
        if self.rest.is_empty() {
            Ok(f)
        } else {
            Err(ProtocolError::Malformed(self.kind))
        }
    }
}

impl Frame {
    /// 这一帧的类型字节。
    pub fn kind(&self) -> u8 {
        match self {
            Frame::Input(_) => kind::INPUT,
            Frame::Resize { .. } => kind::RESIZE,
            Frame::Kill { .. } => kind::KILL,
            Frame::CellPixels { .. } => kind::CELL_PIXELS,
            Frame::Bye => kind::BYE,
            Frame::ClientHello { .. } => kind::CLIENT_HELLO,
            Frame::Hello { .. } => kind::HELLO,
            Frame::Output { .. } => kind::OUTPUT,
            Frame::Exited { .. } => kind::EXITED,
            Frame::Refused { .. } => kind::REFUSED,
            Frame::Error { .. } => kind::ERROR,
            Frame::Detached => kind::DETACHED,
            Frame::Unknown(k) => *k,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut p: Vec<u8> = Vec::new();
        match self {
            Frame::Input(b) => p.extend_from_slice(b),
            Frame::Resize { cols, rows } => {
                p.extend_from_slice(&cols.to_le_bytes());
                p.extend_from_slice(&rows.to_le_bytes());
            }
            Frame::Kill { grace_ms } => p.extend_from_slice(&grace_ms.to_le_bytes()),
            Frame::CellPixels { width, height } => {
                p.extend_from_slice(&width.to_le_bytes());
                p.extend_from_slice(&height.to_le_bytes());
            }
            Frame::ClientHello {
                min_version,
                max_version,
                resume_from,
            } => {
                p.extend_from_slice(&min_version.to_le_bytes());
                p.extend_from_slice(&max_version.to_le_bytes());
                p.extend_from_slice(&resume_from.to_le_bytes());
            }
            Frame::Hello {
                version,
                root_pid,
                cols,
                rows,
                output_start,
                output_end,
                exited,
            } => {
                p.extend_from_slice(&version.to_le_bytes());
                p.extend_from_slice(&root_pid.to_le_bytes());
                p.extend_from_slice(&cols.to_le_bytes());
                p.extend_from_slice(&rows.to_le_bytes());
                p.extend_from_slice(&output_start.to_le_bytes());
                p.extend_from_slice(&output_end.to_le_bytes());
                p.push(u8::from(exited.is_some()));
                p.extend_from_slice(&exited.unwrap_or(0).to_le_bytes());
            }
            Frame::Output { offset, bytes } => {
                p.extend_from_slice(&offset.to_le_bytes());
                p.extend_from_slice(bytes);
            }
            Frame::Exited { code } => p.extend_from_slice(&code.to_le_bytes()),
            Frame::Refused {
                min_version,
                max_version,
            } => {
                p.extend_from_slice(&min_version.to_le_bytes());
                p.extend_from_slice(&max_version.to_le_bytes());
            }
            Frame::Error { code, message } => {
                p.extend_from_slice(&code.to_le_bytes());
                p.extend_from_slice(message.as_bytes());
            }
            Frame::Bye | Frame::Detached | Frame::Unknown(_) => {}
        }
        let len = u32::try_from(p.len() + 1).unwrap_or(u32::MAX);
        let mut out = Vec::with_capacity(5 + p.len());
        out.extend_from_slice(&len.to_le_bytes());
        out.push(self.kind());
        out.extend_from_slice(&p);
        out
    }

    fn decode(k: u8, payload: &[u8]) -> Result<Frame, ProtocolError> {
        let mut f = Fields {
            kind: k,
            rest: payload,
        };
        match k {
            kind::INPUT => Ok(Frame::Input(f.bytes())),
            kind::RESIZE => {
                let frame = Frame::Resize {
                    cols: f.u16()?,
                    rows: f.u16()?,
                };
                f.end(frame)
            }
            kind::KILL => {
                let frame = Frame::Kill { grace_ms: f.u32()? };
                f.end(frame)
            }
            kind::CELL_PIXELS => {
                let frame = Frame::CellPixels {
                    width: f.u16()?,
                    height: f.u16()?,
                };
                f.end(frame)
            }
            kind::BYE => f.end(Frame::Bye),
            kind::CLIENT_HELLO => {
                let frame = Frame::ClientHello {
                    min_version: f.u16()?,
                    max_version: f.u16()?,
                    resume_from: f.u64()?,
                };
                f.end(frame)
            }
            kind::HELLO => {
                let (version, root_pid, cols, rows) = (f.u16()?, f.u32()?, f.u16()?, f.u16()?);
                let (output_start, output_end) = (f.u64()?, f.u64()?);
                let (has_exit, code) = (f.u8()?, f.i32()?);
                let exited = match has_exit {
                    0 => None,
                    1 => Some(code),
                    _ => return Err(ProtocolError::Malformed(k)),
                };
                f.end(Frame::Hello {
                    version,
                    root_pid,
                    cols,
                    rows,
                    output_start,
                    output_end,
                    exited,
                })
            }
            kind::OUTPUT => Ok(Frame::Output {
                offset: f.u64()?,
                bytes: f.bytes(),
            }),
            kind::EXITED => {
                let frame = Frame::Exited { code: f.i32()? };
                f.end(frame)
            }
            kind::REFUSED => {
                let frame = Frame::Refused {
                    min_version: f.u16()?,
                    max_version: f.u16()?,
                };
                f.end(frame)
            }
            kind::ERROR => {
                let code = f.u16()?;
                Ok(Frame::Error {
                    code,
                    message: String::from_utf8_lossy(&f.bytes()).into_owned(),
                })
            }
            kind::DETACHED => f.end(Frame::Detached),
            other => Ok(Frame::Unknown(other)),
        }
    }
}

/// 持有进程一侧的版本协商：从客户端给出的区间里选出双方都支持的最高版本。
pub fn negotiate(min_version: u16, max_version: u16) -> Option<u16> {
    (MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION)
        .rev()
        .find(|v| (min_version..=max_version).contains(v))
}

/// 写一帧。超过 `MAX_FRAME` 的帧返回 `InvalidInput`，不会写出任何字节。
/// 把一个 Output 帧编进 `out`（先清空），字节可以分成两段（环形缓冲的两半）。
/// 持有进程每条连接复用同一块 `out`，发输出时不再每帧分配。
pub fn encode_output(out: &mut Vec<u8>, offset: u64, parts: [&[u8]; 2]) {
    let n = parts[0].len() + parts[1].len();
    out.clear();
    out.extend_from_slice(&u32::try_from(9 + n).unwrap_or(u32::MAX).to_le_bytes());
    out.push(kind::OUTPUT);
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(parts[0]);
    out.extend_from_slice(parts[1]);
}

pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    let bytes = f.encode();
    if bytes.len() - 4 > MAX_FRAME as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame exceeds MAX_FRAME",
        ));
    }
    w.write_all(&bytes)?;
    w.flush()
}

/// 读一帧。不认识的 kind 返回 `Frame::Unknown`（payload 已被读走，流保持同步）。
pub fn read_frame(r: &mut impl Read) -> Result<Frame, ProtocolError> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len == 0 {
        return Err(ProtocolError::Malformed(0));
    }
    if len > MAX_FRAME {
        return Err(ProtocolError::TooLarge(len));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Frame::decode(buf[0], &buf[1..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_output_matches_frame_encode() {
        let mut out = vec![9; 3];
        encode_output(&mut out, 42, [b"ab", b"cde"]);
        let frame = Frame::Output {
            offset: 42,
            bytes: b"abcde".to_vec(),
        };
        assert_eq!(out, frame.encode());
    }
}
