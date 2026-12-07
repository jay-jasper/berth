//! 阻塞客户端（测试与 CLI 用）：握手、命令、查询，并把收到的补丁应用到本地快照。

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

pub struct Client {
    stream: FrameStream<Stream>,
    snapshot: Snapshot,
    next_id: u64,
}

impl Client {
    pub fn connect(paths: &Paths, kind: ClientKind) -> Result<Client, ClientError> {
        let socket = paths.daemon_socket().map_err(ClientError::Connect)?;
        let stream = connect_stream(&socket).map_err(ClientError::Connect)?;
        let mut stream = FrameStream::new(stream);
        write_frame(
            stream.get_mut(),
            &Frame::Hello(Hello {
                proto_major: PROTO_MAJOR,
                proto_minor: PROTO_MINOR,
                client_id: new_instance_id(),
                resume: None,
                client_kind: kind as i32,
                platform: platform() as i32,
            }),
        )?;
        match stream.read()? {
            Some(Frame::HelloAck(a)) if a.rejected.is_empty() => {}
            Some(Frame::HelloAck(a)) => return Err(ClientError::Refused(a.rejected)),
            None => return Err(ClientError::Closed),
            Some(other) => return Err(ClientError::Unexpected(format!("{:?}", other.kind()))),
        }
        let snapshot = match stream.read()? {
            Some(Frame::Snapshot(s)) => s,
            None => return Err(ClientError::Closed),
            Some(other) => return Err(ClientError::Unexpected(format!("{:?}", other.kind()))),
        };
        Ok(Client {
            stream,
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

    /// 读下一帧；补丁先应用到快照再交给调用方。
    fn next(&mut self) -> Result<Frame, ClientError> {
        let frame = self.stream.read()?.ok_or(ClientError::Closed)?;
        if let Frame::StatePatch(p) = &frame {
            self.apply(p.clone());
        }
        Ok(frame)
    }

    fn send(&mut self, f: &Frame) -> Result<(), ClientError> {
        write_frame(self.stream.get_mut(), f)?;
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
            self.stream
                .get_mut()
                .set_recv_timeout(Some(left.min(Duration::from_millis(100))))
                .map_err(ClientError::Connect)?;
            let r = self.next();
            let _ = self.stream.get_mut().set_recv_timeout(None);
            match r {
                Ok(_) => {}
                Err(ClientError::Frame(FrameError::Io(e)))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// 交出连接（计划 4 的 attach 接管）。
    pub fn into_stream(self) -> FrameStream<Stream> {
        self.stream
    }
}
