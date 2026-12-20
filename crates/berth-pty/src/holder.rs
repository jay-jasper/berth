//! 持有进程主体：持有 PTY 与根进程，把输出留在一个有界的环形缓冲里，客户端随时可以连上、断开、再连上。
//!
//! 线程（都是阻塞 IO，没有异步运行时）：
//! - PTY 读线程：读到的字节追加进环形缓冲。有客户端在正常接收时，缓冲里还没发出去的字节不会被覆盖
//!   （读线程等待，压力经 PTY 传给程序）；客户端超过 `stall_timeout` 没有进展就被断开，之后缓冲
//!   自由滚动（最旧的字节被覆盖）。没有客户端时始终自由滚动。
//! - PTY 写线程：从输入队列取字节写进 PTY。程序不读输入时只有这个线程被卡住。
//! - 每条连接一个线程：握手，然后循环读帧（Input 进队列、Resize、Kill、Bye）。
//! - 每个已连接的客户端一个发送线程：Hello 之后只有它往这条连接上写（Output、Exited、Error、Detached）。
//! - 退出监视线程：等根进程退出，把退出码交给客户端后删除套接字并结束进程；没有客户端来取时
//!   最多等 `exit_linger`。
//!
//! 同一时间只有一个客户端：新客户端完成握手就取代旧客户端，旧客户端收到 `Detached`。

use crate::protocol::{
    Frame, MAX_CHUNK, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, encode_output,
    error_code, negotiate, read_frame, write_frame,
};
use crate::pty::Pty;
use crate::socket::to_name;
use crate::spawn::SpawnSpec;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{Listener, ListenerOptions, Stream};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// 输出环形缓冲的默认容量（ADR-0009：4 MiB）。
pub const RING_BYTES: usize = 4 << 20;
/// 客户端有数据待收却没有任何进展超过这段时间，就被断开。
pub const STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// 根进程退出后，没有客户端来取输出和退出码时，持有进程最多再等这么久。
pub const EXIT_LINGER: Duration = Duration::from_secs(600);
/// 等待写入 PTY 的输入最多积压这么多字节，超过就向客户端报 `INPUT_OVERFLOW` 并断开它。
pub const INPUT_QUEUE_BYTES: usize = 8 << 20;
/// 根进程退出后等 PTY 读线程读完最后输出的时间（后台进程可能一直占着 PTY，所以只等一小会儿）。
const DRAIN_GRACE: Duration = Duration::from_millis(500);
/// 新连接必须在这段时间内发来 ClientHello（Windows 的 Named Pipe 不支持读超时，那里不生效）。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 一次从 PTY 读取的最大字节数。
const READ_CHUNK: usize = 16 * 1024;

/// 持有进程的可调参数。默认值就是上面的常量；测试用更小的值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HolderOptions {
    pub ring_bytes: usize,
    pub stall_timeout: Duration,
    pub exit_linger: Duration,
}

impl Default for HolderOptions {
    fn default() -> Self {
        HolderOptions {
            ring_bytes: RING_BYTES,
            stall_timeout: STALL_TIMEOUT,
            exit_linger: EXIT_LINGER,
        }
    }
}

impl HolderOptions {
    /// 与默认值不同的参数对应的命令行参数（全为默认值时为空）。
    pub fn to_args(&self) -> Vec<OsString> {
        let default = HolderOptions::default();
        let mut args: Vec<OsString> = Vec::new();
        if self.ring_bytes != default.ring_bytes {
            args.extend(["--ring-bytes".into(), self.ring_bytes.to_string().into()]);
        }
        if self.stall_timeout != default.stall_timeout {
            args.extend([
                "--stall-timeout-ms".into(),
                self.stall_timeout.as_millis().to_string().into(),
            ]);
        }
        if self.exit_linger != default.exit_linger {
            args.extend([
                "--exit-linger-ms".into(),
                self.exit_linger.as_millis().to_string().into(),
            ]);
        }
        args
    }
}

