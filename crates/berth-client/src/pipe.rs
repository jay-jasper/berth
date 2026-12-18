//! 一条连接到 daemon 的字节流（S6e）：本机的 socket，或一个子进程的 stdin/stdout
//!（`ssh host berth daemon proxy --stdio` 这类传输命令）。帧与握手都不变。

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex};

use interprocess::local_socket::Stream;

/// stderr 最多留多少字节（连不上时给用户看最后这一段）。
const STDERR_KEEP: usize = 4096;

pub enum Pipe {
    Local(Stream),
    Child {
        child: Mutex<Child>,
        input: Mutex<ChildStdin>,
        /// 只有读线程读。
        output: Mutex<ChildStdout>,
        stderr: Arc<Mutex<Vec<u8>>>,
    },
}

impl Pipe {
    /// 起好的子进程（stdin、stdout、stderr 都要是管道）。
    pub(crate) fn child(mut child: Child) -> std::io::Result<Pipe> {
        let missing = || std::io::Error::other("transport command without piped stdio");
        let input = child.stdin.take().ok_or_else(missing)?;
        let output = child.stdout.take().ok_or_else(missing)?;
        let stderr = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut err) = child.stderr.take() {
            let keep = stderr.clone();
            std::thread::spawn(move || {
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
            });
        }
        Ok(Pipe::Child {
            child: Mutex::new(child),
            input: Mutex::new(input),
            output: Mutex::new(output),
            stderr,
        })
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
            Pipe::Child { input, .. } => input.lock().unwrap_or_else(|e| e.into_inner()).write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Pipe::Local(s) => (&*s).flush(),
            Pipe::Child { input, .. } => input.lock().unwrap_or_else(|e| e.into_inner()).flush(),
        }
    }
}

impl Drop for Pipe {
    /// 最后一个持有者（读线程读到结尾之后）放手时：传输命令还在就结束它，收掉进程。
    fn drop(&mut self) {
        if let Pipe::Child { child, .. } = self {
            let child = child.get_mut().unwrap_or_else(|e| e.into_inner());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
