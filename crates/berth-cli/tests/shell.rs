//! shell 集成的端到端（S2a 计划 2 Task 4）：用户的 rc 把 ~/.local/bin 放到 PATH 最前面，
//! Berth 的 zsh / bash pane 里 `claude` 仍是 Berth 的包装脚本。zsh / bash 不在时跳过。
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;

struct Cleanup(berth_client::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {name}")])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (o.status.success() && !s.is_empty()).then(|| PathBuf::from(s))
}

/// 临时 HOME：rc 文件把 ~/.local/bin 放到 PATH 最前面并设 FOO；那里有一个假 claude。
fn home(name: &str, rc: &str) -> PathBuf {
    let h = std::env::temp_dir().join(format!("bsh{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&h);
    let bin = h.join(".local").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    std::fs::write(&fake, "#!/bin/sh\necho fake-claude\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        h.join(rc),
        "export PATH=\"$HOME/.local/bin:$PATH\"\nexport FOO=user-rc\nalias hi='echo alias-ok'\n",
    )
    .unwrap();
    h
}

fn run_shell(name: &str, shell: &Path, rc: &str) {
    let p = paths(name);
    let _c = Cleanup(p.clone());
    let h = home(name, rc);
    let o = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "new", "--"])
        .arg(shell)
        .envs(envs(&p))
        .env("HOME", &h)
        .env_remove("ZDOTDIR")
        .output()
        .unwrap();
    let id = ok(o).trim().to_string();
    // 等提示符出来再输入
    std::thread::sleep(Duration::from_millis(800));
    ok(berth(
        &p,
        &[
            "pane",
            "send",
            &id,
            "--text",
            "echo AT:$(command -v claude):$FOO; hi",
            "--enter",
        ],
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    let text = loop {
        let text = ok(berth(&p, &["pane", "capture", &id]));
        if text.contains("alias-ok") {
            break text;
        }
        assert!(Instant::now() < deadline, "no output:\n{text}");
        std::thread::sleep(Duration::from_millis(100));
    };
    // 80 列的 pane 会把长行折开：去掉换行再找。
    let joined: String = text.lines().collect();
    assert!(
        joined.contains("/shims/claude:user-rc"),
        "claude should be the Berth shim and user rc should have run:\n{text}"
    );
}

#[test]
fn shim_stays_first_after_user_rc_zsh() {
    let Some(zsh) = which("zsh") else {
        eprintln!("zsh not installed; skipping");
        return;
    };
    run_shell("z", &zsh, ".zshrc");
}

#[test]
fn shim_stays_first_after_user_rc_bash() {
    let Some(bash) = which("bash") else {
        eprintln!("bash not installed; skipping");
        return;
    };
    run_shell("b", &bash, ".bashrc");
}

/// 在 `shell` 的 pane 里执行 `cmd`，等到屏幕上出现 `want`。`setup` 在临时 HOME 里写文件。
fn expect_in_shell(name: &str, shell: &Path, files: &[(&str, &str)], cmd: &str, want: &str) {
    let p = paths(name);
    let _c = Cleanup(p.clone());
    let h = std::env::temp_dir().join(format!("bsh{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&h);
    for (rel, body) in files {
        let f = h.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, body).unwrap();
    }
    std::fs::create_dir_all(&h).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "new", "--"])
        .arg(shell)
        .envs(envs(&p))
        .env("HOME", &h)
        .env_remove("ZDOTDIR")
        .env_remove("PROMPT_COMMAND")
        .output()
        .unwrap();
    let id = ok(o).trim().to_string();
    std::thread::sleep(Duration::from_millis(800));
    ok(berth(&p, &["pane", "send", &id, "--text", cmd, "--enter"]));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = ok(berth(&p, &["pane", "capture", &id]));
        if text.contains(want) {
            return;
        }
        assert!(Instant::now() < deadline, "never saw {want:?}:\n{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn zsh_user_zshenv_can_default_zdotdir() {
    let Some(zsh) = which("zsh") else {
        return;
    };
    expect_in_shell(
        "zd",
        &zsh,
        &[
            (
                ".zshenv",
                "export ZDOTDIR=\"${ZDOTDIR:-$HOME/.config/zsh}\"\n",
            ),
            (".config/zsh/.zshrc", "alias hi='echo XDG-RC-OK'\n"),
        ],
        "hi",
        "XDG-RC-OK",
    );
}

#[test]
fn bash_prompt_command_sees_last_status() {
    let Some(bash) = which("bash") else {
        return;
    };
    expect_in_shell(
        "bs",
        &bash,
        &[(".bashrc", "PROMPT_COMMAND='echo LAST=$?'\n")],
        "false",
        "LAST=1",
    );
}