/// 解析 berth-pty 的命令行：`--socket S [--ring-bytes N] [--stall-timeout-ms N] [--exit-linger-ms N]`。
pub fn parse_args(
    args: impl IntoIterator<Item = OsString>,
) -> Result<(String, HolderOptions), String> {
    let mut it = args.into_iter();
    let mut socket = None;
    let mut options = HolderOptions::default();
    while let Some(flag) = it.next() {
        let flag = flag.to_string_lossy().into_owned();
        let value = it
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        let value = value
            .into_string()
            .map_err(|v| format!("value of {flag} is not valid Unicode: {v:?}"))?;
        let number = || {
            value
                .parse::<u64>()
                .map_err(|_| format!("{flag}: not a number: {value:?}"))
        };
        match flag.as_str() {
            "--socket" => socket = Some(value),
            "--ring-bytes" => options.ring_bytes = number()? as usize,
            "--stall-timeout-ms" => options.stall_timeout = Duration::from_millis(number()?),
            "--exit-linger-ms" => options.exit_linger = Duration::from_millis(number()?),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok((socket.ok_or("missing --socket")?, options))
}

/// 输出环形缓冲：保留最近 `cap` 个字节，`end` 是自根进程启动以来读到的字节总数。
struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    end: u64,
}

impl Ring {
    fn start(&self) -> u64 {
        self.end - self.buf.len() as u64
    }

    fn push(&mut self, bytes: &[u8]) {
        let overflow = (self.buf.len() + bytes.len()).saturating_sub(self.cap);
        self.buf.drain(..overflow.min(self.buf.len()));
        self.buf
            .extend(&bytes[bytes.len().saturating_sub(self.cap)..]);
        self.end += bytes.len() as u64;
    }

    /// 从绝对偏移 `offset`（必须在 `start..=end` 内）起最多 `max` 个字节，按缓冲的两半分成两段。
    fn slices(&self, offset: u64, max: usize) -> [&[u8]; 2] {
        let from = (offset - self.start()) as usize;
        let to = self.buf.len().min(from + max);
        let (a, b) = self.buf.as_slices();
        let (lo, hi) = (from.saturating_sub(a.len()), to.saturating_sub(a.len()));
        [
            &a[from.min(a.len())..to.min(a.len())],
            &b[lo.min(b.len())..hi.min(b.len())],
        ]
    }
}

/// 一条完成了握手的连接。Hello 之后只有它的发送线程往 `stream` 上写。
struct Conn {
    id: u64,
    stream: Stream,
    /// 连接被断开时留给发送线程的最后一帧（Detached 或 Error）。
    farewell: Mutex<Option<Frame>>,
}

/// 当前客户端。
struct Attached {
    conn: Arc<Conn>,
    /// 下一个要发给它的输出字节的绝对偏移。
    sent: u64,
    /// 上一次成功发出数据（或刚连上）的时刻。
    progress: Instant,
}

struct State {
    ring: Ring,
    cols: u16,
    rows: u16,
    /// PTY 读线程已经读到 EOF。
    reader_done: bool,
    /// 读线程手里已经读到、还在等缓冲腾出位置的字节数。
    backlog: usize,
    /// 根进程的退出码。读线程读完（或等过 `DRAIN_GRACE`）之后才设置。
    exited: Option<i32>,
    /// Exited 已经发给了某个客户端。
    delivered: bool,
    next_conn_id: u64,
    client: Option<Attached>,
    /// 最近一次变成「没有客户端」的时刻。
    idle_since: Instant,
    /// 已经在执行的 Kill 里最早的强杀时刻。
    kill_deadline: Option<Instant>,
}

#[derive(Default)]
struct InputQueue {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
}

struct Shared {
    pty: Pty,
    options: HolderOptions,
    /// Unix：套接字文件的绝对路径，退出时删除。Windows 的 Named Pipe 没有文件。
    socket_file: Option<PathBuf>,
    state: Mutex<State>,
    /// `state` 的任何变化都 notify_all。
    changed: Condvar,
    input: Mutex<InputQueue>,
    input_ready: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("holder state mutex poisoned")
    }

    fn is_current(&self, conn: &Conn) -> bool {
        self.lock()
            .client
            .as_ref()
            .is_some_and(|c| c.conn.id == conn.id)
    }

    /// 如果 `conn` 还是当前客户端，就把它摘掉；`farewell` 由它的发送线程尽力发出。
    fn detach(&self, conn: &Conn, farewell: Option<Frame>) {
        let mut st = self.lock();
        if st.client.as_ref().is_some_and(|c| c.conn.id == conn.id) {
            detach_current(&mut st, farewell);
        }
        drop(st);
        self.changed.notify_all();
    }

    /// 把输入放进队列；队列已满时返回 false。
    fn queue_input(&self, bytes: Vec<u8>) -> bool {
        let mut q = self.input.lock().expect("input queue mutex poisoned");
        if q.bytes + bytes.len() > INPUT_QUEUE_BYTES {
            return false;
        }
        q.bytes += bytes.len();
        q.chunks.push_back(bytes);
        drop(q);
        self.input_ready.notify_all();
        true
    }

    /// 在独立线程里结束进程树。已有更早到期的 Kill 在执行时什么都不做；
    /// 宽限期更短的新 Kill 会另起一次，所以后来的「立即强杀」不必等前一个宽限期。
    fn request_kill(self: &Arc<Self>, grace: Duration) {
        let deadline = Instant::now() + grace;
        {
            let mut st = self.lock();
            if st.kill_deadline.is_some_and(|d| d <= deadline) {
                return;
            }
            st.kill_deadline = Some(deadline);
        }
        let shared = self.clone();
        thread::spawn(move || {
            let _ = shared.pty.kill_tree(grace);
        });
    }

    /// 删除套接字文件并结束持有进程。
    fn finish(&self) -> ! {
        if let Some(file) = &self.socket_file {
            let _ = std::fs::remove_file(file);
        }
        std::process::exit(0)
    }
}

