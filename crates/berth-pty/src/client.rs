//! 持有进程的客户端句柄（docs/03 第 4 节 `PtyHolder` 的 P0a 同步版本），以及启动持有进程的函数。
//!
//! 阻塞行为：这里的调用都是阻塞 IO。`connect` 等到持有进程回 Hello（每条连接在持有进程里有自己的
//! 线程，正常情况下立即返回）；`HolderOutput::recv` 等到下一个事件；`HolderInput` 的发送只在本机
//! 套接字缓冲写满时等待——持有进程读帧的线程从不被 PTY 卡住，所以这种等待是短暂的。
//! 需要不阻塞界面线程的调用方应把 `HolderOutput` 放在单独的线程里。

use crate::holder::HolderOptions;
use crate::protocol::{
    Frame, MAX_CHUNK, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, read_frame,
    write_frame,
};
use crate::socket::to_name;
use crate::spawn::{SpawnSpec, encode_spec};
use interprocess::local_socket::Stream;
use interprocess::local_socket::prelude::*;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 等待持有进程回 Hello 的最长时间（Windows 的 Named Pipe 不支持读超时，那里不生效）。
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// 持有进程在 Hello 里给出的状态：连上那一刻的快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HolderInfo {
    /// 双方选定的协议版本。
    pub version: u16,
    pub root_pid: u32,
    pub cols: u16,
    pub rows: u16,
    /// 连上时持有进程缓冲里最早一个字节的绝对偏移。
    pub output_start: u64,
    /// 重放边界：偏移小于它的输出字节是连上之前产生的历史。消费方重放历史时**不得**把终端查询
    /// 的应答（DA、DSR、OSC 查询等）写回 PTY——当初的终端已经应答过了。
    pub history_end: u64,
    /// 根进程连上时已经退出则为退出码（之后仍会收到缓冲的输出和一个 `Exited` 事件）。
    pub exited: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HolderEvent {
    /// PTY 输出。`offset` 是 `bytes[0]` 自根进程启动起的绝对偏移；它大于上一个事件的结尾时，
    /// 中间的字节已被持有进程的环形缓冲覆盖（缺口）。
    Output { offset: u64, bytes: Vec<u8> },
    /// 根进程已退出，缓冲的输出都已收到；持有进程随后结束。Unix 上被信号杀死时为 128 + 信号号。
    Exited(i32),
    /// 持有进程报告的错误（`protocol::error_code`），连接随后关闭。
    Error { code: u16, message: String },
    /// 这条连接被更新的客户端取代，或因长时间不读取而被持有进程断开。
    Detached,
}

/// 一条到持有进程的连接。`split` 后读写两端共享同一个 `Arc<Stream>`；
/// 丢弃 `HolderInput` 时发送 `Bye`，持有进程随即关闭连接，`HolderOutput::recv` 随后返回错误。
pub struct PtyHolder {
    stream: Arc<Stream>,
    info: HolderInfo,
}

pub struct HolderOutput {
    stream: Arc<Stream>,
}

pub struct HolderInput {
    stream: Arc<Stream>,
}

impl PtyHolder {
    /// 连接并握手。`resume_from` 是希望收到的第一个输出字节的绝对偏移：`RESUME_OLDEST`（0）从
    /// 缓冲里最早的字节开始重放，`RESUME_LIVE` 只要新输出，重连时传上次收到的最后一个字节之后的偏移。
    pub fn connect(socket: &str, resume_from: u64) -> Result<PtyHolder, ProtocolError> {
        let stream = Stream::connect(to_name(socket)?)?;
        let hello = Frame::ClientHello {
            min_version: MIN_PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION,
            resume_from,
        };
        write_frame(&mut &stream, &hello)?;
        let _ = stream.set_recv_timeout(Some(HELLO_TIMEOUT));
        let reply = loop {
            match read_frame(&mut &stream)? {
                Frame::Unknown(_) => {}
                frame => break frame,
            }
        };
        let _ = stream.set_recv_timeout(None);
        match reply {
            Frame::Hello {
                version,
                root_pid,
                cols,
                rows,
                output_start,
                output_end,
                exited,
            } => {
                let info = HolderInfo {
                    version,
                    root_pid,
                    cols,
                    rows,
                    output_start,
                    history_end: output_end,
                    exited,
                };
                Ok(PtyHolder {
                    stream: Arc::new(stream),
                    info,
                })
            }
            Frame::Refused {
                min_version,
                max_version,
            } => Err(ProtocolError::Version {
                min: min_version,
                max: max_version,
            }),
            Frame::Error { code, message } => Err(ProtocolError::Remote { code, message }),
            other => Err(ProtocolError::Unexpected(other.kind())),
        }
    }

