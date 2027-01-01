//! 让 agent 写一条 shell 命令（输入框里 `#` 开头、⌘↩、Agent 模式）。daemon 调用它：本机、远程窗口一样，
//! 用的是 pane 所在那台机器上装的 agent，写出来的命令照的也是那台机器。

use berth_i18n::tr;

/// 让 agent 写一条命令：配置里的（那句话接在最后），没配就找装着的 claude（`-p`）、codex（`exec`）、gemini（`-p`）。
/// 回来的去掉代码块的围栏，取第一行非空的。
pub fn write_command_with_agent(
    configured: &[String],
    ask: &str,
    cwd: &str,
) -> Result<String, String> {
    if ask.trim().is_empty() {
        return Err(tr!("# 后面写一句你想做什么").into());
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".into());
    let os = std::env::consts::OS;
    let prompt = format!(
        "Write one shell command for {shell} on {os} that does this: {ask}\nCurrent directory: {cwd}\nReply with only the command, on one line, no explanation, no code fences."
    );
    // Windows 上可执行文件带 .exe / .cmd。
    let on_path = |name: &str| {
        let names = [
            name.to_string(),
            format!("{name}.exe"),
            format!("{name}.cmd"),
        ];
        std::env::var_os("PATH").is_some_and(|p| {
            std::env::split_paths(&p).any(|d| names.iter().any(|n| d.join(n).is_file()))
        })
    };
    let mut argv: Vec<String> = match configured {
        [] => {
            if on_path("claude") {
                vec!["claude".into(), "-p".into()]
            } else if on_path("codex") {
                vec!["codex".into(), "exec".into()]
            } else if on_path("gemini") {
                vec!["gemini".into(), "-p".into()]
            } else {
                return Err(tr!("没找到 claude、codex、gemini：在设置的 Agent 页写一个").into());
            }
        }
        c => c.to_vec(),
    };
    argv.push(prompt);
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // 不在 pane 的目录里跑：那里的 agent 配置、hook（没经过信任确认的仓库）会被带起来；目录只写在问题里。
    cmd.current_dir(std::env::temp_dir());
    let mut child = cmd
        .spawn()
        .map_err(|e| tr!("起不了 {cmd}：{e}", cmd = argv[0], e = e))?;
    // 两个管道各开一个线程读（输出多了也不会卡住子进程）。
    fn drain<R: std::io::Read + Send + 'static>(p: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    }
    let out_t = drain(child.stdout.take());
    let err_t = drain(child.stderr.take());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tr!("agent 60 秒没回答").into());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = std::process::Output {
        status,
        stdout: out_t.join().unwrap_or_default(),
        stderr: err_t.join().unwrap_or_default(),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .map(|l| l.trim_matches('`').to_string());
    match line {
        Some(l) if out.status.success() => Ok(l),
        _ => {
            let err = String::from_utf8_lossy(&out.stderr);
            let why = err.lines().last().unwrap_or("").trim();
            Err(tr!("agent 没写出命令：{why}", why = why))
        }
    }
}

#[cfg(all(test, unix))]
mod agent_command_tests {
    /// 配置的 agent：那句话接在最后；回来的去掉代码块围栏、取第一行；失败的说出来。
    #[test]
    fn the_agent_writes_one_line() {
        let fake = |script: &str| vec!["sh".to_string(), "-c".into(), script.into()];
        let got =
            super::write_command_with_agent(&fake("printf '```\\nls -la\\n```\\n'"), "list", "/");
        assert_eq!(got.as_deref(), Ok("ls -la"));
        assert!(super::write_command_with_agent(&fake("echo boom >&2; exit 3"), "x", "/").is_err());
        assert!(super::write_command_with_agent(&fake("echo hi"), "  ", "/").is_err());
    }
}