/// 摘掉当前客户端（调用方已确认它存在）。
fn detach_current(st: &mut State, farewell: Option<Frame>) {
    if let Some(client) = st.client.take() {
        if let Some(frame) = farewell {
            *client
                .conn
                .farewell
                .lock()
                .expect("farewell mutex poisoned") = Some(frame);
        }
        st.idle_since = Instant::now();
    }
}

/// 当前客户端有数据待收、却超过 `stall` 没有进展时返回 true。`since` 是开始等它的时刻。
fn stalled(client: &Attached, since: Instant, stall: Duration) -> bool {
    Instant::now().saturating_duration_since(client.progress.max(since)) >= stall
}

/// 关闭一条连接的两个方向：对端读完已发出的数据后得到 EOF，还卡在这条连接上的读帧线程随之退出。
/// Named Pipe 没有对应的操作：Windows 上被断开的客户端靠 Detached 帧得知，连接要等它关闭后才释放。
fn hang_up(stream: &Stream) {
    #[cfg(unix)]
    {
        use std::os::fd::{AsFd, AsRawFd};
        let Stream::UdSocket(socket) = stream;
        // SAFETY: shutdown 只作用于这个仍然打开的套接字描述符，不涉及内存。
        unsafe { libc::shutdown(socket.as_fd().as_raw_fd(), libc::SHUT_RDWR) };
    }
    #[cfg(not(unix))]
    let _ = stream;
}

