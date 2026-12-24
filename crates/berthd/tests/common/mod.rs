//! 测试共用：临时路径、在测试进程里起 daemon、shell 命令。
#![allow(dead_code)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use berthd::client::Client;
use berthd::paths::Paths;
use berthd::server::{DaemonError, ServeOptions, serve};
use term_proto::msg::{
    ClientKind, ClosePane, NewPane, StopDaemon, command_envelope::Command, command_reply::Reply,
};

pub fn paths(name: &str) -> Paths {
    berth_git::testdirs::sweep_old();
    // 短路径：macOS 的 Unix socket 路径上限 104 字节。
    let base = std::env::temp_dir().join(format!("bd{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    Paths {
        run_dir: base.join("r"),
        data_dir: base.join("d"),
    }
}

pub fn holder_src() -> PathBuf {
    berth_session::locate::holder_exe().expect("run `cargo build -p berth-pty` first")
}

pub fn sh(script: &str) -> Vec<String> {
    if cfg!(windows) {
        vec!["cmd.exe".into(), "/c".into(), script.into()]
    } else {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }
}

/// 每 ~0.2 秒（Windows ~1 秒）输出一行 tickN。
pub fn ticker() -> Vec<String> {
    sh(if cfg!(windows) {
        // ping -n 2 本机大约等 1 秒（-w 是应答超时，本机立即应答，不能用来计时）。
        "for /l %i in (0,1,100000) do @(echo tick%i & ping -n 2 127.0.0.1 >nul)"
    } else {
        "i=0; while :; do echo tick$i; i=$((i+1)); sleep 0.2; done"
    })
}

/// 屏幕上最大的 tickN。
pub fn max_tick(text: &str) -> Option<u64> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(|w| w.strip_prefix("tick")?.parse().ok())
        .max()
}

/// 一直等待的命令：Unix `sleep N`，Windows 用 ping 计时。
pub fn sleep_cmd(secs: u32) -> String {
    if cfg!(windows) {
        format!("ping -n {} 127.0.0.1 >nul", secs + 1)
    } else {
        format!("sleep {secs}")
    }
}

pub fn to_os(v: Vec<String>) -> Vec<OsString> {
    v.into_iter().map(OsString::from).collect()
}

pub fn connect_retry(p: &Paths) -> Client {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Client::connect(p, ClientKind::Cli) {
            Ok(c) => return c,
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("daemon did not come up: {e}"),
        }
    }
}

pub struct InProcess {
    pub paths: Paths,
    pub handle: Option<JoinHandle<Result<(), DaemonError>>>,
}

/// 在测试进程里的另一个线程上跑 daemon。
pub fn start_in_process(name: &str) -> InProcess {
    start_with_config(name, None)
}

/// `config`：配置文件的内容；None = 不读配置。
pub fn start_with_config(name: &str, config: Option<&str>) -> InProcess {
    let p = paths(name);
    let config = config.map(|text| {
        let file = p.data_dir.join("config.toml");
        std::fs::create_dir_all(&p.data_dir).unwrap();
        std::fs::write(&file, text).unwrap();
        file
    });
    let q = p.clone();
    let handle = std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(serve(
                q,
                ServeOptions {
                    holder_src: Some(holder_src()),
                    config,
                    ..ServeOptions::default()
                },
            ))
    });
    drop(connect_retry(&p));
    InProcess {
        paths: p,
        handle: Some(handle),
    }
}

pub fn new_pane(c: &mut Client, argv: Vec<String>) -> String {
    let reply = c
        .command(Command::NewPane(NewPane {
            tab: String::new(),
            near: String::new(),
            title: String::new(),
            worktree: String::new(),
            argv,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
        }))
        .unwrap();
    match reply.reply {
        Some(Reply::Ack(a)) => a.pane,
        other => panic!("NewPane failed: {other:?}"),
    }
}

pub fn wait_capture(c: &mut Client, pane: &str, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = c.capture(pane, 0).unwrap();
        if text.contains(needle) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} never appeared:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Drop for InProcess {
    /// 测试失败（panic）时也清理：关掉 pane、停掉 daemon，不留下持有进程。
    fn drop(&mut self) {
        if self.handle.is_some() {
            self.cleanup();
        }
    }
}

impl InProcess {
    /// 关掉所有 pane 后停掉 daemon。
    pub fn finish(mut self) {
        self.cleanup();
    }

    fn cleanup(&mut self) {
        let Ok(mut c) = Client::connect(&self.paths, ClientKind::Cli) else {
            return;
        };
        let ids: Vec<String> = c.snapshot().panes.iter().map(|p| p.id.clone()).collect();
        for id in ids {
            let _ = c.command(Command::ClosePane(ClosePane {
                undo: false,
                pane: id,
                grace_ms: 500,
            }));
        }
        let _ = c.wait(Duration::from_secs(10), |s| s.panes.is_empty());
        let _ = c.command(Command::StopDaemon(StopDaemon {}));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
