//! pane 运行时：拉起持有进程、连接、读写线程，以及 daemon 侧的终端（规格 5.3）。
//!
//! 持有进程的客户端库是同步的：读线程阻塞在 `recv` 上，把事件交给回调（daemon 把它转进 actor）；
//! 写线程从通道取输入、尺寸与结束请求。term-core 的终端在 actor 里，不跨线程。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use berth_pty::client::{HolderEvent, HolderInfo, PtyHolder, spawn_holder};
use berth_pty::spawn::SpawnSpec;
use berth_session::gate::ReplyGate;
use term_core::{TermEngine, TermEvent, Terminal};

use crate::holder_exe;
use berth_client::paths::Paths;

#[derive(Debug)]
pub enum PaneEvent {
    Output {
        offset: u64,
        bytes: Vec<u8>,
        /// 处理完（或者丢掉）这块时放手，读线程才接着读。
        credit: Credit,
    },
    Exited(i32),
    Lost(String),
}

/// 一个 pane 读出来、还没处理的输出最多这么多字节。再多就不读了：积压留在持有进程与 PTY 里，程序自己会等。
/// 不限的话，一个 pane 猛发贵的命令（解压图片）能让别的 pane 等几十秒、daemon 的内存涨到几个 GB。
const MAX_BACKLOG: usize = 256 * 1024;
/// 等这么久还没空位，上限就放宽到现在的积压再加一份 `MAX_BACKLOG`；之后每消化一些，上限就降它的一半，直到复原。持有进程 5 秒看不到进展会断开我们
///（`STALL_TIMEOUT`），之后程序接着跑、把没读的输出从它的缓冲里挤掉：状态线程偶尔忙上几秒时，宁可多占
/// 一点内存。要按字节加、不能一次只放一块：Linux 的 PTY 一块才 4 KiB，而被卡住的写要等 socket 缓冲空出
/// 一半（一百多 KiB）才醒。
const MAX_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug)]
struct Backlog {
    held: Mutex<Held>,
    drained: Condvar,
}

#[derive(Debug)]
struct Held {
    bytes: usize,
    /// 现在的上限，不低于 `MAX_BACKLOG`。
    limit: usize,
}

