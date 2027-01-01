//! 本机 IPC 服务：监听 daemon socket，每个连接一个任务，帧交给 actor。

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

use interprocess::local_socket::ListenerOptions;
use interprocess::local_socket::tokio::Stream;
use interprocess::local_socket::tokio::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use term_proto::frame::FrameReader;
use term_proto::frame_msg::Frame;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::daemon::{Daemon, ToDaemon};
use crate::holder_exe;
use crate::lock::InstanceLock;
use crate::state::State;
use crate::store::{Store, StoreError};
use berth_client::ids::new_instance_id;
use berth_client::paths::Paths;

pub struct ServeOptions {
    /// 补丁环形缓冲的容量（ADR-0008：默认 4096）。
    pub ring_cap: usize,
    /// 持有进程程序的来源；None 时用 `holder_exe::source()`。
    pub holder_src: Option<PathBuf>,
    /// 用户的配置文件；None = 不读（测试）。
    pub config: Option<PathBuf>,
}

impl Default for ServeOptions {
    fn default() -> ServeOptions {
        ServeOptions {
            ring_cap: 4096,
            holder_src: None,
            config: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("berthd is already running")]
    AlreadyRunning,
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("store: {0}")]
    Store(#[from] StoreError),
    /// actor 崩溃（例如解析器 panic）。持有进程不受影响（ADR-0009）。
    #[error("berthd crashed: {0}")]
    Crashed(String),
}

pub async fn serve(paths: Paths, opts: ServeOptions) -> Result<(), DaemonError> {
    paths.ensure()?;
    // 先拿锁：之后才能安全地覆盖旧 socket、连接持有进程。
    let _lock = InstanceLock::acquire(&paths)?;
    // `berth daemon status` 与测试据此找到 daemon 进程。
    std::fs::write(
        paths.run_dir.join("berthd.pid"),
        std::process::id().to_string(),
    )?;
    let store = Store::open(&paths.db())?;
    let records = store.load()?;
    let holder_src = match opts.holder_src {
        Some(p) => Ok(p),
        None => holder_exe::source(),
    };
    let socket = paths.daemon_socket()?;
    // 旧 socket 文件（上一个 daemon 被杀时留下）直接覆盖：单实例由锁保证（Task 6）。
    let options = ListenerOptions::new()
        .name(berth_pty::socket::to_name(&socket)?)
        .try_overwrite(true);
    // Windows：只允许当前用户连接（S1 规格第 7 节第 1 项）；Unix 上靠私有目录 + 对端 uid 校验。
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        options.security_descriptor(berth_pty::socket::pipe_security()?)
    };
    let listener = options.create_tokio()?;
    let (tx, rx) = unbounded_channel();
    {
        let data = paths.data_dir.clone();
        std::thread::spawn(move || crate::attached::purge(&data, std::time::SystemTime::now()));
    }
    // 没开 linger 的提示：用户开了之后（每 5 分钟查一次）就不再告诉新连上的客户端。
    if !crate::procs::linger_warning_cached().is_empty() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(300));
                if crate::procs::linger_warning().is_none() {
                    let clear = Box::new(|d: &mut Daemon| d.warnings.clear());
                    let _ = tx.send(crate::daemon::ToDaemon::Continue(clear));
                    break;
                }
            }
        });
    }
    // git 工作线程（S3a）与它的定期维护。
    let git = crate::gitwork::spawn(paths.data_dir.clone(), tx.clone());
    {
        let tx = tx.clone();
        #[cfg(unix)]
        let log = paths.data_dir.join("logs").join("berthd.log");
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                // 长时间运行的 daemon：日志超过 10 MiB 换一个新文件（拉起时只轮换一次）。
                #[cfg(unix)]
                crate::logrotate::maybe_rotate(&log);
                if tx.send(crate::daemon::ToDaemon::GitMaintain).is_err() {
                    break;
                }
            }
        });
    }
    {
        let tx = tx.clone();
        let tick = match std::env::var_os("BERTH_SLEEP_AFTER_MS") {
            Some(_) => std::time::Duration::from_millis(200),
            None => crate::sleep::TICK,
        };
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(tick).await;
                let look = Box::new(|d: &mut Daemon| d.sleep_idle());
                if tx.send(crate::daemon::ToDaemon::Continue(look)).is_err() {
                    break;
                }
            }
        });
    }
    // 检查点（规格 J）：有新输出的 pane 每 30 秒存一次。
    {
        let tx = tx.clone();
        let every = std::env::var("BERTH_CHECKPOINT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map_or(
                std::time::Duration::from_secs(30),
                std::time::Duration::from_millis,
            );
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let save = Box::new(|d: &mut Daemon| d.checkpoint_all(false));
                if tx.send(crate::daemon::ToDaemon::Continue(save)).is_err() {
                    break;
                }
            }
        });
    }
    // agent 包装脚本与 shell 集成：每次启动按当前的 berth CLI 位置重新生成（内容相同不重写）。
    let integration = match crate::shims::locate_cli() {
        Some(cli) => match crate::shims::install(&paths.data_dir, &cli) {
            Ok(it) => Some(it),
            Err(e) => {
                log::warn!("agent shims: {e}");
                None
            }
        },
        None => {
            log::info!("berth CLI not found next to berthd; agent hooks are not injected");
            None
        }
    };
    let browser_dir = paths.data_dir.clone();
    let daemon = Daemon {
        closed: Default::default(),
        next_closed: 0,
        listing: 0,
        extras: Default::default(),
        auto_resume: Default::default(),
        notify: Default::default(),
        idle_since: Default::default(),
        delivering: Default::default(),
        waking: Default::default(),
        port_scan: Default::default(),
        prs: Default::default(),
        warnings: crate::procs::linger_warning_cached(),
        webctl: None,
        history: crate::shell_history::History::load(&paths.data_dir),
        paths,
        store,
        holder_src,
        state: State::new(new_instance_id(), opts.ring_cap),
        panes: HashMap::new(),
        conns: HashMap::new(),
        tx: tx.clone(),
        next_generation: 0,
        pending_recs: HashMap::new(),
        early_hooks: Vec::new(),
        image_conns: Default::default(),
        wires: HashMap::new(),
        cell: (0, 0),
        image_files: false,
        config_path: opts.config,
        config: Default::default(),
        config_warnings: Vec::new(),
        slow: std::cell::RefCell::new(Vec::new()),
        run_stats: Default::default(),
        prompt_waiters: Vec::new(),
        agent_rules: Vec::new(),
        ck_lock: Default::default(),
        ck_seq: 0,
        peer_pids: HashMap::new(),
        integration,
        inbox: Default::default(),
        conn_kinds: HashMap::new(),
        focus: HashMap::new(),
        feeds: Default::default(),
        git,
        hook_waits: HashMap::new(),
        next_wait: 1,
        pending_sends: HashMap::new(),
        tasks: Default::default(),
        browser: std::sync::Arc::new(crate::browser::Browser::new(&browser_dir)),
        browser_ops: 0,
        browser_waiting: HashMap::new(),
        chats: HashMap::new(),
        sessions_ended: Default::default(),
        next_send_seq: 1,
        wt: Default::default(),
        // 测试用：`BERTH_FEED_TIMEOUT_MS` 缩短 Feed 的超时。
        feed_timeout: std::env::var("BERTH_FEED_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(std::time::Duration::from_millis)
            .unwrap_or(crate::feed::FEED_TIMEOUT),
    };
    // 重连持有进程会阻塞（并行，但每个最多等 2 秒）：放到阻塞线程里做。
    let daemon = tokio::task::spawn_blocking(move || {
        let mut daemon = daemon;
        daemon.read_config();
        daemon.restore(records);
        // 旧版本的持有进程程序：装好现在这一版，别的删掉（在用的删不掉就留着）。
        if let Ok(src) = crate::holder_exe::source()
            && let Ok(current) = crate::holder_exe::install(&src, &daemon.paths.data_dir)
        {
            crate::holder_exe::prune(&daemon.paths.data_dir, &current);
        }
        // 上一个 daemon 正常停下时存的收件箱（未读、已读都在）。
        daemon.restore_inbox();
        daemon.restore_sends();
        // 仓库与 worktree（S3c）：读元数据，扫描记住的仓库。
        daemon.wt_init();
        daemon.pr_start();
        daemon
    })
    .await
    .map_err(|e| DaemonError::Crashed(e.to_string()))?;
    let mut daemon = daemon;
    daemon.webctl_start();
    let mut actor = tokio::spawn(daemon.run(rx));
    let mut conns = tokio::task::JoinSet::new();
    let mut next_conn = 1u64;
    let ended = loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(stream) => {
                    #[cfg(unix)]
                    {
                        use interprocess::local_socket::traits::StreamCommon as _;
                        if !berth_pty::socket::peer_uid_ok(stream.peer_creds()) {
                            log::warn!("rejected connection: peer is another user (or unknown)");
                            continue;
                        }
                    }
                    conns.spawn(connection(next_conn, stream, tx.clone()));
                    next_conn += 1;
                }
                Err(e) => {
                    log::warn!("accept: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            },
            ended = &mut actor => break ended,
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    };
    // 让各连接把排队的帧（StopDaemon 的 Ack、Bye）写完再退出，最多等 1 秒。
    drop(listener);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while conns.join_next().await.is_some() {}
    })
    .await;
    match ended {
        Ok(()) => Ok(()),
        Err(e) => Err(DaemonError::Crashed(e.to_string())),
    }
}

