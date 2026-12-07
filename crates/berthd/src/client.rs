//! 阻塞客户端（测试与 CLI 用）：握手、命令、查询，并把收到的补丁应用到本地快照。

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::Stream as _;
use term_proto::frame::FrameError;
use term_proto::frame_msg::Frame;
use term_proto::io::{FrameStream, write_frame};
use term_proto::msg::*;

use crate::ids::new_instance_id;
use crate::paths::Paths;

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("connect: {0}")]
    Connect(std::io::Error),
    #[error("protocol: {0}")]
    Frame(#[from] FrameError),
    #[error("daemon refused the connection: {0}")]
    Refused(String),
    #[error("{reason:?}: {message}")]
    Rejected { reason: Reason, message: String },
    #[error("connection closed by the daemon")]
    Closed,
    #[error("unexpected reply: {0}")]
    Unexpected(String),
    #[error("timed out")]
    Timeout,
}

pub fn connect_stream(socket: &str) -> std::io::Result<Stream> {
    Stream::connect(berth_pty::socket::to_name(socket)?)
}

fn platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::Linux
    }
}

fn rejected(r: Rejected) -> ClientError {
    ClientError::Rejected {
        reason: Reason::try_from(r.reason).unwrap_or(Reason::Unknown),
        message: r.message,
    }
}

/// `&Stream` 同时实现 Read 与 Write：读线程与调用方共享同一个连接。
struct Shared(Arc<Stream>);

impl std::io::Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buf)
    }
}

/// 阻塞客户端。帧由一个后台线程读进通道：等待用通道的超时实现，不依赖 socket 的读超时
/// （Windows 命名管道不支持 `set_recv_timeout`）。丢弃时发 `Bye`，daemon 随即关闭连接，读线程结束。
pub struct Client {
    stream: Arc<Stream>,
    frames: Receiver<Result<Frame, ClientError>>,
    snapshot: Snapshot,
    next_id: u64,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = write_frame(&mut &*self.stream, &Frame::Bye(Bye {}));
    }
}

fn spawn_reader(stream: Arc<Stream>) -> Receiver<Result<Frame, ClientError>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut frames = FrameStream::new(Shared(stream));
        loop {
            let item = match frames.read() {
                Ok(Some(f)) => Ok(f),
                Ok(None) => Err(ClientError::Closed),
                Err(e) => Err(ClientError::Frame(e)),
            };
            let last = item.is_err();
            if tx.send(item).is_err() || last {
                return;
            }
        }
    });
    rx
}

impl Client {
    pub fn connect(paths: &Paths, kind: ClientKind) -> Result<Client, ClientError> {
        let socket = paths.daemon_socket().map_err(ClientError::Connect)?;
        let stream = Arc::new(connect_stream(&socket).map_err(ClientError::Connect)?);
        write_frame(
            &mut &*stream,
            &Frame::Hello(Hello {
                proto_major: PROTO_MAJOR,
                proto_minor: PROTO_MINOR,
                client_id: new_instance_id(),
                resume: None,
                client_kind: kind as i32,
                platform: platform() as i32,
            }),
        )?;
        let frames = spawn_reader(stream.clone());
        let recv = || frames.recv().unwrap_or(Err(ClientError::Closed));
        match recv()? {
            Frame::HelloAck(a) if a.rejected.is_empty() => {}
            Frame::HelloAck(a) => return Err(ClientError::Refused(a.rejected)),
            other => return Err(ClientError::Unexpected(format!("{:?}", other.kind()))),
        }
        let snapshot = match recv()? {
            Frame::Snapshot(s) => s,
            other => return Err(ClientError::Unexpected(format!("{:?}", other.kind()))),
        };
        Ok(Client {
            stream,
            frames,
            snapshot,
            next_id: 1,
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    fn apply(&mut self, patch: StatePatch) {
        self.snapshot.epoch = patch.epoch;
        for op in patch.ops {
            match op.op {
                Some(state_op::Op::UpsertPane(p)) => {
                    match self.snapshot.panes.iter_mut().find(|x| x.id == p.id) {
                        Some(slot) => *slot = p,
                        None => self.snapshot.panes.push(p),
                    }
                }
                Some(state_op::Op::RemovePane(r)) => self.snapshot.panes.retain(|x| x.id != r.id),
                None => {}
            }
        }
    }

    fn accept(&mut self, item: Result<Frame, ClientError>) -> Result<Frame, ClientError> {
        let frame = item?;
        if let Frame::StatePatch(p) = &frame {
            self.apply(p.clone());
        }
        Ok(frame)
    }

    /// 读下一帧；补丁先应用到快照再交给调用方。
    fn next(&mut self) -> Result<Frame, ClientError> {
        let item = self.frames.recv().unwrap_or(Err(ClientError::Closed));
        self.accept(item)
    }

    fn send(&mut self, f: &Frame) -> Result<(), ClientError> {
        write_frame(&mut &*self.stream, f)?;
        Ok(())
    }

    pub fn command(&mut self, cmd: command_envelope::Command) -> Result<CommandReply, ClientError> {
        let cmd_id = self.next_id;
        self.next_id += 1;
        self.send(&Frame::Command(CommandEnvelope {
            cmd_id,
            base_epoch: self.snapshot.epoch,
            command: Some(cmd),
        }))?;
        loop {
            if let Frame::CommandReply(r) = self.next()? {
                let id = match &r.reply {
                    Some(command_reply::Reply::Ack(a)) => a.cmd_id,
                    Some(command_reply::Reply::Rejected(x)) => x.cmd_id,
                    None => continue,
                };
                if id == cmd_id {
                    return Ok(r);
                }
            }
        }
    }

    pub fn capture(&mut self, pane: &str, lines: u32) -> Result<String, ClientError> {
        let req_id = self.next_id;
        self.next_id += 1;
        self.send(&Frame::Request(Request {
            req_id,
            req: Some(request::Req::Capture(Capture {
                pane: pane.into(),
                lines,
            })),
        }))?;
        loop {
            if let Frame::Response(r) = self.next()?
                && r.req_id == req_id
            {
                return match r.resp {
                    Some(response::Resp::CaptureText(t)) => Ok(t),
                    Some(response::Resp::Error(e)) => Err(rejected(e)),
                    None => Err(ClientError::Unexpected("empty response".into())),
                };
            }
        }
    }

    pub fn input(&mut self, pane: &str, ev: pane_input::Event) -> Result<(), ClientError> {
        self.send(&Frame::PaneInput(PaneInput {
            pane: pane.into(),
            event: Some(ev),
        }))
    }

    pub fn resize(&mut self, pane: &str, cols: u16, rows: u16) -> Result<(), ClientError> {
        self.send(&Frame::PaneResize(PaneResize {
            pane: pane.into(),
            cols: u32::from(cols),
            rows: u32::from(rows),
        }))
    }

    /// 读补丁直到 `done(快照)` 为真。
    pub fn wait(
        &mut self,
        timeout: Duration,
        done: impl Fn(&Snapshot) -> bool,
    ) -> Result<(), ClientError> {
        let deadline = Instant::now() + timeout;
        while !done(&self.snapshot) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ClientError::Timeout);
            }
            match self.frames.recv_timeout(left) {
                Ok(item) => {
                    self.accept(item)?;
                }
                Err(RecvTimeoutError::Timeout) => return Err(ClientError::Timeout),
                Err(RecvTimeoutError::Disconnected) => return Err(ClientError::Closed),
            }
        }
        Ok(())
    }
}
