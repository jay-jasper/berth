//! 帧 ↔ 消息。

use prost::Message;

use crate::frame::{FrameError, FrameKind, RawFrame, encode_raw};
use crate::msg::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    Hello(Hello),
    HelloAck(HelloAck),
    Command(CommandEnvelope),
    CommandReply(CommandReply),
    StatePatch(StatePatch),
    Snapshot(Snapshot),
    Ping(Ping),
    Pong(Pong),
    Bye(Bye),
    PaneInput(PaneInput),
    PaneResize(PaneResize),
    Request(Request),
    Response(Response),
    Attach(Attach),
    AttachReply(AttachReply),
    AttachOutput(AttachOutput),
    Detach(Detach),
    Detached(Detached),
    ScreenSnapshot(ScreenSnapshot),
    ScreenDelta(ScreenDelta),
    Subscribe(Subscribe),
    PaneActivity(PaneActivity),
    ImageFetch(ImageFetch),
    ImageData(ImageData),
    HistoryFetch(HistoryFetch),
    HistoryRows(HistoryRows),
    TextFetch(TextFetch),
    TextData(TextData),
    ClipboardWrite(ClipboardWrite),
    CommandFetch(CommandFetch),
    CommandInfo(CommandInfo),
    FindFetch(FindFetch),
    FindHits(FindHits),
    OpenUrl(OpenUrl),
}

fn decode<M: Message + Default>(payload: &[u8]) -> Result<M, FrameError> {
    M::decode(payload).map_err(|e| FrameError::Decode(e.to_string()))
}

impl Frame {
    /// 窗口一块一块要来的大块数据（图片、历史、选区文本）有多少字节；别的帧是 0。
    pub fn bulk_bytes(&self) -> usize {
        match self {
            Frame::ImageData(d) => d.bytes.len(),
            Frame::HistoryRows(r) => r.encoded_len(),
            Frame::TextData(t) => t.text.len(),
            Frame::CommandInfo(c) => c.encoded_len(),
            Frame::FindHits(h) => h.encoded_len(),
            _ => 0,
        }
    }

    /// 排在发送队列里要计的字节：大块数据，加上屏幕帧（daemon 按它限制每个连接排着的总量）。
    pub fn queued_bytes(&self) -> usize {
        match self {
            Frame::ScreenSnapshot(s) => s.encoded_len(),
            Frame::ScreenDelta(d) => d.encoded_len(),
            f => f.bulk_bytes(),
        }
    }

    pub fn kind(&self) -> FrameKind {
        match self {
            Frame::Hello(_) => FrameKind::Hello,
            Frame::HelloAck(_) => FrameKind::HelloAck,
            Frame::Command(_) => FrameKind::Command,
            Frame::CommandReply(_) => FrameKind::CommandReply,
            Frame::StatePatch(_) => FrameKind::StatePatch,
            Frame::Snapshot(_) => FrameKind::Snapshot,
            Frame::Ping(_) => FrameKind::Ping,
            Frame::Pong(_) => FrameKind::Pong,
            Frame::Bye(_) => FrameKind::Bye,
            Frame::PaneInput(_) => FrameKind::PaneInput,
            Frame::PaneResize(_) => FrameKind::PaneResize,
            Frame::Request(_) => FrameKind::Request,
            Frame::Response(_) => FrameKind::Response,
            Frame::Attach(_) => FrameKind::Attach,
            Frame::AttachReply(_) => FrameKind::AttachReply,
            Frame::AttachOutput(_) => FrameKind::AttachOutput,
            Frame::Detach(_) => FrameKind::Detach,
            Frame::Detached(_) => FrameKind::Detached,
            Frame::ScreenSnapshot(_) => FrameKind::ScreenSnapshot,
            Frame::ScreenDelta(_) => FrameKind::ScreenDelta,
            Frame::Subscribe(_) => FrameKind::Subscribe,
            Frame::PaneActivity(_) => FrameKind::PaneActivity,
            Frame::ImageFetch(_) => FrameKind::ImageFetch,
            Frame::ImageData(_) => FrameKind::ImageData,
            Frame::HistoryFetch(_) => FrameKind::HistoryFetch,
            Frame::HistoryRows(_) => FrameKind::HistoryRows,
            Frame::TextFetch(_) => FrameKind::TextFetch,
            Frame::TextData(_) => FrameKind::TextData,
            Frame::ClipboardWrite(_) => FrameKind::ClipboardWrite,
            Frame::CommandFetch(_) => FrameKind::CommandFetch,
            Frame::CommandInfo(_) => FrameKind::CommandInfo,
            Frame::FindFetch(_) => FrameKind::FindFetch,
            Frame::FindHits(_) => FrameKind::FindHits,
            Frame::OpenUrl(_) => FrameKind::OpenUrl,
        }
    }

