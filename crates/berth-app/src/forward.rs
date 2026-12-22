//! 窗口里点远端 pane 的端口：经 `ssh -L` 转到本机再打开（远端复制与转发规格 3.4）。
//! ssh 的远端命令是 `cat >/dev/null`、stdin 由这个进程拿着：窗口进程没了 stdin 就关，ssh 跟着退出，不留孤儿。

use berth_i18n::tr;
use std::collections::HashMap;
use std::io::Read as _;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 一条转发的 ssh 子进程，以及它在 stderr 上说的最后一段话（后台线程一直收着：不收的话管道满了 ssh 会卡住）。
pub struct Tunnel {
    child: Mutex<Child>,
    said: Arc<Mutex<Vec<u8>>>,
}

pub type Ssh = Arc<Tunnel>;

/// stderr 只留最后这么多字节。
const SAID_MAX: usize = 4096;

impl Tunnel {
    pub fn new(mut child: Child) -> Ssh {
        let said = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut err) = child.stderr.take() {
            let said = said.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                while let Ok(n @ 1..) = err.read(&mut buf) {
                    if let Ok(mut s) = said.lock() {
                        s.extend_from_slice(&buf[..n]);
                        let over = s.len().saturating_sub(SAID_MAX);
                        s.drain(..over);
                    }
                }
            });
        }
        Arc::new(Tunnel {
            child: Mutex::new(child),
            said,
        })
    }

    fn running(&self) -> bool {
        matches!(self.child.lock().map(|mut c| c.try_wait()), Ok(Ok(None)))
    }

    fn kill(&self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn said(&self) -> String {
        self.said
            .lock()
            .map(|s| String::from_utf8_lossy(&s).trim().to_string())
            .unwrap_or_default()
    }
}

/// 远端端口 → (本机端口, ssh 子进程)。
#[derive(Default)]
pub struct Forwards {
    live: HashMap<u16, (u16, Ssh)>,
}

impl Forwards {
    /// 已转发的远端端口 → 本机端口；顺手去掉 ssh 已经退出的（网断、远端重启），下次点时重建。
    pub fn current(&mut self) -> HashMap<u16, u16> {
        self.live.retain(|_, (_, ssh)| ssh.running());
        self.live.iter().map(|(r, (l, _))| (*r, *l)).collect()
    }

    /// 远端端口 `remote` 的本机端口。已经转发的直接给；否则起一个 ssh，同时给出它（调用方等它就绪）。
    pub fn ensure(&mut self, target: &str, remote: u16) -> Result<(u16, Option<Ssh>), String> {
        if let Some(local) = self.current().get(&remote) {
            return Ok((*local, None));
        }
        let local = pick_port(remote).ok_or(tr!("本机找不到空闲端口"))?;
        let argv =
            berth_client::config::forward_argv(target, remote, local, Some("cat >/dev/null"));
        let child = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| tr!("跑不了 ssh：{e}", e = e))?;
        let ssh = Tunnel::new(child);
        self.live.insert(remote, (local, ssh.clone()));
        Ok((local, Some(ssh)))
    }

    /// 没建成的转发：结束并去掉。只认 `ssh` 这一个：断线重连后又点了一次时，旧的回调不动新建的那个。
    pub fn drop_port(&mut self, remote: u16, ssh: &Ssh) {
        if self
            .live
            .get(&remote)
            .is_some_and(|(_, s)| Arc::ptr_eq(s, ssh))
        {
            self.live.remove(&remote);
        }
        ssh.kill();
    }

    pub fn stop_all(&mut self) {
        for (_, (_, ssh)) in self.live.drain() {
            ssh.kill();
        }
    }
}

impl Drop for Forwards {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// 本机端口：同号能绑定就用同号，否则让系统给一个。
pub fn pick_port(want: u16) -> Option<u16> {
    let bind = |p: u16| {
        TcpListener::bind((Ipv4Addr::LOCALHOST, p))
            .ok()?
            .local_addr()
            .ok()
    };
    Some(bind(want).or_else(|| bind(0))?.port())
}

/// 等本机端口能连上（转发建好了）。ssh 先退出或超时：结束它，给出它在 stderr 上说的话。
pub fn wait_ready(local: u16, ssh: &Ssh, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        let running = ssh.running();
        if running && TcpStream::connect((Ipv4Addr::LOCALHOST, local)).is_ok() {
            return Ok(());
        }
        if !running || Instant::now() >= deadline {
            ssh.kill();
            // 让收 stderr 的线程收完最后一点。
            std::thread::sleep(Duration::from_millis(100));
            let said = ssh.said();
            return Err(if said.is_empty() {
                tr!("转发没建成（ssh 没说原因）").into()
            } else {
                said
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_port_gets_another_one() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let taken = held.local_addr().unwrap().port();
        let got = pick_port(taken).unwrap();
        assert_ne!(got, taken);
        drop(held);
        // 空着的就用同号。（问到的空端口放掉之后可能被并行的测试拿走：试几次。）
        let same = (0..5).any(|_| {
            let free = pick_port(0).unwrap();
            pick_port(free) == Some(free)
        });
        assert!(same);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_tunnel_reports_what_ssh_said_and_is_dropped() {
        let child = Command::new("/bin/sh")
            .args(["-c", "echo 'bind: Address already in use' >&2; exit 255"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let ssh = Tunnel::new(child);
        let port = pick_port(0).unwrap();
        let mut f = Forwards::default();
        f.live.insert(3000, (port, ssh.clone()));
        // 先等它退出：还在跑时并行的测试可能正好监听了这个端口，会被当成转发建好了。
        let until = Instant::now() + Duration::from_secs(5);
        while ssh.running() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let err = wait_ready(port, &ssh, Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("Address already in use"), "{err}");
        assert!(f.current().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_live_tunnel_is_ready_once_the_port_answers() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let child = Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .spawn()
            .unwrap();
        let ssh = Tunnel::new(child);
        let mut f = Forwards::default();
        f.live.insert(3000, (port, ssh.clone()));
        wait_ready(port, &ssh, Duration::from_secs(5)).unwrap();
        assert_eq!(f.current().get(&3000), Some(&port));
        f.stop_all();
        assert!(f.current().is_empty());
    }

    /// 断线重连后又点了同一个端口：旧转发的失败回调不去掉新建的那个。
    #[cfg(unix)]
    #[test]
    fn a_stale_failure_does_not_drop_the_new_tunnel() {
        let spawn = || {
            Tunnel::new(
                Command::new("/bin/sh")
                    .args(["-c", "sleep 30"])
                    .spawn()
                    .unwrap(),
            )
        };
        let (old, new) = (spawn(), spawn());
        let mut f = Forwards::default();
        f.live.insert(3000, (4000, new.clone()));
        f.drop_port(3000, &old);
        assert_eq!(f.current().get(&3000), Some(&4000));
        f.drop_port(3000, &new);
        assert!(f.current().is_empty());
    }
}
