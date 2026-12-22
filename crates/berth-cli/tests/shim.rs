//! `berth shim`：包装脚本的判断（S2a 计划 2 Task 2）。假的 claude / codex 是 sh 脚本，只在 Unix 上测。
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    root: PathBuf,
    fakebin: PathBuf,
    shims: PathBuf,
    settings: PathBuf,
}

fn write_exe(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!("bshimt{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fakebin = root.join("bin");
    let shims = root.join("data").join("shims");
    let hooks = root.join("data").join("hooks");
    for d in [&fakebin, &shims, &hooks] {
        std::fs::create_dir_all(d).unwrap();
    }
    // 假命令：每个参数一行，最后一行是 BERTH_AGENT_HOOKED
    for agent in ["claude", "codex"] {
        write_exe(
            &fakebin.join(agent),
            "#!/bin/sh\nfor a in \"$@\"; do printf 'ARG:%s\\n' \"$a\"; done\nprintf 'HOOKED:%s\\n' \"$BERTH_AGENT_HOOKED\"\n",
        );
        // shim 目录里的脚本就是调用 berth shim 的那种（防止找真命令时找回自己）
        write_exe(
            &shims.join(agent),
            &format!(
                "#!/bin/sh\n# berth-shim\nexec '{}' shim {agent} -- \"$@\"\n",
                env!("CARGO_BIN_EXE_berth")
            ),
        );
    }
    let settings = hooks.join("claude-settings.json");
    std::fs::write(
        &settings,
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"berth hook Stop --agent claude"}]}]}}"#,
    )
    .unwrap();
    Fixture {
        root,
        fakebin,
        shims,
        settings,
    }
}

impl Fixture {
    fn run(&self, agent: &str, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        let path = format!("{}:{}", self.shims.display(), self.fakebin.display());
        let mut c = Command::new(env!("CARGO_BIN_EXE_berth"));
        c.arg("shim")
            .arg(agent)
            .arg("--")
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", &self.root)
            .env("BERTH_SHIM_DIR", &self.shims)
            .env("BERTH_CLI", env!("CARGO_BIN_EXE_berth"));
        for (k, v) in extra_env {
            c.env(k, v);
        }
        c.output().unwrap()
    }
}

fn args_of(o: &Output) -> Vec<String> {
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("ARG:").map(str::to_owned))
        .collect()
}

fn hooked(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("HOOKED:").map(str::to_owned))
        .unwrap_or_default()
}

#[test]
fn claude_gets_settings_and_marker() {
    let f = fixture("c1");
    let o = f.run("claude", &["--resume", "abc"], &[]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(
        args_of(&o),
        [
            "--settings".to_string(),
            f.settings.display().to_string(),
            "--resume".into(),
            "abc".into()
        ]
    );
    assert_eq!(hooked(&o), "1");
}

#[test]
fn codex_gets_notify_only() {
    let f = fixture("c2");
    let o = f.run("codex", &["exec-plan"], &[]);
    let a = args_of(&o);
    assert_eq!(a[0], "-c");
    assert_eq!(
        a[1],
        format!(
            "notify=[\"{}\",\"hook\",\"notify\",\"--agent\",\"codex\"]",
            env!("CARGO_BIN_EXE_berth")
        )
    );
    assert!(
        !a.iter()
            .any(|x| x.contains("--enable") || x.contains("bypass"))
    );
    assert_eq!(a.last().unwrap(), "exec-plan");
}

#[test]
fn opt_out_nested_and_subcommands_pass_through() {
    let f = fixture("c3");
    for (agent, args, env) in [
        ("claude", vec!["x"], vec![("BERTH_NO_HOOKS", "1")]),
        ("claude", vec!["x"], vec![("BERTH_AGENT_HOOKED", "1")]),
        ("claude", vec!["mcp", "list"], vec![]),
        ("codex", vec!["login"], vec![]),
    ] {
        let o = f.run(agent, &args, &env);
        assert!(o.status.success(), "{o:?}");
        assert_eq!(args_of(&o), args, "{agent} {args:?} {env:?}");
    }
}

#[test]
fn user_settings_are_merged() {
    let f = fixture("c4");
    let user = f.root.join("user.json");
    std::fs::write(
        &user,
        r#"{"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"my-stop"}]}]}}"#,
    )
    .unwrap();
    let o = f.run(
        "claude",
        &["--settings", user.to_str().unwrap(), "-p", "hi"],
        &[],
    );
    let a = args_of(&o);
    assert_eq!(a.iter().filter(|x| *x == "--settings").count(), 1, "{a:?}");
    let merged: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    assert_eq!(merged["model"], "opus");
    let stop = merged["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop[0]["hooks"][0]["command"], "my-stop");
    assert_eq!(
        stop[1]["hooks"][0]["command"],
        "berth hook Stop --agent claude"
    );
    assert_eq!(&a[2..], ["-p", "hi"]);
}

#[test]
fn missing_real_command_is_127_and_no_recursion() {
    let f = fixture("c5");
    let mut c = Command::new(env!("CARGO_BIN_EXE_berth"));
    let o = c
        .args(["shim", "claude", "--", "x"])
        .env_clear()
        .env("BERTH_LANG", "zh")
        .env("PATH", &f.shims)
        .env("BERTH_SHIM_DIR", &f.shims)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(127));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("找不到 claude"),
        "{o:?}"
    );
}

/// 跑一个命令，最多等 10 秒（防止死循环卡住测试）。
fn run_capped(mut c: Command) -> Output {
    let mut child = c
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("shim looped");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn shim_dir_unknown_does_not_loop() {
    let f = fixture("c6");
    let mut c = Command::new(f.shims.join("claude"));
    c.arg("x").env_clear().env(
        "PATH",
        format!(
            "{}:{}:/usr/bin:/bin",
            f.shims.display(),
            f.fakebin.display()
        ),
    );
    let o = run_capped(c);
    assert!(args_of(&o).contains(&"x".to_string()), "{o:?}");
    let mut c = Command::new(f.shims.join("claude"));
    c.arg("x")
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", f.shims.display()));
    let o = run_capped(c);
    assert_eq!(o.status.code(), Some(127), "{o:?}");
}

#[test]
fn codex_user_notify_is_kept() {
    let f = fixture("c7");
    let codex_home = f.root.join(".codex");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(
        codex_home.join("config.toml"),
        "model = \"o3\"\nnotify = [\"my-notify\"]\n\n[tui]\nx = 1\n",
    )
    .unwrap();
    let o = f.run("codex", &["hi"], &[]);
    assert_eq!(args_of(&o), ["hi"], "{o:?}");
    // 只有段落里的 notify 不算
    std::fs::write(codex_home.join("config.toml"), "[tui]\nnotify = true\n").unwrap();
    let o = f.run("codex", &["hi"], &[]);
    assert_eq!(args_of(&o)[0], "-c");
    // 命令行上自己给了 notify
    std::fs::remove_file(codex_home.join("config.toml")).unwrap();
    let o = f.run("codex", &["-c", "notify=[\"mine\"]", "hi"], &[]);
    assert_eq!(args_of(&o), ["-c", "notify=[\"mine\"]", "hi"]);
}
