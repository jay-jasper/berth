//! 帧：`len: u32`（小端，不含自身）`| kind: u8 | flags: u8 | payload`（docs/08 第 1.1 节）。

/// kind + flags + 载荷的总长上限。
pub const MAX_FRAME: u32 = 16 * 1024 * 1024;
/// flags bit0：载荷经 zstd 压缩。S1 不支持。
pub const FLAG_ZSTD: u8 = 0x01;

const LEN_BYTES: usize = 4;
/// kind + flags。
const HEADER_BYTES: u32 = 2;

/// 帧种类。0–16 与 docs/08 第 1.1 节一致（12 Ping、24 Pong 拆开）；17–24 是 S1 新增。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameKind {
    Hello = 0,
    HelloAck = 1,
    Command = 2,
    CommandReply = 3,
    StatePatch = 4,
    Snapshot = 5,
    ScreenDelta = 6,
    ScreenSnapshot = 7,
    FetchRows = 8,
    Rows = 9,
    ReverseReq = 10,
    ReverseResp = 11,
    Ping = 12,
    Bye = 13,
    PaneInput = 14,
    PaneResize = 15,
    Subscribe = 16,
    Request = 17,
    Response = 18,
    Attach = 19,
    AttachReply = 20,
    AttachOutput = 21,
    Detach = 22,
    Detached = 23,
    Pong = 24,
    PaneActivity = 25,
    ImageFetch = 26,
    ImageData = 27,
    HistoryFetch = 28,
    HistoryRows = 29,
    TextFetch = 30,
    TextData = 31,
    ClipboardWrite = 32,
    CommandFetch = 33,
    CommandInfo = 34,
    FindFetch = 35,
    FindHits = 36,
    OpenUrl = 37,
}

impl FrameKind {
    const ALL: [FrameKind; 38] = [
        FrameKind::Hello,
        FrameKind::HelloAck,
        FrameKind::Command,
        FrameKind::CommandReply,
        FrameKind::StatePatch,
        FrameKind::Snapshot,
        FrameKind::ScreenDelta,
        FrameKind::ScreenSnapshot,
        FrameKind::FetchRows,
        FrameKind::Rows,
        FrameKind::ReverseReq,
        FrameKind::ReverseResp,
        FrameKind::Ping,
        FrameKind::Bye,
        FrameKind::PaneInput,
        FrameKind::PaneResize,
        FrameKind::Subscribe,
        FrameKind::Request,
        FrameKind::Response,
        FrameKind::Attach,
        FrameKind::AttachReply,
        FrameKind::AttachOutput,
        FrameKind::Detach,
        FrameKind::Detached,
        FrameKind::Pong,
        FrameKind::PaneActivity,
        FrameKind::ImageFetch,
        FrameKind::ImageData,
        FrameKind::HistoryFetch,
        FrameKind::HistoryRows,
        FrameKind::TextFetch,
        FrameKind::TextData,
        FrameKind::ClipboardWrite,
        FrameKind::CommandFetch,
        FrameKind::CommandInfo,
        FrameKind::FindFetch,
        FrameKind::FindHits,
        FrameKind::OpenUrl,
    ];

    pub fn from_u8(v: u8) -> Option<FrameKind> {
        FrameKind::ALL.get(usize::from(v)).copied()
    }

    /// 数据流消息（ADR-0008）：不占 epoch、永不落盘、断线不回放。
    pub fn is_data_stream(self) -> bool {
        matches!(
            self,
            FrameKind::PaneInput
                | FrameKind::PaneResize
                | FrameKind::AttachOutput
                | FrameKind::ScreenDelta
                | FrameKind::ScreenSnapshot
                | FrameKind::Rows
                | FrameKind::Subscribe
                | FrameKind::PaneActivity
                | FrameKind::ImageFetch
                | FrameKind::ImageData
                | FrameKind::HistoryFetch
                | FrameKind::HistoryRows
                | FrameKind::TextFetch
                | FrameKind::TextData
                | FrameKind::ClipboardWrite
                | FrameKind::CommandFetch
                | FrameKind::CommandInfo
                | FrameKind::FindFetch
                | FrameKind::FindHits
        )
    }
}

/// 解出的一帧。kind 保留原始值：未知种类也能表示，由上层决定跳过。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFrame {
    pub kind: u8,
    pub flags: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame too large: {0} bytes")]
    TooLarge(u32),
    #[error("frame length {0} cannot hold the header")]
    TooShort(u32),
    #[error("compressed frames are not supported")]
    Compressed,
    #[error("decode: {0}")]
    Decode(String),
    #[error("unexpected frame kind {0}")]
    UnexpectedKind(u8),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub fn encode_raw(kind: u8, flags: u8, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    let len = u32::try_from(payload.len())
        .ok()
        .and_then(|n| n.checked_add(HEADER_BYTES))
        .filter(|&n| n <= MAX_FRAME)
        .ok_or(FrameError::TooLarge(
            u32::try_from(payload.len()).unwrap_or(u32::MAX),
        ))?;
    let mut out = Vec::with_capacity(LEN_BYTES + len as usize);
    out.extend_from_slice(&len.to_le_bytes());
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(payload);
    Ok(out)
}

/// 增量解析：任意切分的字节流进、完整的帧出。
#[derive(Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    pub fn new() -> FrameReader {
        FrameReader::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// 缓冲里还有没解完的字节（EOF 时据此判断是否截断）。
    pub fn has_partial(&self) -> bool {
        !self.buf.is_empty()
    }

    pub fn next_frame(&mut self) -> Result<Option<RawFrame>, FrameError> {
        let Some(len_bytes) = self.buf.get(..LEN_BYTES) else {
            return Ok(None);
        };
        let len = u32::from_le_bytes(len_bytes.try_into().expect("4 bytes"));
        if len > MAX_FRAME {
            return Err(FrameError::TooLarge(len));
        }
        if len < HEADER_BYTES {
            return Err(FrameError::TooShort(len));
        }
        let total = LEN_BYTES + len as usize;
        if self.buf.len() < total {
            return Ok(None);
        }
        let kind = self.buf[LEN_BYTES];
        let flags = self.buf[LEN_BYTES + 1];
        let payload = self.buf[LEN_BYTES + 2..total].to_vec();
        self.buf.drain(..total);
        if flags & FLAG_ZSTD != 0 {
            return Err(FrameError::Compressed);
        }
        Ok(Some(RawFrame {
            kind,
            flags,
            payload,
        }))
    }
}