/// 创建监听套接字。不盲目删除已有的路径：先看它是什么。
fn bind(socket: &str) -> io::Result<Listener> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        match std::fs::symlink_metadata(socket) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(meta) if meta.file_type().is_socket() => match Stream::connect(to_name(socket)?) {
                Ok(_) => {
                    let msg = format!("another holder is already listening on {socket}");
                    return Err(io::Error::new(io::ErrorKind::AddrInUse, msg));
                }
                // 没有进程在监听：上一个持有进程被强杀后留下的文件。
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    std::fs::remove_file(socket)?;
                }
                Err(e) => return Err(e),
            },
            Ok(_) => {
                let msg = format!("{socket} exists and is not a socket");
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, msg));
            }
        }
    }
    let options = ListenerOptions::new().name(to_name(socket)?);
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        options.security_descriptor(crate::socket::pipe_security()?)
    };
    options.create_sync()
}

/// 已经监听、根进程已经启动的持有进程。
pub struct Holder {
    shared: Arc<Shared>,
    listener: Listener,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
}

/// 先监听 `socket`，再启动根进程。任何一步失败都不留下套接字文件，也不留下进程。
pub fn start(spec: &SpawnSpec, socket: &str, options: HolderOptions) -> io::Result<Holder> {
    // Linux：孤儿进程归持有进程，kill_tree 能按祖先找到清掉了环境标签的逃逸者。失败（老内核）
    // 不致命：环境标签仍然有效。
    #[cfg(target_os = "linux")]
    let _ = crate::pty::become_subreaper();
    // Unix 上套接字是一个文件：之后会离开当前目录，先把路径转成绝对路径；退出时要删掉它。
    let (socket, socket_file) = if cfg!(unix) {
        let path = std::path::absolute(socket)?;
        let Some(text) = path.to_str().map(str::to_owned) else {
            let msg = format!("socket path {path:?} is not valid UTF-8");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
        };
        (text, Some(path))
    } else {
        (socket.to_owned(), None)
    };

    let listener = bind(&socket)?;
    let spawned = Pty::spawn(spec).and_then(|pty| Ok((pty.reader()?, pty.writer()?, pty)));
    let (reader, writer, pty) = match spawned {
        Ok(parts) => parts,
        Err(e) => {
            drop(listener);
            if let Some(file) = &socket_file {
                let _ = std::fs::remove_file(file);
            }
            let program = spec
                .argv
                .first()
                .map(|a| a.to_string_lossy().into_owned())
                .unwrap_or_default();
            let msg = format!("cannot start {program:?} in {}: {e}", spec.cwd.display());
            return Err(io::Error::new(e.kind(), msg));
        }
    };
    // 持有进程不占着启动它的进程的工作目录（根进程的工作目录已由 spec.cwd 决定）。
    let _ = std::env::set_current_dir(if cfg!(unix) {
        "/".into()
    } else {
        std::env::temp_dir()
    });

    let options = HolderOptions {
        ring_bytes: options.ring_bytes.max(MAX_CHUNK),
        ..options
    };
    let state = State {
        ring: Ring {
            // 一次要足：逐步翻倍会在分配器里留下一串用过的空块；没写到的页不占内存。
            buf: VecDeque::with_capacity(options.ring_bytes),
            cap: options.ring_bytes,
            end: 0,
        },
        cols: spec.cols,
        rows: spec.rows,
        reader_done: false,
        backlog: 0,
        exited: None,
        delivered: false,
        next_conn_id: 1,
        client: None,
        idle_since: Instant::now(),
        kill_deadline: None,
    };
    let shared = Arc::new(Shared {
        pty,
        options,
        socket_file,
        state: Mutex::new(state),
        changed: Condvar::new(),
        input: Mutex::new(InputQueue::default()),
        input_ready: Condvar::new(),
    });
    Ok(Holder {
        shared,
        listener,
        reader,
        writer,
    })
}

impl Holder {
    pub fn root_pid(&self) -> u32 {
        self.shared.pty.root_pid()
    }

