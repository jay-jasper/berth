//! 一条连接到 daemon 的字节流（S6e）：本机的 socket，或一个子进程的 stdin/stdout
//!（`ssh host berth daemon proxy --stdio` 这类传输命令）。帧与握手都不变。

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use interprocess::local_socket::Stream;

/// stderr 最多留多少字节（连不上时给用户看最后这一段）。
const STDERR_KEEP: usize = 4096;

pub enum Pipe {
    Local(Stream),
    Child {
        child: Mutex<Child>,
        /// 放手时先关掉它（传输命令读到结尾自己退出），再等一会儿。
        input: Mutex<Option<ChildStdin>>,
        /// 只有读线程读。
        output: Mutex<ChildStdout>,
        stderr: Arc<Mutex<Vec<u8>>>,
        /// stderr 读完了（传输命令退出、或把它关了）时收到一个信号。
        stderr_done: Mutex<Receiver<()>>,
    },
}

impl Pipe {
    /// 起好的子进程（stdin、stdout、stderr 都要是管道）。
    pub(crate) fn child(mut child: Child) -> std::io::Result<Pipe> {
        let missing = || std::io::Error::other("transport command without piped stdio");
        let input = child.stdin.take().ok_or_else(missing)?;
        let output = child.stdout.take().ok_or_else(missing)?;
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let (done, stderr_done) = channel();
        if let Some(mut err) = child.stderr.take() {
            let keep = stderr.clone();
            std::thread::spawn(move || {
                // shortcut: 传输命令的子进程（ssh 的 ControlPersist 主进程）一直占着 stderr 时这个线程不结束；
                // 每次连接最多留一个，等真的碰到再处理。
                let mut chunk = [0u8; 1024];
                while let Ok(n) = err.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let mut b = keep.lock().unwrap_or_else(|e| e.into_inner());
                    b.extend_from_slice(&chunk[..n]);
                    let extra = b.len().saturating_sub(STDERR_KEEP);
                    b.drain(..extra);
                }
                let _ = done.send(());
            });
        } else {
            let _ = done.send(());
        }
        Ok(Pipe::Child {
            child: Mutex::new(child),
            input: Mutex::new(Some(input)),
            output: Mutex::new(output),
            stderr,
            stderr_done: Mutex::new(stderr_done),
        })
    }

    /// 结束传输命令（握手超时时）。
    pub(crate) fn kill(&self) {
        if let Pipe::Child { child, .. } = self {
            let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }

    /// 等传输命令退出、它的 stderr 读完，最多 `limit`（连不上时，好拿到它最后说的话）。
    pub(crate) fn settle(&self, limit: Duration) {
        let Pipe::Child {
            child, stderr_done, ..
        } = self
        else {
            return;
        };
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            let exited = child.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
            if !matches!(exited, Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let _ = stderr_done
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recv_timeout(left.max(Duration::from_millis(50)));
    }

    /// 传输命令在 stderr 上说的最后一段（去掉首尾空白）；本机连接为空。
    pub fn stderr_tail(&self) -> String {
        match self {
            Pipe::Local(_) => String::new(),
            Pipe::Child { stderr, .. } => {
                let b = stderr.lock().unwrap_or_else(|e| e.into_inner());
                String::from_utf8_lossy(&b).trim().to_string()
            }
        }
    }

    /// 传输子进程的 pid（测试里用来模拟断线）。
    pub fn transport_pid(&self) -> Option<u32> {
        match self {
            Pipe::Local(_) => None,
            Pipe::Child { child, .. } => Some(child.lock().unwrap_or_else(|e| e.into_inner()).id()),
        }
    }
}

impl Read for &Pipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Pipe::Local(s) => (&*s).read(buf),
            Pipe::Child { output, .. } => {
                output.lock().unwrap_or_else(|e| e.into_inner()).read(buf)
            }
        }
    }
}

impl Write for &Pipe {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Pipe::Local(s) => (&*s).write(buf),
            Pipe::Child { input, .. } => {
                match input.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    Some(i) => i.write(buf),
                    None => Err(std::io::ErrorKind::BrokenPipe.into()),
                }
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Pipe::Local(s) => (&*s).flush(),
            Pipe::Child { input, .. } => {
                match input.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    Some(i) => i.flush(),
                    None => Ok(()),
                }
            }
        }
    }
}

impl Drop for Pipe {
    /// 最后一个持有者放手时：先关它的 stdin（`Bye` 已经写进去了，让传输命令把它送完、自己退出），
    /// 等一小会儿还在就结束它，收掉进程。
    fn drop(&mut self) {
        if let Pipe::Child { child, input, .. } = self {
            drop(input.get_mut().unwrap_or_else(|e| e.into_inner()).take());
            let child = child.get_mut().unwrap_or_else(|e| e.into_inner());
            let deadline = Instant::now() + Duration::from_millis(500);
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
