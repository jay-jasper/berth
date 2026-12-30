//! 阻塞客户端（测试与 CLI 用）：握手、命令、查询，并把收到的补丁应用到本地快照。

use berth_i18n::tr;
use std::collections::VecDeque;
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
use crate::pipe::Pipe;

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
    /// 传输命令（`ssh …`）没连上就退出了：它在 stderr 上说的话（S6e）。
    #[error("{0}")]
    Transport(String),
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

/// `&Pipe` 同时实现 Read 与 Write：读线程与调用方共享同一个连接。
struct Shared(Arc<Pipe>);

impl std::io::Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (&*self.0).read(buf)
    }
}

/// 阻塞客户端。帧由一个后台线程读进通道：等待用通道的超时实现，不依赖 socket 的读超时
/// （Windows 命名管道不支持 `set_recv_timeout`）。丢弃时发 `Bye`，daemon 随即关闭连接，读线程结束。
pub struct Client {
    stream: Arc<Pipe>,
    frames: Receiver<Result<Frame, ClientError>>,
    snapshot: Snapshot,
    next_id: u64,
    /// 连接已交给 attach 会话：丢弃时不发 Bye。
    handed_off: bool,
    /// 收到但还没被 `next_screen` 取走的屏幕帧与 `PaneActivity`（别的读帧路径遇到也放进来）。
    screen: VecDeque<ScreenFrame>,
    /// daemon 握手时说的要告诉用户的事（S6e）。
    warnings: Vec<String>,
    /// daemon 的版本（握手时报的）。
    daemon_version: String,
}

/// 屏幕订阅的帧与 pane 的输出计数（S1b）。
#[derive(Clone, Debug, PartialEq)]
pub enum ScreenFrame {
    Snapshot(ScreenSnapshot),
    Delta(ScreenDelta),
    Activity(PaneActivity),
}

