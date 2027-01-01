//! 检测 agent 命令行：装没装（PATH 里找）、版本（`--version`，有超时：一家卡住不拖住整页）。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::catalog::{Class, providers};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStatus {
    pub id: String,
    pub path: Option<String>,
    pub version: Option<String>,
}

/// 在 PATH 里找目录里每个 agent 命令行，并行问版本。
pub fn detect_agents(timeout: Duration) -> Vec<AgentStatus> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    detect_in(&dirs, timeout)
}

pub(crate) fn detect_in(dirs: &[PathBuf], timeout: Duration) -> Vec<AgentStatus> {
    let handles: Vec<_> = providers()
        .iter()
        .filter(|p| p.class == Class::Agent)
        .map(|p| {
            let path = p.exe.iter().find_map(|e| locate(dirs, e));
            let args = p.version_args;
            let id = p.id.to_string();
            std::thread::spawn(move || {
                // 没写版本参数的不问（有的程序问版本有副作用）。
                let version = path
                    .as_deref()
                    .filter(|_| !args.is_empty())
                    .and_then(|x| version_of(x, args, timeout));
                AgentStatus {
                    id,
                    path: path.map(|x| x.display().to_string()),
                    version,
                }
            })
        })
        .collect();
    handles.into_iter().filter_map(|h| h.join().ok()).collect()
}

fn locate(dirs: &[PathBuf], exe: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd", "bat", "ps1"]
            .iter()
            .map(|x| format!("{exe}.{x}"))
            .collect()
    } else {
        vec![exe.to_string()]
    };
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// 跑 `<exe> <args>`，超时就结束它；版本取输出里第一个 `数字.数字…`。
fn version_of(exe: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    first_version(&out)
}

fn first_version(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            let v = s[start..i].trim_end_matches('.');
            if v.contains('.') {
                return Some(v.to_string());
            }
        }
        i += 1;
    }
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    fn fake(dir: &std::path::Path, name: &str, script: &str) {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn detect_times_out_and_reads_versions() {
        let dir = std::env::temp_dir().join(format!("bdetect{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        fake(&dir, "claude", "sleep 30");
        fake(&dir, "codex", "echo codex-cli 1.2.3");
        let started = Instant::now();
        let got = super::detect_in(std::slice::from_ref(&dir), Duration::from_millis(300));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        let of = |id: &str| got.iter().find(|s| s.id == id).unwrap().clone();
        let claude = of("claude-code");
        assert!(claude.path.is_some());
        assert_eq!(claude.version, None);
        assert_eq!(of("codex").version.as_deref(), Some("1.2.3"));
        assert_eq!(of("aider").path, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