    /// 服务到根进程退出、退出码交出（或等待超时）为止，然后结束进程。不返回。
    pub fn serve(self) -> ! {
        let Holder {
            shared,
            listener,
            reader,
            writer,
        } = self;
        {
            let shared = shared.clone();
            thread::spawn(move || pump_output(&shared, reader));
        }
        {
            let shared = shared.clone();
            thread::spawn(move || pump_input(&shared, writer));
        }
        {
            let shared = shared.clone();
            thread::spawn(move || watch_exit(&shared));
        }
        for conn in listener.incoming() {
            match conn {
                Ok(stream) => {
                    #[cfg(unix)]
                    {
                        use interprocess::local_socket::traits::StreamCommon as _;
                        if !crate::socket::peer_uid_ok(stream.peer_creds()) {
                            // 其他用户（或取不到身份）：不读任何帧，直接断开。
                            continue;
                        }
                    }
                    let shared = shared.clone();
                    thread::spawn(move || serve_connection(&shared, stream));
                }
                // accept 持续失败（例如描述符用尽）时不空转。
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
        shared.finish()
    }
}

/// PTY 读线程。
fn pump_output(shared: &Shared, mut reader: Box<dyn Read + Send>) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut st = shared.lock();
        st.backlog = n;
        let waiting_since = Instant::now();
        // 有客户端时不覆盖还没发给它的字节：等它收走一些，或者等到它被判定为停滞。
        while let Some(client) = st.client.as_ref() {
            let unsent = (st.ring.end - client.sent) as usize;
            if unsent + n <= st.ring.cap {
                break;
            }
            if stalled(client, waiting_since, shared.options.stall_timeout) {
                detach_current(&mut st, Some(Frame::Detached));
                break;
            }
            st = shared
                .changed
                .wait_timeout(st, shared.options.stall_timeout / 4)
                .expect("holder state")
                .0;
        }
        st.ring.push(&buf[..n]);
        st.backlog = 0;
        drop(st);
        shared.changed.notify_all();
    }
    shared.lock().reader_done = true;
    shared.changed.notify_all();
}

/// PTY 写线程。
fn pump_input(shared: &Shared, mut writer: Box<dyn Write + Send>) {
    loop {
        let chunk = {
            let mut q = shared.input.lock().expect("input queue mutex poisoned");
            loop {
                if let Some(chunk) = q.chunks.pop_front() {
                    break chunk;
                }
                q = shared
                    .input_ready
                    .wait(q)
                    .expect("input queue mutex poisoned");
            }
        };
        // 写失败说明 PTY 已经关闭（根进程退出）：丢掉这块输入，继续清空队列。
        let _ = writer.write_all(&chunk).and_then(|_| writer.flush());
        // 正在写的这一块也算在积压里，写完才减。
        shared
            .input
            .lock()
            .expect("input queue mutex poisoned")
            .bytes -= chunk.len();
    }
}

/// 退出监视线程。
fn watch_exit(shared: &Shared) -> ! {
    let code = shared.pty.wait().unwrap_or(-1);
    let mut st = shared.lock();
    let drain_deadline = Instant::now() + DRAIN_GRACE;
    while !st.reader_done {
        let Some(left) = drain_deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            break;
        };
        st = shared
            .changed
            .wait_timeout(st, left)
            .expect("holder state")
            .0;
    }
    st.exited = Some(code);
    st.idle_since = Instant::now();
    shared.changed.notify_all();

    let watching_since = Instant::now();
    while !st.delivered {
        let stall = shared.options.stall_timeout;
        let wait = match st.client.as_ref() {
            // 读线程可能已经结束，这里接手判定客户端是否停滞。
            Some(client) if client.sent < st.ring.end && stalled(client, watching_since, stall) => {
                detach_current(&mut st, Some(Frame::Detached));
                shared.changed.notify_all();
                continue;
            }
            Some(_) => stall / 4,
            None => match (st.idle_since + shared.options.exit_linger)
                .checked_duration_since(Instant::now())
            {
                Some(left) if !left.is_zero() => left,
                _ => break,
            },
        };
        st = shared
            .changed
            .wait_timeout(st, wait.max(Duration::from_millis(1)))
            .expect("holder state")
            .0;
    }
    drop(st);
    shared.finish()
}