impl Drop for Client {
    fn drop(&mut self) {
        if !self.handed_off {
            let _ = write_frame(&mut &*self.stream, &Frame::Bye(Bye {}));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AttachEvent {
    /// pane 的原始输出（第一块是 attach 画面）。
    Output(Vec<u8>),
    Detached(DetachReason),
    /// 连接断开（daemon 退出或崩溃）。
    Closed,
}

/// attach 端的写入句柄：与会话共享同一个连接，可交给另一个线程。
#[derive(Clone)]
pub struct AttachWriter {
    stream: Arc<Pipe>,
    pane: String,
    /// 输入线程与主线程都会写：一帧要整块写完，不能交错。
    lock: Arc<std::sync::Mutex<()>>,
}

impl AttachWriter {
    fn send(&self, f: &Frame) -> Result<(), ClientError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        write_frame(&mut &*self.stream, f)?;
        Ok(())
    }

    pub fn send_input(&self, bytes: &[u8]) -> Result<(), ClientError> {
        self.send(&Frame::PaneInput(PaneInput {
            pane: self.pane.clone(),
            event: Some(pane_input::Event::Raw(bytes.to_vec())),
        }))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), ClientError> {
        self.send(&Frame::PaneResize(PaneResize {
            pane: self.pane.clone(),
            cols: u32::from(cols),
            rows: u32::from(rows),
            // attach 端是别人的终端：不知道它的单元格多大。
            ..Default::default()
        }))
    }

    pub fn detach(&self) -> Result<(), ClientError> {
        self.send(&Frame::Detach(Detach {}))
    }
}

/// 一个 attach 会话（S1 规格 5.5）。丢弃时发 Bye（daemon 把它当作脱离）。
pub struct AttachSession {
    writer: AttachWriter,
    frames: Receiver<Result<Frame, ClientError>>,
}

impl Drop for AttachSession {
    fn drop(&mut self) {
        let _ = self.writer.send(&Frame::Bye(Bye {}));
    }
}

impl AttachSession {
    fn map(item: Result<Frame, ClientError>) -> Option<AttachEvent> {
        match item {
            Ok(Frame::AttachOutput(o)) => Some(AttachEvent::Output(o.bytes)),
            Ok(Frame::Detached(d)) => Some(AttachEvent::Detached(
                DetachReason::try_from(d.reason).unwrap_or(DetachReason::Unknown),
            )),
            Ok(Frame::Bye(_)) | Err(_) => Some(AttachEvent::Closed),
            Ok(_) => None, // 补丁等与 attach 无关的帧
        }
    }

    /// 等下一个事件，最多 `timeout`；超时返回 None。
    pub fn recv_timeout(&mut self, timeout: Duration) -> Result<Option<AttachEvent>, ClientError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(item) => {
                    if let Some(ev) = Self::map(item) {
                        return Ok(Some(ev));
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => return Ok(Some(AttachEvent::Closed)),
            }
        }
    }

    pub fn recv(&mut self) -> AttachEvent {
        loop {
            match self.frames.recv() {
                Ok(item) => {
                    if let Some(ev) = Self::map(item) {
                        return ev;
                    }
                }
                Err(_) => return AttachEvent::Closed,
            }
        }
    }

    pub fn writer(&self) -> AttachWriter {
        self.writer.clone()
    }

    pub fn send_input(&mut self, bytes: &[u8]) -> Result<(), ClientError> {
        self.writer.send_input(bytes)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), ClientError> {
        self.writer.resize(cols, rows)
    }

    pub fn detach(&mut self) -> Result<(), ClientError> {
        self.writer.detach()
    }
}

fn spawn_reader(stream: Arc<Pipe>) -> Receiver<Result<Frame, ClientError>> {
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

/// 把一个状态补丁应用到快照上（客户端各自保存的状态镜像用）。
pub fn apply_patch(snapshot: &mut Snapshot, patch: StatePatch) {
    snapshot.epoch = patch.epoch;
    for op in patch.ops {
        match op.op {
            Some(state_op::Op::UpsertPane(p)) => {
                match snapshot.panes.iter_mut().find(|x| x.id == p.id) {
                    Some(slot) => *slot = p,
                    None => snapshot.panes.push(p),
                }
            }
            Some(state_op::Op::RemovePane(r)) => snapshot.panes.retain(|x| x.id != r.id),
            Some(state_op::Op::UpsertAttention(a)) => {
                match snapshot.attention.iter_mut().find(|x| x.id == a.id) {
                    Some(slot) => *slot = a,
                    None => snapshot.attention.push(a),
                }
            }
            Some(state_op::Op::RemoveAttention(r)) => snapshot.attention.retain(|x| x.id != r.id),
            Some(state_op::Op::UpsertFeed(f)) => {
                match snapshot.feed.iter_mut().find(|x| x.id == f.id) {
                    Some(slot) => *slot = f,
                    None => snapshot.feed.push(f),
                }
            }
            Some(state_op::Op::RemoveFeed(r)) => snapshot.feed.retain(|x| x.id != r.id),
            Some(state_op::Op::UpsertRepo(r)) => {
                match snapshot.repos.iter_mut().find(|x| x.root == r.root) {
                    Some(slot) => *slot = r,
                    None => snapshot.repos.push(r),
                }
            }
            Some(state_op::Op::RemoveRepo(r)) => snapshot.repos.retain(|x| x.root != r.root),
            Some(state_op::Op::UpsertWorkspace(w)) => {
                match snapshot.workspaces.iter_mut().find(|x| x.id == w.id) {
                    Some(slot) => *slot = w,
                    None => snapshot.workspaces.push(w),
                }
            }
            Some(state_op::Op::RemoveWorkspace(r)) => snapshot.workspaces.retain(|x| x.id != r.id),
            Some(state_op::Op::Windows(w)) => snapshot.windows = w.windows,
            Some(state_op::Op::UpsertWorktree(w)) => {
                match snapshot.worktrees.iter_mut().find(|x| x.id == w.id) {
                    Some(slot) => *slot = w,
                    None => snapshot.worktrees.push(w),
                }
            }
            Some(state_op::Op::RemoveWorktree(r)) => snapshot.worktrees.retain(|x| x.id != r.id),
            // 通知与审查的变化不是状态（S2b、S3b）。
            Some(
                state_op::Op::Notify(_)
                | state_op::Op::ReviewChanged(_)
                | state_op::Op::OpenWindow(_),
            ) => {}
            None => {}
        }
    }
}

impl Client {
    pub fn connect(paths: &Paths, kind: ClientKind) -> Result<Client, ClientError> {
        Client::handshake(paths, kind, None, None)
    }

    /// 握手最多等 `timeout`（诊断用：daemon 卡住时不能跟着卡住）。
    pub fn connect_within(
        paths: &Paths,
        kind: ClientKind,
        timeout: Duration,
    ) -> Result<Client, ClientError> {
        Client::handshake(paths, kind, None, Some(Instant::now() + timeout))
    }

    /// 带着上次的快照重连（S1b）：同一个 daemon 实例时它只补发错过的补丁，应用到 `base` 上；
    /// 实例不同（或补丁已经不全）时回一份全量快照，替换 `base`。
    pub fn connect_resume(
        paths: &Paths,
        kind: ClientKind,
        base: Snapshot,
    ) -> Result<Client, ClientError> {
        Client::handshake(paths, kind, Some(base), None)
    }

    /// 经一个传输命令连（S6e：`ssh host berth daemon proxy --stdio`）：它的 stdin/stdout 就是帧通道。
    /// `cmd` 的标准输入输出由这里设成管道。`base`：上次的快照（断线后追平）。
    /// 握手最多等 `timeout`（传输命令卡在连接、等输入时不会一直等），超时就结束它。
    pub fn connect_command(
        mut cmd: std::process::Command,
        kind: ClientKind,
        base: Option<Snapshot>,
        timeout: Duration,
    ) -> Result<Client, ClientError> {
        use std::process::Stdio;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // 从窗口程序起 ssh.exe：不弹控制台窗口。
            cmd.creation_flags(0x0800_0000);
        }
        let child = cmd.spawn().map_err(ClientError::Connect)?;
        let pipe = Arc::new(Pipe::child(child).map_err(ClientError::Connect)?);
        let deadline = Instant::now() + timeout;
        Client::handshake_on(pipe.clone(), kind, base, Some(deadline)).map_err(|e| {
            if matches!(e, ClientError::Timeout) {
                pipe.kill();
                return e;
            }
            // 握手没走完：多半是传输命令自己出了错（认证失败、远端没有 berth），它的话比「连接关闭」有用。
            // 等它退出、stderr 读完再看（终审 I2）。
            pipe.settle(Duration::from_secs(2));
            // 读写管道本身的错（命令先退出了，写 Hello 时管道已断）就是断了，不是「输出里有别的东西」。
            let e = match e {
                ClientError::Frame(FrameError::Io(_)) => ClientError::Closed,
                e => e,
            };
            match (e, pipe.stderr_tail()) {
                (ClientError::Closed | ClientError::Frame(_) | ClientError::Unexpected(_), said)
                    if !said.is_empty() =>
                {
                    ClientError::Transport(said)
                }
                // 帧对不上：远端在 berth 开始之前往标准输出写了东西（shell 的启动文件打印了什么）。重试也没用。
                (ClientError::Frame(_) | ClientError::Unexpected(_), _) => ClientError::Transport(
                    tr!("远端在 berth 开始之前往输出里写了别的东西（多半是 shell 的启动文件），连接用不了").into(),
                ),
                (e, _) => e,
            }
        })
    }

    /// daemon 握手时说的要告诉用户的事（远端没开 linger）。
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// daemon 的版本（握手时报的；老 daemon 没报是空的）。
    pub fn daemon_version(&self) -> &str {
        &self.daemon_version
    }

    /// 传输子进程的 pid（本机连接为 None）。
    pub fn transport_pid(&self) -> Option<u32> {
        self.stream.transport_pid()
    }

    fn handshake(
        paths: &Paths,
        kind: ClientKind,
        base: Option<Snapshot>,
        deadline: Option<Instant>,
    ) -> Result<Client, ClientError> {
        let socket = paths.daemon_socket().map_err(ClientError::Connect)?;
        let stream = Arc::new(Pipe::Local(
            connect_stream(&socket).map_err(ClientError::Connect)?,
        ));
        Client::handshake_on(stream, kind, base, deadline)
    }

    fn handshake_on(
        stream: Arc<Pipe>,
        kind: ClientKind,
        base: Option<Snapshot>,
        deadline: Option<Instant>,
    ) -> Result<Client, ClientError> {
        write_frame(
            &mut &*stream,
            &Frame::Hello(Hello {
                proto_major: PROTO_MAJOR,
                proto_minor: PROTO_MINOR,
                client_id: new_instance_id(),
                resume: base.as_ref().map(|b| Resume {
                    instance: b.instance.clone(),
                    epoch: b.epoch,
                }),
                client_kind: kind as i32,
                platform: platform() as i32,
            }),
        )?;
        let frames = spawn_reader(stream.clone());
        let recv = || match deadline {
            None => frames.recv().unwrap_or(Err(ClientError::Closed)),
            Some(d) => match frames.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(item) => item,
                Err(RecvTimeoutError::Timeout) => Err(ClientError::Timeout),
                Err(RecvTimeoutError::Disconnected) => Err(ClientError::Closed),
            },
        };
        let ack = match recv()? {
            Frame::HelloAck(a) if a.rejected.is_empty() => a,
            Frame::HelloAck(a) => return Err(ClientError::Refused(a.rejected)),
            other => return Err(ClientError::Unexpected(format!("{:?}", other.kind()))),
        };
        // 同一实例、且没有比 daemon 新：daemon 补发 (base.epoch, ack.epoch] 的补丁（可能为空），
        // 也可能因为补丁已经不全改发全量快照。其余情况一定是全量快照。
        let resumable = base
            .as_ref()
            .filter(|b| b.instance == ack.instance && b.epoch <= ack.epoch)
            .cloned();
        let snapshot = match resumable {
            Some(b) => b,
            None => match recv()? {
                Frame::Snapshot(s) => s,
                other => return Err(ClientError::Unexpected(format!("{:?}", other.kind()))),
            },
        };
        let mut client = Client {
            stream,
            frames,
            snapshot,
            next_id: 1,
            handed_off: false,
            screen: VecDeque::new(),
            warnings: ack.warnings.clone(),
            daemon_version: ack.daemon_version.clone(),
        };
        while client.snapshot.epoch < ack.epoch {
            client.next()?;
        }
        Ok(client)
    }