impl Backlog {
    fn new() -> Arc<Backlog> {
        Arc::new(Backlog {
            held: Mutex::new(Held {
                bytes: 0,
                limit: MAX_BACKLOG,
            }),
            drained: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 等到有空位，占上 `n` 字节。
    fn take(self: &Arc<Self>, n: usize) -> Credit {
        let mut held = self.lock();
        let mut deadline = Instant::now() + MAX_WAIT;
        while held.bytes > 0 && held.bytes + n > held.limit {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                held.limit = held.bytes + MAX_BACKLOG;
                deadline = Instant::now() + MAX_WAIT;
                continue;
            }
            held = self
                .drained
                .wait_timeout(held, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        held.bytes += n;
        Credit {
            backlog: self.clone(),
            bytes: n,
        }
    }
}

/// 一块输出占着的位置，丢弃时让出来。
#[derive(Debug)]
pub struct Credit {
    backlog: Arc<Backlog>,
    bytes: usize,
}

impl Drop for Credit {
    fn drop(&mut self) {
        let mut held = self.backlog.lock();
        held.bytes -= self.bytes;
        // 只降一半，另一半是腾出来的空位：全降的话消化多少都收不进新的，又会等到超时、再放宽，
        // 消化得慢的时候积压就一直涨。
        held.limit = held.limit.saturating_sub(self.bytes / 2).max(MAX_BACKLOG);
        drop(held);
        self.backlog.drained.notify_one();
    }
}

pub struct PaneSpawn {
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

/// `requested` 为空时用 daemon 自己的环境；覆盖 `TERM` / `COLORTERM`，设 `BERTH_PANE_ID`。
pub fn build_env(requested: Vec<(OsString, OsString)>, pane_id: &str) -> Vec<(OsString, OsString)> {
    let base = if requested.is_empty() {
        SpawnSpec::current_env()
    } else {
        requested
    };
    let mut env: Vec<(OsString, OsString)> = base
        .into_iter()
        .filter(|(k, _)| {
            !["TERM", "COLORTERM", "BERTH_PANE_ID"]
                .iter()
                .any(|n| k == n)
        })
        .collect();
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env.push(("BERTH_PANE_ID".into(), pane_id.into()));
    // `berth claude-teams` 的 teammate：tmux 会给每个 pane 设自己的 `TMUX_PANE`。
    let shim = format!("/{}/", berth_client::ids::TMUX_SHIM);
    let teams = env
        .iter()
        .any(|(k, v)| k == "TMUX" && v.to_string_lossy().contains(&shim));
    if let Some(n) = berth_client::ids::tmux_pane(pane_id).filter(|_| teams) {
        env.retain(|(k, _)| k != "TMUX_PANE");
        env.push(("TMUX_PANE".into(), n.into()));
    }
    env
}

/// 记下的命令里的 `berth`（比如侧栏里打开的别的机器的 pane）已经不在了（应用换了位置、升级）：换成和 daemon
/// 同目录的那份。别的命令不动。
fn own_berth(mut argv: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let name = if cfg!(windows) { "berth.exe" } else { "berth" };
    let gone = argv.first().map(Path::new).is_some_and(|p| {
        p.is_absolute()
            && p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
            && !p.exists()
    });
    if gone
        && let Some(mine) = std::env::current_exe()
            .ok()
            .map(|e| plain(&e.with_file_name(name)))
            .filter(|p| p.exists())
    {
        argv[0] = mine.into();
    }
    argv
}

/// Windows 上 `current_exe` 可能给 `\\?\` 开头的写法：放进命令行时去掉（shell、别的程序不一定认）。
fn plain(p: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC")
        {
            return std::path::PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

/// 安装持有进程副本并拉起它（阻塞：调用方放进 `spawn_blocking`）。
pub fn spawn(paths: &Paths, pane_id: &str, holder_src: &Path, s: PaneSpawn) -> Result<(), String> {
    let exe = holder_exe::install(holder_src, &paths.data_dir)
        .map_err(|e| format!("install {}: {e}", holder_src.display()))?;
    let socket = paths.holder_socket(pane_id).map_err(|e| e.to_string())?;
    let spec = SpawnSpec {
        argv: own_berth(s.argv),
        cwd: s.cwd,
        env: s.env,
        cols: s.cols.max(1),
        rows: s.rows.max(1),
    };
    // Linux：刚写完的副本可能还被某个并发 fork 出、尚未 exec 的子进程持有写句柄，
    // exec 会得到 ETXTBSY（Text file busy）。这是暂时的，短暂重试即可。
    let mut attempts = 0;
    let spawned = loop {
        match spawn_holder(&exe, &spec, &socket) {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 20 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            other => break other.map_err(|e| e.to_string())?,
        }
    };
    spawned.detach();
    Ok(())
}

enum WriteOp {
    Input(Vec<u8>),
    Resize(u16, u16),
    CellPixels(u16, u16),
    Kill(Duration),
}

/// 到一个持有进程的连接。丢弃时写线程丢弃连接（发 `Bye`），持有进程继续运行。
pub struct PaneIo {
    tx: Sender<WriteOp>,
    closed: Arc<AtomicBool>,
    /// 排着还没写给持有进程的输入字节（写线程写一条减一条）。
    queued: Arc<std::sync::atomic::AtomicUsize>,
}

/// 排着的输入最多多少字节（持有进程自己的输入缓冲 8 MiB；再多就是程序不读了，不再攒）。
const MAX_QUEUED_INPUT: usize = 16 * 1024 * 1024;

/// 再排 `len` 字节还在上限里吗。
fn input_admits(queued: usize, len: usize) -> bool {
    queued.saturating_add(len) <= MAX_QUEUED_INPUT
}

impl PaneIo {
    /// `resume_from`：首次连接用 `RESUME_OLDEST`；断线重连用上次读到的结尾偏移。
    pub fn connect(
        socket: &str,
        resume_from: u64,
        timeout: Duration,
        events: impl Fn(PaneEvent) + Send + 'static,
    ) -> Result<(HolderInfo, PaneIo), String> {
        // Unix：socket 文件不存在就是持有进程不在了，不必重试到超时。
        #[cfg(unix)]
        if !Path::new(socket).exists() {
            return Err(format!("{socket}: no such holder"));
        }
        let holder = PtyHolder::connect_with_retry(socket, resume_from, timeout)
            .map_err(|e| e.to_string())?;
        let info = holder.info();
        let (mut output, mut input) = holder.split();
        let closed = Arc::new(AtomicBool::new(false));
        let reader_closed = closed.clone();
        std::thread::Builder::new()
            .name("berthd-pane-read".into())
            .spawn(move || {
                let backlog = Backlog::new();
                loop {
                    let (ev, last) = match output.recv() {
                        Ok(HolderEvent::Output { offset, bytes }) => {
                            let credit = backlog.take(bytes.len());
                            let ev = PaneEvent::Output {
                                offset,
                                bytes,
                                credit,
                            };
                            (ev, false)
                        }
                        Ok(HolderEvent::Exited(code)) => (PaneEvent::Exited(code), true),
                        Ok(HolderEvent::Error { code, message }) => (
                            PaneEvent::Lost(format!("holder error {code}: {message}")),
                            true,
                        ),
                        Ok(HolderEvent::Detached) => {
                            (PaneEvent::Lost("taken over by another client".into()), true)
                        }
                        Err(e) => (PaneEvent::Lost(e.to_string()), true),
                    };
                    // 有意丢弃的连接不再上报（之后的读错误只是 Bye 的结果）。
                    if reader_closed.load(Ordering::Acquire) {
                        return;
                    }
                    events(ev);
                    if last {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let (tx, rx) = channel::<WriteOp>();
        let queued = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let written = queued.clone();
        std::thread::Builder::new()
            .name("berthd-pane-write".into())
            .spawn(move || {
                for op in rx {
                    let result = match op {
                        WriteOp::Input(bytes) => {
                            let r = input.send_input(&bytes);
                            written.fetch_sub(bytes.len(), Ordering::Relaxed);
                            r
                        }
                        WriteOp::Resize(cols, rows) => input.resize(cols, rows),
                        WriteOp::CellPixels(w, h) => input.set_cell_pixels(w, h),
                        WriteOp::Kill(grace) => input.kill_tree(grace),
                    };
                    if let Err(e) = result {
                        log::warn!("pane write: {e}");
                    }
                }
                // 通道关闭：丢弃 input，发 Bye。
            })
            .map_err(|e| e.to_string())?;
        Ok((info, PaneIo { tx, closed, queued }))
    }

    /// 持有进程确实不在了：socket 没有人听。超时、握手失败都不算（它可能只是一时没有回音）。
    pub fn holder_gone(socket: &str) -> bool {
        #[cfg(unix)]
        {
            use std::io::ErrorKind::{ConnectionRefused, NotFound};
            std::os::unix::net::UnixStream::connect(socket)
                .is_err_and(|e| matches!(e.kind(), NotFound | ConnectionRefused))
        }
        #[cfg(windows)]
        {
            // 打开命名管道会占掉一个实例；只问它在不在。
            use std::io::ErrorKind::NotFound;
            let pipe = match socket.starts_with(r"\\.\pipe\") {
                true => socket.to_string(),
                false => format!(r"\\.\pipe\{socket}"),
            };
            std::fs::metadata(pipe).is_err_and(|e| e.kind() == NotFound)
        }
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        // 程序不读输入、又一直有粘贴进来：超过上限的丢掉（不让 daemon 的内存一直涨）。
        if !input_admits(self.queued.load(Ordering::Relaxed), bytes.len()) {
            log::warn!("pane input queue full; dropped {} bytes", bytes.len());
            return;
        }
        self.queued.fetch_add(bytes.len(), Ordering::Relaxed);
        // 写线程已经没了也不要紧：这个 PaneIo 要丢了，计数没人看。
        let _ = self.tx.send(WriteOp::Input(bytes));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.tx.send(WriteOp::Resize(cols, rows));
    }

    /// 单元格的像素大小变了：PTY 的窗口大小跟着带上像素。
    pub fn set_cell_pixels(&self, width: u16, height: u16) {
        let _ = self.tx.send(WriteOp::CellPixels(width, height));
    }

    /// 结束进程树（宽限后强制）。连接保留，好让持有进程把 Exited 送达后立即退出。
    pub fn kill(&self, grace: Duration) {
        let _ = self.tx.send(WriteOp::Kill(grace));
    }
}

impl Drop for PaneIo {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// daemon 里的终端：解析输出（用于 capture、标题与查询应答），重放历史时不重复应答。
pub struct PaneTerm {
    pub term: Terminal,
    pub(crate) gate: ReplyGate,
    /// 图片的字节：和终端内核里的宿主是同一份。没打开图片时是 None。
    pub images: Option<crate::images::PaneImages>,
    /// 一个单元格的像素大小；(0, 0) = 不知道。
    pub cell: (u16, u16),
}

impl PaneTerm {
    fn with_gate(info: &HolderInfo, history_end: u64, scrollback: usize) -> PaneTerm {
        PaneTerm {
            term: Terminal::with_scrollback(info.cols.max(1), info.rows.max(1), scrollback),
            gate: ReplyGate::new(history_end),
            images: None,
            cell: (0, 0),
        }
    }

    /// 刚由 daemon 拉起的 pane：连上之前 shell 发出的查询从没有终端应答过，全部照常应答。
    /// `scrollback`：滚动历史最多多少字节。
    pub fn new_fresh(info: &HolderInfo, scrollback: usize) -> PaneTerm {
        PaneTerm::with_gate(info, 0, scrollback)
    }

    /// daemon 重启：从检查点接着来。检查点之后的字节已经不在持有进程的缓冲里了（中间有缺口）：没有，
    /// 调用方照旧从缓冲里最早的字节重放。
    pub fn from_checkpoint(
        info: &HolderInfo,
        scrollback: usize,
        ck: &crate::checkpoint::Checkpoint,
    ) -> Option<PaneTerm> {
        // 比缓冲里最早的还早（中间被挤掉了）；比持有进程到现在的输出还多（不是这个进程的：同一个 pane 换过进程）。
        if ck.offset < info.output_start || ck.offset > info.history_end {
            return None;
        }
        // 检查点按存的时候的尺寸喂（daemon 喂完再改成现在的）。
        Some(PaneTerm {
            term: Terminal::with_scrollback(ck.cols, ck.rows, scrollback),
            gate: ReplyGate::new(info.history_end),
            images: None,
            cell: (0, 0),
        })
    }

    /// 重连已有的 pane（daemon 重启）：历史里的查询当初已经应答过，重放时不再应答。
    pub fn new_resumed(info: &HolderInfo, scrollback: usize) -> PaneTerm {
        PaneTerm::with_gate(info, info.history_end, scrollback)
    }

    /// 返回要写回 PTY 的应答与终端事件。
    pub fn feed(&mut self, offset: u64, bytes: &[u8]) -> (Vec<u8>, Vec<TermEvent>) {
        let mut events = Vec::new();
        let replies = self
            .gate
            .feed_events(&mut self.term, offset, bytes, &mut events);
        (replies, events)
    }

    /// 逐行文本：去掉行尾空白与末尾空行。`lines == 0`：当前屏幕；`lines > 0`：最后 `lines` 行——
    /// 屏幕上的不够时接着从滚动历史里往前取（滚出屏幕的输出也拿得到）。
    pub fn capture(&self, lines: u32) -> String {
        self.capture_with(lines, false)
    }

    /// `keep_blank`：屏幕末尾的空行也留着（tmux shim 按行号裁要屏幕的每一行都在）。
    pub fn capture_with(&self, lines: u32, keep_blank: bool) -> String {
        let text = |cells: &[term_core::RenderCell]| -> String {
            cells
                .iter()
                .map(|c| c.text())
                .collect::<String>()
                .trim_end()
                .to_string()
        };
        let grid = self.term.snapshot();
        let cols = usize::from(grid.cols);
        let mut rows: Vec<String> = grid.cells.chunks(cols.max(1)).map(text).collect();
        while !keep_blank && rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        if lines == 0 {
            return rows.join("\n");
        }
        let want = lines as usize;
        if rows.len() > want {
            rows.drain(..rows.len() - want);
        } else {
            // 从历史的最新一端往前取，补够为止。
            let history = self.term.scrollback().rows;
            let take = (want - rows.len()).min(history);
            let mut older: Vec<String> = (history - take..history)
                .filter_map(|i| self.term.history_row(i))
                .map(|row| text(&row.cells))
                .collect();
            older.append(&mut rows);
            rows = older;
        }
        rows.join("\n")
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_checkpoint_is_used_only_when_the_buffer_continues_it() {
        let info = HolderInfo {
            version: 1,
            root_pid: 1,
            cols: 80,
            rows: 24,
            output_start: 1000,
            history_end: 5000,
            exited: None,
        };
        let ck = |offset| crate::checkpoint::Checkpoint {
            offset,
            cols: 100,
            rows: 30,
            bookmarks: Vec::new(),
            bytes: Vec::new(),
        };
        let size = |t: PaneTerm| term_core::TermEngine::size(&t.term);
        assert_eq!(
            PaneTerm::from_checkpoint(&info, 0, &ck(1000)).map(size),
            Some((100, 30))
        );
        assert!(PaneTerm::from_checkpoint(&info, 0, &ck(5000)).is_some());
        // 中间被挤掉了。
        assert!(PaneTerm::from_checkpoint(&info, 0, &ck(999)).is_none());
        // 不是这个进程的（同一个 pane 换过进程）。
        assert!(PaneTerm::from_checkpoint(&info, 0, &ck(5001)).is_none());
    }

    /// tmux 的行号要屏幕的每一行都在：末尾的空行也留着，历史取多少就是多少。
    #[test]
    fn capture_can_keep_blank_rows_for_tmux_numbering() {
        let info = HolderInfo {
            version: 1,
            root_pid: 1,
            cols: 20,
            rows: 4,
            output_start: 0,
            history_end: 0,
            exited: None,
        };
        let mut t = PaneTerm::new_fresh(&info, 1 << 20);
        t.feed(0, b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\n\x1b[2J\x1b[Hx");
        assert_eq!(t.capture(0), "x");
        assert_eq!(t.capture_with(0, true), "x\n\n\n");
        // 屏幕 4 行 + 历史 2 行。
        let got = t.capture_with(6, true);
        let lines: Vec<&str> = got.split('\n').collect();
        assert_eq!(lines.len(), 6, "{got:?}");
        assert_eq!(lines[2], "x");
    }

    use super::*;

    /// 排着的输入有上限：程序不读时再粘贴进来的丢掉。
    #[test]
    fn input_queue_is_bounded() {
        assert!(input_admits(0, 4 << 20));
        assert!(input_admits(12 << 20, 4 << 20));
        assert!(!input_admits(14 << 20, 4 << 20));
    }

    /// 停顿过一次、之后消化得慢（每秒约 200 KiB）而输出源源不断：积压不再涨，慢慢降回上限。
    #[test]
    fn a_slow_consumer_does_not_grow_the_backlog() {
        let backlog = Backlog::new();
        let (tx, rx) = channel();
        let producer = backlog.clone();
        std::thread::spawn(move || while tx.send(producer.take(4096)).is_ok() {});
        std::thread::sleep(MAX_WAIT + MAX_WAIT / 2);
        let stalled = backlog.lock().bytes;
        assert!(stalled > MAX_BACKLOG);
        for _ in 0..200 {
            drop(rx.recv().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
        let now = backlog.lock().bytes;
        assert!(now < stalled, "{stalled} -> {now}");
    }

    /// 没人处理时：先到上限为止，之后每秒再放一份——小块（Linux 的 PTY 一次 4 KiB）也一样快。
    #[test]
    fn a_stuck_consumer_still_lets_whole_batches_through() {
        let backlog = Backlog::new();
        let start = Instant::now();
        let mut held = Vec::new();
        while held.len() * 4096 < 3 * MAX_BACKLOG {
            held.push(backlog.take(4096));
            if held.len() * 4096 == MAX_BACKLOG {
                assert!(start.elapsed() < MAX_WAIT);
            }
        }
        let took = start.elapsed();
        assert!(took >= 2 * MAX_WAIT && took < 4 * MAX_WAIT, "{took:?}");
        // 一边消化、一边一直有新的来：上限照样一路降回去。
        let mut held = std::collections::VecDeque::from(held);
        let mut before = usize::MAX;
        while held.len() * 4096 > MAX_BACKLOG {
            held.pop_front();
            held.pop_front();
            let state = backlog.lock();
            let (bytes, limit) = (state.bytes, state.limit);
            drop(state);
            assert!(limit < before || limit == MAX_BACKLOG);
            before = limit;
            if bytes + 4096 <= limit {
                held.push_back(backlog.take(4096));
            }
        }
        held.clear();
        let left = backlog.lock();
        assert_eq!((left.bytes, left.limit), (0, MAX_BACKLOG));
    }
}

#[cfg(test)]
mod own_berth_tests {
    use super::own_berth;

    /// 记下的 berth 不在了：换成 daemon 同目录的（测试里那份不一定有，就看没变）；别的命令不动。
    #[test]
    fn a_missing_berth_is_replaced_and_others_stay() {
        let name = if cfg!(windows) { "berth.exe" } else { "berth" };
        let gone = std::env::temp_dir().join("berth-no-such-dir").join(name);
        let got = own_berth(vec![gone.clone().into(), "attach".into()]);
        let mine = std::env::current_exe().unwrap().with_file_name(name);
        let want = if mine.exists() { mine } else { gone };
        assert_eq!(got[0], want.into_os_string());
        assert_eq!(got[1], "attach");
        let sh = std::ffi::OsString::from("/no/such/sh");
        assert_eq!(own_berth(vec![sh.clone()])[0], sh);
    }
}