/// 一条连接：握手，成为当前客户端，然后读帧直到断开。
fn serve_connection(shared: &Arc<Shared>, stream: Stream) {
    let _ = stream.set_recv_timeout(Some(HANDSHAKE_TIMEOUT));
    let first = read_frame(&mut &stream);
    let _ = stream.set_recv_timeout(None);
    // 发送超时让卡在写操作里的发送线程最终能退出（Named Pipe 不支持，那里靠读线程和监视线程判定停滞）。
    let _ = stream.set_send_timeout(Some(shared.options.stall_timeout));
    let (min_version, max_version, resume_from) = match first {
        Ok(Frame::ClientHello {
            min_version,
            max_version,
            resume_from,
        }) => (min_version, max_version, resume_from),
        Ok(other) => {
            let message = format!(
                "expected ClientHello, got frame kind 0x{:02x}",
                other.kind()
            );
            let _ = write_frame(
                &mut &stream,
                &Frame::Error {
                    code: error_code::HANDSHAKE,
                    message,
                },
            );
            return;
        }
        Err(_) => return,
    };
    let Some(version) = negotiate(min_version, max_version) else {
        let refused = Frame::Refused {
            min_version: MIN_PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION,
        };
        let _ = write_frame(&mut &stream, &refused);
        return;
    };

    let (conn, hello) = {
        let mut st = shared.lock();
        let conn = Arc::new(Conn {
            id: st.next_conn_id,
            stream,
            farewell: Mutex::new(None),
        });
        st.next_conn_id += 1;
        detach_current(&mut st, Some(Frame::Detached));
        let (output_start, output_end) = (st.ring.start(), st.ring.end);
        let hello = Frame::Hello {
            version,
            root_pid: shared.pty.root_pid(),
            cols: st.cols,
            rows: st.rows,
            output_start,
            output_end,
            exited: st.exited,
        };
        let sent = resume_from.clamp(output_start, output_end);
        st.client = Some(Attached {
            conn: conn.clone(),
            sent,
            progress: Instant::now(),
        });
        (conn, hello)
    };
    shared.changed.notify_all();
    if write_frame(&mut &conn.stream, &hello).is_err() {
        shared.detach(&conn, None);
        return;
    }
    {
        let (shared, conn) = (shared.clone(), conn.clone());
        thread::spawn(move || serve_output(&shared, &conn));
    }

    loop {
        let frame = read_frame(&mut &conn.stream);
        if !shared.is_current(&conn) {
            // 已被取代或断开：不再执行它的任何请求，只把它发来的东西读掉，直到对端关闭。
            match frame {
                Ok(_) => continue,
                Err(_) => return,
            }
        }
        match frame {
            Ok(Frame::Input(bytes)) => {
                if !shared.queue_input(bytes) {
                    let message = format!(
                        "more than {INPUT_QUEUE_BYTES} bytes of input are waiting for the program"
                    );
                    shared.detach(
                        &conn,
                        Some(Frame::Error {
                            code: error_code::INPUT_OVERFLOW,
                            message,
                        }),
                    );
                }
            }
            Ok(Frame::Resize { cols, rows }) => {
                if shared.pty.resize(cols, rows).is_ok() {
                    let mut st = shared.lock();
                    (st.cols, st.rows) = (cols, rows);
                }
            }
            Ok(Frame::CellPixels { width, height }) => {
                let (cols, rows) = {
                    let st = shared.lock();
                    (st.cols, st.rows)
                };
                shared.pty.set_cell_pixels(width, height);
                let _ = shared.pty.resize(cols, rows);
            }
            Ok(Frame::Kill { grace_ms }) => {
                shared.request_kill(Duration::from_millis(grace_ms.into()))
            }
            Ok(Frame::Bye) | Err(ProtocolError::Io(_)) => {
                shared.detach(&conn, None);
                return;
            }
            Err(ProtocolError::TooLarge(len)) => {
                let message = format!("frame of {len} bytes exceeds the limit");
                shared.detach(
                    &conn,
                    Some(Frame::Error {
                        code: error_code::FRAME_TOO_LARGE,
                        message,
                    }),
                );
                return;
            }
            Err(e) => {
                let message = e.to_string();
                shared.detach(
                    &conn,
                    Some(Frame::Error {
                        code: error_code::MALFORMED,
                        message,
                    }),
                );
                return;
            }
            // 不认识的帧，以及只该由持有进程发出的帧：跳过。
            Ok(_) => {}
        }
    }
}