    /// 套接字还不存在或没有进程在监听时重试到超时；其他错误（版本不合、握手出错）立即返回。
    /// `spawn_holder` 返回时套接字已经在监听，紧接着连接不需要重试；这个函数留给「另一个进程刚
    /// 启动了持有进程」的场合。
    pub fn connect_with_retry(
        socket: &str,
        resume_from: u64,
        timeout: Duration,
    ) -> Result<PtyHolder, ProtocolError> {
        let deadline = Instant::now() + timeout;
        loop {
            match PtyHolder::connect(socket, resume_from) {
                Err(ProtocolError::Io(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                other => return other,
            }
        }
    }

    pub fn info(&self) -> HolderInfo {
        self.info
    }

    pub fn root_pid(&self) -> u32 {
        self.info.root_pid
    }

    pub fn split(self) -> (HolderOutput, HolderInput) {
        (
            HolderOutput {
                stream: self.stream.clone(),
            },
            HolderInput {
                stream: self.stream,
            },
        )
    }
}

impl HolderOutput {
    /// 阻塞到下一个事件。连接关闭后返回 `ProtocolError::Io`。
    pub fn recv(&mut self) -> Result<HolderEvent, ProtocolError> {
        loop {
            match read_frame(&mut &*self.stream)? {
                Frame::Output { offset, bytes } => {
                    return Ok(HolderEvent::Output { offset, bytes });
                }
                Frame::Exited { code } => return Ok(HolderEvent::Exited(code)),
                Frame::Error { code, message } => return Ok(HolderEvent::Error { code, message }),
                Frame::Detached => return Ok(HolderEvent::Detached),
                _ => {}
            }
        }
    }
}

impl HolderInput {
    /// 写入 PTY 的字节。任意长度：超过 `MAX_CHUNK` 的输入分成多帧。
    pub fn send_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(MAX_CHUNK) {
            write_frame(&mut &*self.stream, &Frame::Input(chunk.to_vec()))?;
        }
        Ok(())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        write_frame(&mut &*self.stream, &Frame::Resize { cols, rows })
    }

    pub fn set_cell_pixels(&mut self, width: u16, height: u16) -> io::Result<()> {
        write_frame(&mut &*self.stream, &Frame::CellPixels { width, height })
    }

    /// 请求结束整棵进程树：先温和结束，`grace` 之后强制结束。不等待结果，结果以 `Exited` 事件到达。
    /// 再发一次宽限期更短的请求会提前强制结束。
    pub fn kill_tree(&mut self, grace: Duration) -> io::Result<()> {
        let grace_ms = grace.as_millis().min(u32::MAX as u128) as u32;
        write_frame(&mut &*self.stream, &Frame::Kill { grace_ms })
    }
}

impl Drop for HolderInput {
    fn drop(&mut self) {
        let _ = write_frame(&mut &*self.stream, &Frame::Bye);
    }
}

/// `spawn_holder` 启动的持有进程。
pub struct SpawnedHolder {
    /// 持有进程。它不随调用方退出；调用方若长期运行又不关心它何时结束，调用 `detach`，
    /// 否则它退出后会在 Unix 上留下僵尸进程，直到调用方 `wait` 或自己退出。
    pub child: Child,
    /// 仅 Windows：是否带着 `CREATE_BREAKAWAY_FROM_JOB` 启动成功。false 表示调用方所在的 Job 不
    /// 允许脱离，持有进程仍在这个 Job 里，会随 Job 一起被结束。Unix 上恒为 false。
    pub job_breakaway: bool,
}

impl SpawnedHolder {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// 在后台线程里等待持有进程结束并回收它。
    pub fn detach(self) {
        let mut child = self.child;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// 以默认参数启动持有进程。见 [`spawn_holder_with`]。
pub fn spawn_holder(exe: &Path, spec: &SpawnSpec, socket: &str) -> io::Result<SpawnedHolder> {
    spawn_holder_with(exe, spec, socket, &HolderOptions::default())
}

/// 以脱离会话的方式启动持有进程（调用方退出不影响它），把 `spec` 经它的标准输入交给它，
/// 并等它报告启动结果。返回 `Ok` 时套接字已经在监听、根进程已经启动；持有进程启动失败
/// （套接字被占用、命令不存在、工作目录不存在……）时返回带有它所报原因的错误。
pub fn spawn_holder_with(
    exe: &Path,
    spec: &SpawnSpec,
    socket: &str,
    options: &HolderOptions,
) -> io::Result<SpawnedHolder> {
    let (mut child, job_breakaway) = spawn_detached(exe, socket, options)?;
    // 写失败说明持有进程已经退出，原因从它的状态行里取。
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&encode_spec(spec));
    }
    let mut status = String::new();
    if let Some(stdout) = child.stdout.take() {
        let _ = BufReader::new(stdout).read_line(&mut status);
    }
    match status.trim_end() {
        "ready" => Ok(SpawnedHolder {
            child,
            job_breakaway,
        }),
        line => {
            let _ = child.kill();
            let exit = child.wait()?;
            let reason = line.strip_prefix("error: ").unwrap_or(line);
            if reason.is_empty() {
                Err(io::Error::other(format!(
                    "berth-pty exited ({exit}) before reporting its status"
                )))
            } else {
                Err(io::Error::other(format!("berth-pty: {reason}")))
            }
        }
    }
}

fn holder_command(exe: &Path, socket: &str, options: &HolderOptions) -> Command {
    let mut cmd = Command::new(exe);
    cmd.arg("--socket")
        .arg(socket)
        .args(options.to_args())
        .env_remove(crate::pty::TAG_VAR)
        .env(crate::pty::DETACHED_VAR, "1");
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

#[cfg(unix)]
fn spawn_detached(exe: &Path, socket: &str, options: &HolderOptions) -> io::Result<(Child, bool)> {
    use std::os::unix::process::CommandExt;
    let mut cmd = holder_command(exe, socket, options);
    let inherited = crate::sys::inherited_fds();
    // SAFETY: 闭包在 fork 之后运行，只调用 async-signal-safe 的 setsid 与 fcntl，不分配内存。
    unsafe {
        cmd.pre_exec(move || {
            crate::sys::mark_cloexec_in_child(&inherited);
            rustix::process::setsid()?;
            Ok(())
        });
    }
    Ok((cmd.spawn()?, false))
}

/// 未在 Windows 上运行过（只做了类型检查）。
#[cfg(windows)]
fn spawn_detached(exe: &Path, socket: &str, options: &HolderOptions) -> io::Result<(Child, bool)> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const ERROR_ACCESS_DENIED: i32 = 5;
    let detached = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // 调用方若在不允许脱离的 Job 里（例如被某些启动器或 CI 放进去的），带 BREAKAWAY 的创建会以
    // 「拒绝访问」失败：退回到不脱离，并把结果告诉调用方。
    match holder_command(exe, socket, options)
        .creation_flags(detached | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(child) => Ok((child, true)),
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => Ok((
            holder_command(exe, socket, options)
                .creation_flags(detached)
                .spawn()?,
            false,
        )),
        Err(e) => Err(e),
    }
}