    /// 交出连接：快照、可在任意线程写帧的写端、之后的帧（握手后已排队的屏幕帧在最前）。
    /// 最后一个写端被丢弃时发 `Bye`。
    pub fn split(mut self) -> (Snapshot, ClientWriter, Receiver<Result<Frame, ClientError>>) {
        self.handed_off = true;
        let (tx, rx) = channel();
        for f in self.screen.drain(..) {
            let frame = match f {
                ScreenFrame::Snapshot(s) => Frame::ScreenSnapshot(s),
                ScreenFrame::Delta(d) => Frame::ScreenDelta(d),
                ScreenFrame::Activity(a) => Frame::PaneActivity(a),
            };
            let _ = tx.send(Ok(frame));
        }
        let (frames, snapshot) = (
            std::mem::replace(&mut self.frames, channel().1),
            std::mem::take(&mut self.snapshot),
        );
        std::thread::spawn(move || {
            for item in frames {
                if tx.send(item).is_err() {
                    return;
                }
            }
        });
        let writer = ClientWriter {
            stream: self.stream.clone(),
            lock: Arc::new(std::sync::Mutex::new(())),
            _bye: Arc::new(ByeOnDrop(self.stream.clone())),
        };
        (snapshot, writer, rx)
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    fn apply(&mut self, patch: StatePatch) {
        apply_patch(&mut self.snapshot, patch);
    }

    fn accept(&mut self, item: Result<Frame, ClientError>) -> Result<Frame, ClientError> {
        let frame = item?;
        match &frame {
            Frame::StatePatch(p) => self.apply(p.clone()),
            Frame::Snapshot(s) => self.snapshot = s.clone(),
            Frame::ScreenSnapshot(s) => self.screen.push_back(ScreenFrame::Snapshot(s.clone())),
            Frame::ScreenDelta(d) => self.screen.push_back(ScreenFrame::Delta(d.clone())),
            Frame::PaneActivity(a) => self.screen.push_back(ScreenFrame::Activity(a.clone())),
            _ => {}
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

    /// 发一个请求并等它的响应（最多 `timeout`）；`Error` 响应转成 `Rejected`。
    pub fn request(
        &mut self,
        req: request::Req,
        timeout: Duration,
    ) -> Result<response::Resp, ClientError> {
        let req_id = self.next_id;
        self.next_id += 1;
        self.send(&Frame::Request(Request {
            req_id,
            req: Some(req),
        }))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let item = match self.frames.recv_timeout(left) {
                Ok(item) => item,
                Err(RecvTimeoutError::Timeout) => return Err(ClientError::Timeout),
                Err(RecvTimeoutError::Disconnected) => return Err(ClientError::Closed),
            };
            if let Frame::Response(r) = self.accept(item)?
                && r.req_id == req_id
            {
                return match r.resp {
                    Some(response::Resp::Error(e)) => Err(rejected(e)),
                    Some(resp) => Ok(resp),
                    None => Err(ClientError::Unexpected("empty response".into())),
                };
            }
        }
    }

    pub fn capture(&mut self, pane: &str, lines: u32) -> Result<String, ClientError> {
        self.capture_with(pane, lines, false)
    }

    /// `keep_blank`：屏幕末尾的空行也要（旧 daemon 不认，照旧去掉）。
    pub fn capture_with(
        &mut self,
        pane: &str,
        lines: u32,
        keep_blank: bool,
    ) -> Result<String, ClientError> {
        let req = request::Req::Capture(Capture {
            pane: pane.into(),
            lines,
            keep_blank,
        });
        match self.request(req, Duration::from_secs(30))? {
            response::Resp::CaptureText(t) => Ok(t),
            other => Err(ClientError::Unexpected(format!("{other:?}"))),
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
            ..Default::default()
        }))
    }