    fn payload(&self) -> Vec<u8> {
        match self {
            Frame::Hello(m) => m.encode_to_vec(),
            Frame::HelloAck(m) => m.encode_to_vec(),
            Frame::Command(m) => m.encode_to_vec(),
            Frame::CommandReply(m) => m.encode_to_vec(),
            Frame::StatePatch(m) => m.encode_to_vec(),
            Frame::Snapshot(m) => m.encode_to_vec(),
            Frame::Ping(m) => m.encode_to_vec(),
            Frame::Pong(m) => m.encode_to_vec(),
            Frame::Bye(m) => m.encode_to_vec(),
            Frame::PaneInput(m) => m.encode_to_vec(),
            Frame::PaneResize(m) => m.encode_to_vec(),
            Frame::Request(m) => m.encode_to_vec(),
            Frame::Response(m) => m.encode_to_vec(),
            Frame::Attach(m) => m.encode_to_vec(),
            Frame::AttachReply(m) => m.encode_to_vec(),
            Frame::AttachOutput(m) => m.encode_to_vec(),
            Frame::Detach(m) => m.encode_to_vec(),
            Frame::Detached(m) => m.encode_to_vec(),
            Frame::ScreenSnapshot(m) => m.encode_to_vec(),
            Frame::ScreenDelta(m) => m.encode_to_vec(),
            Frame::Subscribe(m) => m.encode_to_vec(),
            Frame::PaneActivity(m) => m.encode_to_vec(),
            Frame::ImageFetch(m) => m.encode_to_vec(),
            Frame::ImageData(m) => m.encode_to_vec(),
            Frame::HistoryFetch(m) => m.encode_to_vec(),
            Frame::HistoryRows(m) => m.encode_to_vec(),
            Frame::TextFetch(m) => m.encode_to_vec(),
            Frame::TextData(m) => m.encode_to_vec(),
            Frame::ClipboardWrite(m) => m.encode_to_vec(),
            Frame::CommandFetch(m) => m.encode_to_vec(),
            Frame::CommandInfo(m) => m.encode_to_vec(),
            Frame::FindFetch(m) => m.encode_to_vec(),
            Frame::FindHits(m) => m.encode_to_vec(),
            Frame::OpenUrl(m) => m.encode_to_vec(),
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        encode_raw(self.kind() as u8, 0, &self.payload())
    }

    /// 未知种类与 S1 未实现的保留种类返回 `Ok(None)`（调用方跳过该帧）。
    pub fn decode(raw: &RawFrame) -> Result<Option<Frame>, FrameError> {
        let p = raw.payload.as_slice();
        let Some(kind) = FrameKind::from_u8(raw.kind) else {
            return Ok(None);
        };
        Ok(Some(match kind {
            FrameKind::Hello => Frame::Hello(decode(p)?),
            FrameKind::HelloAck => Frame::HelloAck(decode(p)?),
            FrameKind::Command => Frame::Command(decode(p)?),
            FrameKind::CommandReply => Frame::CommandReply(decode(p)?),
            FrameKind::StatePatch => Frame::StatePatch(decode(p)?),
            FrameKind::Snapshot => Frame::Snapshot(decode(p)?),
            FrameKind::Ping => Frame::Ping(decode(p)?),
            FrameKind::Pong => Frame::Pong(decode(p)?),
            FrameKind::Bye => Frame::Bye(decode(p)?),
            FrameKind::PaneInput => Frame::PaneInput(decode(p)?),
            FrameKind::PaneResize => Frame::PaneResize(decode(p)?),
            FrameKind::Request => Frame::Request(decode(p)?),
            FrameKind::Response => Frame::Response(decode(p)?),
            FrameKind::Attach => Frame::Attach(decode(p)?),
            FrameKind::AttachReply => Frame::AttachReply(decode(p)?),
            FrameKind::AttachOutput => Frame::AttachOutput(decode(p)?),
            FrameKind::Detach => Frame::Detach(decode(p)?),
            FrameKind::Detached => Frame::Detached(decode(p)?),
            FrameKind::ScreenSnapshot => Frame::ScreenSnapshot(decode(p)?),
            FrameKind::ScreenDelta => Frame::ScreenDelta(decode(p)?),
            FrameKind::Subscribe => Frame::Subscribe(decode(p)?),
            FrameKind::PaneActivity => Frame::PaneActivity(decode(p)?),
            FrameKind::ImageFetch => Frame::ImageFetch(decode(p)?),
            FrameKind::ImageData => Frame::ImageData(decode(p)?),
            FrameKind::HistoryFetch => Frame::HistoryFetch(decode(p)?),
            FrameKind::HistoryRows => Frame::HistoryRows(decode(p)?),
            FrameKind::TextFetch => Frame::TextFetch(decode(p)?),
            FrameKind::TextData => Frame::TextData(decode(p)?),
            FrameKind::ClipboardWrite => Frame::ClipboardWrite(decode(p)?),
            FrameKind::CommandFetch => Frame::CommandFetch(decode(p)?),
            FrameKind::CommandInfo => Frame::CommandInfo(decode(p)?),
            FrameKind::FindFetch => Frame::FindFetch(decode(p)?),
            FrameKind::FindHits => Frame::FindHits(decode(p)?),
            FrameKind::OpenUrl => Frame::OpenUrl(decode(p)?),
            FrameKind::FetchRows
            | FrameKind::Rows
            | FrameKind::ReverseReq
            | FrameKind::ReverseResp => return Ok(None),
        }))
    }
}