/// 取连接对端的 pid。Unix：把底层 socket 换成 fd 读 socket 选项（macOS 的 `peer_creds` 不给
/// pid）再换回来；Windows：命名管道的 `peer_creds` 给出客户端 pid。换不回来时连接作废。
fn peer_pid(stream: Stream) -> std::io::Result<(Stream, Option<u32>)> {
    #[cfg(unix)]
    {
        use interprocess::os::unix::uds_local_socket::tokio::Stream as Uds;
        use std::os::fd::{AsFd, OwnedFd};
        match stream {
            Stream::UdSocket(s) => {
                let fd = OwnedFd::try_from(s)?;
                let pid = crate::procs::peer_pid_fd(fd.as_fd());
                Ok((Stream::UdSocket(Uds::try_from(fd)?), pid))
            }
        }
    }
    #[cfg(windows)]
    {
        use interprocess::local_socket::traits::StreamCommon as _;
        let pid = stream.peer_creds().ok().and_then(|c| c.pid());
        Ok((stream, pid))
    }
}

/// 连上之后要在多久内握手。
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn connection(conn: u64, stream: Stream, tx: UnboundedSender<ToDaemon>) {
    // 对端 pid：hook 靠它归属到 pane（S2 规格 5.3）。
    let (stream, peer_pid) = match peer_pid(stream) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("conn {conn}: {e}");
            return;
        }
    };
    // `&Stream` 同时实现 AsyncRead 与 AsyncWrite：读写两个任务共享同一个连接。
    let stream = std::sync::Arc::new(stream);
    let wr = stream.clone();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Frame>(crate::daemon::CONN_QUEUE);
    let bulk_bytes = std::sync::Arc::new(AtomicUsize::new(0));
    let screen_bytes = std::sync::Arc::new(AtomicUsize::new(0));
    let (queued, screen_queued) = (bulk_bytes.clone(), screen_bytes.clone());
    let mut writer = tokio::spawn(async move {
        while let Some(f) = out_rx.recv().await {
            queued.fetch_sub(f.bulk_bytes(), Ordering::Relaxed);
            screen_queued.fetch_sub(f.screen_bytes(), Ordering::Relaxed);
            match f.encode() {
                Ok(bytes) => {
                    if (&*wr).write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Err(e) => log::warn!("conn {conn}: encode: {e}"),
            }
        }
        // 不调用 shutdown：interprocess 的实现不关闭连接，在 Windows 命名管道上还可能阻塞到
        // 对方读完。连接在两个任务都结束、Stream 被丢弃时关闭。
        drop(wr);
    });
    // 握手前 out_tx 由这里持有；握手时交给 actor（actor 丢弃它 = 关闭连接）。
    let mut out = Some(out_tx);
    let mut reader = FrameReader::new();
    let mut buf = vec![0u8; 16 * 1024];
    let mut reader_half: &Stream = &stream;
    let mut writer_done = false;
    // 连上了却一直不握手的：10 秒后断开（不让它一直占着一条连接；持有进程那边也是这么做的）。
    let handshake_by = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    'conn: loop {
        // 写端结束（actor 丢弃了这条连接：拒绝握手、Bye、daemon 停止）时连读端一起结束，
        // 连接才真正关闭——interprocess 的 shutdown 不关闭连接。
        let n = tokio::select! {
            r = reader_half.read(&mut buf) => match r {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            },
            _ = &mut writer => {
                writer_done = true;
                break;
            }
            _ = tokio::time::sleep_until(handshake_by), if out.is_some() => {
                log::warn!("conn {conn}: no Hello within {HANDSHAKE_TIMEOUT:?}; closing");
                break;
            }
        };
        reader.push(&buf[..n]);
        loop {
            let raw = match reader.next_frame() {
                Ok(Some(raw)) => raw,
                Ok(None) => break,
                Err(e) => {
                    log::warn!("conn {conn}: {e}");
                    break 'conn;
                }
            };
            let frame = match Frame::decode(&raw) {
                Ok(Some(f)) => f,
                Ok(None) => {
                    log::debug!("conn {conn}: skipping frame kind {}", raw.kind);
                    continue;
                }
                Err(e) => {
                    log::warn!("conn {conn}: {e}");
                    break 'conn;
                }
            };
            let msg = match (out.take(), frame) {
                (Some(o), Frame::Hello(hello)) => ToDaemon::Connect {
                    conn,
                    hello,
                    out: o,
                    wire: crate::daemon::Wire {
                        bulk_bytes: bulk_bytes.clone(),
                        screen_bytes: screen_bytes.clone(),
                        writer: writer.abort_handle(),
                    },
                    peer_pid,
                },
                (Some(_), other) => {
                    log::warn!("conn {conn}: expected Hello, got {:?}", other.kind());
                    break 'conn;
                }
                (None, frame) => ToDaemon::Frame { conn, frame },
            };
            if tx.send(msg).is_err() {
                break 'conn;
            }
        }
    }
    let _ = tx.send(ToDaemon::Disconnect { conn });
    drop(out);
    if !writer_done {
        let _ = writer.await;
    }
}