    /// attach 到 pane：成功后这条连接交给返回的会话。
    pub fn attach(
        mut self,
        pane: &str,
        cols: u16,
        rows: u16,
        force: bool,
    ) -> Result<AttachSession, ClientError> {
        self.send(&Frame::Attach(Attach {
            pane: pane.into(),
            cols: u32::from(cols),
            rows: u32::from(rows),
            force,
        }))?;
        loop {
            if let Frame::AttachReply(r) = self.next()? {
                if !r.accepted {
                    return Err(ClientError::Rejected {
                        reason: Reason::try_from(r.reason).unwrap_or(Reason::Unknown),
                        message: r.message,
                    });
                }
                break;
            }
        }
        self.handed_off = true;
        let frames = std::mem::replace(&mut self.frames, channel().1);
        Ok(AttachSession {
            writer: AttachWriter {
                stream: self.stream.clone(),
                pane: pane.into(),
                lock: Arc::new(std::sync::Mutex::new(())),
            },
            frames,
        })
    }

    /// 订阅一个 pane 的屏幕：daemon 先发快照，之后发增量（S1b 规格 5.1）。
    pub fn subscribe(&mut self, pane: &str) -> Result<(), ClientError> {
        self.send(&Frame::Subscribe(Subscribe {
            pane: pane.into(),
            unsubscribe: false,
            ..Default::default()
        }))
    }

