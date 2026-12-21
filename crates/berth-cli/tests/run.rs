//! `berth run`（规格 E）：真的 daemon、真的仓库。
#![cfg(unix)]

mod common;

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

fn repo(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("brun{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    let root = root.canonicalize().unwrap();
    let mut git = Command::new("git");
    let o = git
        .args(["init", "-q"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(o.status.success());
    root
}

fn run(p: &berth_client::paths::Paths, dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_berth"))
        .arg("run")
        .args(args)
        .current_dir(dir)
        .envs(envs(p))
        .env_remove("BERTH_PANE_ID")
        .env("SHELL", "/bin/bash")
        .env("BERTH_APPROVE_WITHOUT_TTY", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

fn wait_file(f: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::fs::read_to_string(f) {
            Ok(t) if t.ends_with("end") => return t,
            _ => assert!(Instant::now() < deadline, "{} did not appear", f.display()),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn err(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_repo_command_runs_after_its_text_is_approved() {
    let p = paths("run1");
    let _c = Cleanup(p.clone());
    let root = repo("1");
    let conf = |run: &str| {
        let text = format!(
            "[[commands]]\nname = 'say'\nrun = \"{run}\"\nargs = [{{ name = 'how', options = ['a', 'b'] }}]\n"
        );
        std::fs::write(root.join("berth.toml"), text).unwrap();
    };
    conf("printf '%s|%s|end' {{how}} {{what}} > out.txt");
    let list = ok(run(&p, &root.join("sub"), &[]));
    assert!(
        list.contains("say  how=a|b what") && list.contains("（仓库）"),
        "{list}"
    );
    // 只是列一下：不把仓库加进侧栏。
    assert!(!ok(berth(&p, &["repo", "ls"])).contains("brun"));

    let args = ["say", "how=b", "what=$(touch pwned); '\" `id`"];
    let o = run(&p, &root, &args);
    assert!(!o.status.success() && err(&o).contains("printf '%s|%s|end' {{how}} {{what}}"));
    assert!(!root.join("out.txt").exists());
    // 批准之后在 worktree 的根目录跑，值原样到达。
    let pane = ok(run(
        &p,
        &root.join("sub"),
        &["say", "how=b", args[2], "--yes"],
    ));
    assert_eq!(pane.trim().len(), 8, "{pane}");
    assert_eq!(
        wait_file(&root.join("out.txt")),
        "b|$(touch pwned); '\" `id`|end"
    );
    assert!(!root.join("pwned").exists());
    let panes = ok(berth(&p, &["ls", "--json"]));
    assert!(panes.contains("\"say\""), "{panes}");

    // 批准过的不再问；改了一个字又要问。
    std::fs::remove_file(root.join("out.txt")).unwrap();
    ok(run(&p, &root, &["say", "how=a", "what="]));
    assert_eq!(wait_file(&root.join("out.txt")), "a||end");
    conf("printf '%s|%s|end' {{how}} {{what}} > out2.txt");
    let o = run(&p, &root, &["say", "how=a", "what=x"]);
    assert!(!o.status.success() && err(&o).contains("out2.txt"));

    for (bad, says) in [
        (&["say", "how=c", "what=x"][..], "只能是"),
        (&["say", "how=a"][..], "what"),
        (&["say", "oops"][..], "名字=值"),
        (&["nope"][..], "没有命令"),
    ] {
        let o = run(&p, &root, bad);
        assert!(!o.status.success() && err(&o).contains(says), "{}", err(&o));
    }
    // 藏了转义序列的那一条不收，并且说出来。
    std::fs::write(
        root.join("berth.toml"),
        "[[commands]]\nname = 'x'\nrun = \"touch pwned #\\u001b[2K\\rmake\"\n",
    )
    .unwrap();
    let o = run(&p, &root, &[]);
    assert!(err(&o).contains("看不见") && !err(&o).contains('\u{1b}'));
    let o = run(&p, Path::new("/"), &["--dir", "/nonexistent/x", "say"]);
    assert!(
        !o.status.success() && err(&o).contains("不在了"),
        "{}",
        err(&o)
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 自己配置里的不用批准，不在仓库里也能用；重名时在仓库的前面。pane 里的程序不能替用户批准仓库的。
#[test]
fn own_commands_need_no_approval_and_panes_cannot_approve() {
    let p = paths("run2");
    let _c = Cleanup(p.clone());
    let root = repo("2");
    std::fs::create_dir_all(&p.data_dir).unwrap();
    let mine = "[[commands]]\nname = 'who'\nrun = 'printf mine-end > who.txt'\n[[commands]]\nname = 'bad'\n";
    std::fs::write(p.data_dir.join("config.toml"), mine).unwrap();
    let theirs = "[[commands]]\nname = 'who'\nrun = 'printf repo-end > who.txt'\n\
                  [[commands]]\nname = 'other'\nrun = 'printf other-end > other.txt'\n";
    std::fs::write(root.join("berth.toml"), theirs).unwrap();
    ok(run(&p, &root.join("sub"), &["who"]));
    assert!(err(&run(&p, &root, &[])).contains("config.toml：commands 第 2 条"));
    assert_eq!(wait_file(&root.join("sub/who.txt")), "mine-end");
    let outside = std::env::temp_dir().join(format!("brun{}out", std::process::id()));
    std::fs::create_dir_all(&outside).unwrap();
    ok(run(&p, &outside, &["who"]));
    assert_eq!(wait_file(&outside.join("who.txt")), "mine-end");

    let b = env!("CARGO_BIN_EXE_berth");
    let script = format!("'{b}' run other --yes >said.txt 2>&1; printf end >>said.txt");
    let root_arg = root.to_str().unwrap();
    ok(berth(
        &p,
        &[
            "pane", "new", "--cwd", root_arg, "--", "/bin/sh", "-c", &script,
        ],
    ));
    let said = wait_file(&root.join("said.txt"));
    assert!(said.contains("不能批准"), "{said}");
    assert!(!root.join("other.txt").exists());
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}