enum Next {
    /// 已编进连接缓冲的 Output 帧，以及发完之后的偏移。
    Output(u64),
    Exited(i32),
    Farewell,
}

/// 客户端的发送线程：把环形缓冲里它还没收到的字节发给它，全部发完且根进程已退出时发 Exited。
/// 线程结束时挂断连接。
fn serve_output(shared: &Shared, conn: &Conn) {
    send_until_done(shared, conn);
    hang_up(&conn.stream);
}

fn send_until_done(shared: &Shared, conn: &Conn) {
    let mut frame = Vec::new();
    loop {
        let next = {
            let mut st = shared.lock();
            loop {
                let Some(client) = st.client.as_ref().filter(|c| c.conn.id == conn.id) else {
                    break Next::Farewell;
                };
                // 落后到缓冲之外时从最早的字节继续；客户端从偏移的跳变看出缺口。
                let from = client.sent.max(st.ring.start());
                if from < st.ring.end {
                    let parts = st.ring.slices(from, MAX_CHUNK);
                    encode_output(&mut frame, from, parts);
                    break Next::Output(from + (parts[0].len() + parts[1].len()) as u64);
                }
                // 读线程手里还有没放进缓冲的字节时先不发 Exited。
                if let Some(code) = st.exited.filter(|_| st.backlog == 0) {
                    break Next::Exited(code);
                }
                st = shared
                    .changed
                    .wait(st)
                    .expect("holder state mutex poisoned");
            }
        };
        match next {
            Next::Output(end) => {
                if (&conn.stream).write_all(&frame).is_err() {
                    shared.detach(conn, None);
                    return;
                }
                let mut st = shared.lock();
                if let Some(client) = st.client.as_mut().filter(|c| c.conn.id == conn.id) {
                    client.sent = end;
                    client.progress = Instant::now();
                }
                drop(st);
                shared.changed.notify_all();
            }
            Next::Exited(code) => {
                if write_frame(&mut &conn.stream, &Frame::Exited { code }).is_ok() {
                    shared.lock().delivered = true;
                    shared.changed.notify_all();
                } else {
                    shared.detach(conn, None);
                }
                return;
            }
            Next::Farewell => {
                let farewell = conn
                    .farewell
                    .lock()
                    .expect("farewell mutex poisoned")
                    .take();
                if let Some(frame) = farewell {
                    let _ = write_frame(&mut &conn.stream, &frame);
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_slices_follow_offsets_across_the_wrap() {
        let mut ring = Ring {
            buf: VecDeque::with_capacity(8),
            cap: 8,
            end: 0,
        };
        for chunk in [&b"abcdef"[..], b"ghij", b"kl"] {
            ring.push(chunk);
        }
        // 只留最近 8 字节：偏移 4..12 = "efghijkl"。
        assert_eq!((ring.start(), ring.end), (4, 12));
        for (from, max) in [(4, 8), (5, 3), (7, 100), (12, 4), (10, 1)] {
            let want = &b"efghijkl"[(from - 4) as usize..];
            let want = &want[..want.len().min(max)];
            assert_eq!(
                ring.slices(from, max).concat(),
                want,
                "from {from} max {max}"
            );
        }
    }
}