    pub fn unsubscribe(&mut self, pane: &str) -> Result<(), ClientError> {
        self.send(&Frame::Subscribe(Subscribe {
            pane: pane.into(),
            unsubscribe: true,
            ..Default::default()
        }))
    }

    /// 下一个屏幕帧或 `PaneActivity`；`timeout` 内没有就是 `Ok(None)`。
    pub fn next_screen(&mut self, timeout: Duration) -> Result<Option<ScreenFrame>, ClientError> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(f) = self.screen.pop_front() {
                return Ok(Some(f));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(item) => {
                    self.accept(item)?;
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => return Err(ClientError::Closed),
            }
        }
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

/// `Client::split` 交出的写端：可克隆、可跨线程；一帧在锁内整块写完。
#[derive(Clone)]
pub struct ClientWriter {
    stream: Arc<Pipe>,
    lock: Arc<std::sync::Mutex<()>>,
    _bye: Arc<ByeOnDrop>,
}

impl ClientWriter {
    pub fn send(&self, f: &Frame) -> Result<(), ClientError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        write_frame(&mut &*self.stream, f)?;
        Ok(())
    }
}

/// 最后一个写端被丢弃时告诉 daemon 正常断开。
struct ByeOnDrop(Arc<Pipe>);

impl Drop for ByeOnDrop {
    fn drop(&mut self) {
        let _ = write_frame(&mut &*self.0, &Frame::Bye(Bye {}));
    }
}
