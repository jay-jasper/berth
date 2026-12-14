use std::process::ExitCode;

const USAGE: &str = "usage:\n  berth-rec record --app NAME [--app-version V] [--out FILE] -- COMMAND [ARGS]...\n  berth-rec scan FILE\n  berth-rec replay FILE\n  berth-rec script --app NAME --out FILE --script FILE [--size CxR] [--cwd DIR] [--env K=V]... -- COMMAND [ARGS]...\n  berth-rec serve [--size CxR] [--cwd DIR] [--env K=V]... [--limit SECS] -- COMMAND [ARGS]...";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("scan") if args.len() == 2 => scan_file(&args[1]),
        Some("replay") if args.len() == 2 => replay_file(&args[1]),
        Some("script") => hosted(&args[1..], true),
        Some("serve") => hosted(&args[1..], false),
        Some("record") => record(&args[1..]),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(unix))]
fn hosted(_args: &[String], _script: bool) -> ExitCode {
    eprintln!("berth-rec: script / serve are only supported on macOS / Linux");
    ExitCode::FAILURE
}

/// `script`（按脚本录制）与 `serve`（只当终端）：term-core 当终端，程序跑在 PTY 里。
/// 程序的环境是固定的一小份（PATH、HOME = 工作目录、TERM、LANG，加 `--env`），不带调用方的其余环境：
/// 录制可重复，也不会把本机的信息带进去。
#[cfg(unix)]
fn hosted(args: &[String], script: bool) -> ExitCode {
    use berth_rec::host::{Spawn, parse_script, parse_size, record_script, serve};
    use std::ffi::OsString;
    let fail = |msg: String| {
        eprintln!("berth-rec: {msg}");
        ExitCode::FAILURE
    };
    let (mut app, mut out, mut script_file) = (None, None, None);
    let (mut size, mut cwd, mut limit) = ((80u16, 24u16), None, 600u64);
    let mut extra: Vec<(String, String)> = Vec::new();
    let mut argv: Vec<OsString> = Vec::new();
    let mut it = args.iter();
    let mut parse = || -> Result<(), String> {
        while let Some(a) = it.next() {
            if a == "--" {
                argv = it.by_ref().map(OsString::from).collect();
                break;
            }
            let v = it.next().cloned().ok_or(format!("missing value for {a}"))?;
            match a.as_str() {
                "--app" => app = Some(v),
                "--out" => out = Some(v),
                "--script" => script_file = Some(v),
                "--size" => size = parse_size(&v)?,
                "--cwd" => cwd = Some(v),
                "--limit" => limit = v.parse().map_err(|_| "--limit takes seconds".to_string())?,
                "--env" => {
                    let (k, val) = v.split_once('=').ok_or(format!("--env takes K=V: {v}"))?;
                    extra.push((k.to_string(), val.to_string()));
                }
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        Ok(())
    };
    if let Err(e) = parse() {
        eprintln!("berth-rec: {e}\n{USAGE}");
        return ExitCode::from(2);
    }
    if argv.is_empty() {
        eprintln!("berth-rec: missing command after --\n{USAGE}");
        return ExitCode::from(2);
    }
    let cwd = match cwd
        .map(std::path::PathBuf::from)
        .map_or_else(std::env::current_dir, Ok)
    {
        Ok(d) => d,
        Err(e) => return fail(format!("cwd: {e}")),
    };
    // 录制的程序拿到的是一份固定的环境：调用方的 PATH 里通常有家目录（程序一报错、一打印搜索路径就进了录制），
    // 时区会出现在日期里。`serve` 不留录制，用调用方的 PATH（要找得到 python3）。
    let path = if script {
        RECORDING_PATH.to_string()
    } else {
        std::env::var("PATH").unwrap_or_default()
    };
    let mut env: Vec<(String, String)> = vec![
        ("PATH".into(), path),
        ("HOME".into(), cwd.display().to_string()),
        ("TERM".into(), "xterm-256color".into()),
        ("LANG".into(), "en_US.UTF-8".into()),
        ("TZ".into(), "UTC".into()),
    ];
    for (k, v) in extra {
        env.retain(|(name, _)| *name != k);
        env.push((k, v));
    }
    let spawn = Spawn {
        argv,
        cwd,
        env: env
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect(),
        size,
    };
    let result = if script {
        let (Some(app), Some(out), Some(script_file)) = (app, out, script_file) else {
            eprintln!("berth-rec: script needs --app, --out and --script\n{USAGE}");
            return ExitCode::from(2);
        };
        let steps = match std::fs::read_to_string(&script_file)
            .map_err(|e| e.to_string())
            .and_then(|t| parse_script(&t))
        {
            Ok(s) => s,
            Err(e) => return fail(format!("{script_file}: {e}")),
        };
        let header = berth_rec::Header {
            app,
            version: "scripted".into(),
            cols: size.0,
            rows: size.1,
            platform: std::env::consts::OS.to_string(),
            env: berth_rec::public_env(
                env.iter()
                    .map(|(k, v)| (OsString::from(k), OsString::from(v))),
            ),
        };
        // 先录到旁边的临时文件，录成了才换上去：中途失败（程序没装、提前退出）不能把已有的录制截成半截。
        let partial = format!("{out}.partial");
        let recorded = match std::fs::File::create(&partial) {
            Ok(file) => record_script(spawn, &steps, &header, file),
            Err(e) => return fail(format!("{partial}: {e}")),
        };
        match recorded {
            Ok(code) => std::fs::rename(&partial, &out).map(|()| code),
            Err(e) => {
                let _ = std::fs::remove_file(&partial);
                Err(e)
            }
        }
    } else {
        serve(spawn, std::time::Duration::from_secs(limit))
    };
    match result {
        Ok(code) => ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1)),
        Err(e) => fail(e.to_string()),
    }
}

/// `script` 给程序的 PATH：系统目录与两个常见的安装位置，不带调用方的任何目录。
#[cfg(unix)]
const RECORDING_PATH: &str = "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin";

/// 把录制回放进 term-core，打印每个检查点的文本快照。
fn replay_file(path: &str) -> ExitCode {
    let read = std::fs::File::open(path)
        .and_then(|file| berth_rec::read_all(std::io::BufReader::new(file)));
    match read {
        Ok((head, records)) => {
            let snaps = berth_rec::replay::replay(berth_rec::replay::size_of(&head), &records);
            print!("{}", berth_rec::snapshot::to_text(&snaps));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("berth-rec: {path}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// 输出：第 1 行是 JSON 头；之后每条发现一行 `t_ms<TAB>kind<TAB>payload`；
/// 最后每种终端查询一行 `summary<TAB>名称<TAB>queries=N<TAB>replies=M`。
fn scan_file(path: &str) -> ExitCode {
    let read = std::fs::File::open(path)
        .and_then(|file| berth_rec::read_all(std::io::BufReader::new(file)));
    match read {
        Ok((head, records)) => {
            println!("{head}");
            let found = berth_rec::scan(&records);
            for f in &found {
                println!("{f}");
            }
            for s in berth_rec::summarize(&found) {
                println!(
                    "summary\t{}\tqueries={}\treplies={}",
                    s.probe.name(),
                    s.queries,
                    s.replies
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("berth-rec: {path}: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn record(_args: &[String]) -> ExitCode {
    eprintln!("berth-rec: record is only supported on macOS / Linux in P0a");
    ExitCode::FAILURE
}

/// 退出码：子进程正常结束时是子进程的退出码；被 SIGINT / SIGTERM / SIGHUP 终止时是 128 + 信号编号；
/// 参数错误是 2；其他错误（stdin 不是终端、文件建不了、命令起不来）是 1。
#[cfg(unix)]
fn record(args: &[String]) -> ExitCode {
    use std::io::Write;
    let opts = match unix::parse(args) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("berth-rec: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match unix::record(opts) {
        Ok((path, code)) => {
            // 终端可能已经不在了（SIGHUP），写不出去也不能 panic。
            let _ = writeln!(std::io::stderr(), "berth-rec: saved {path}");
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Err(e) => {
            eprintln!("berth-rec: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
mod unix {
    use berth_pty::pty::Pty;
    use berth_pty::spawn::SpawnSpec;
    use berth_rec::{DIR_INPUT, DIR_OUTPUT, DIR_RESIZE, Header, RecWriter, public_env};
    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// 主循环检查信号与窗口尺寸的间隔。
    const TICK: Duration = Duration::from_millis(100);
    /// 收到终止信号后，子进程组从 SIGHUP 到 SIGKILL 的宽限时间。
    const GRACE: Duration = Duration::from_millis(500);
    const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

    /// 进入 raw 模式前的终端设置；信号路径、panic hook 与正常退出都从这里恢复。
    static ORIGINAL: OnceLock<Termios> = OnceLock::new();
    /// 待处理的终止信号编号，0 表示没有。
    static PENDING: AtomicI32 = AtomicI32::new(0);

    fn restore_tty() {
        if let Some(original) = ORIGINAL.get() {
            let _ = tcsetattr(io::stdin(), OptionalActions::Now, original);
        }
    }

    struct RawGuard;

    impl Drop for RawGuard {
        fn drop(&mut self) {
            restore_tty();
        }
    }

    extern "C" fn on_signal(sig: libc::c_int) {
        PENDING.store(sig, Ordering::Relaxed);
    }

    fn set_signal_handlers(handler: libc::sighandler_t) -> io::Result<()> {
        for sig in SIGNALS {
            // SAFETY: sigaction 结构体清零后逐字段填写；handler 是 SIG_DFL 或 on_signal，
            // 后者只写一个原子变量，async-signal-safe。SA_RESTART 让被打断的 read / write 自动重启。
            let rc = unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut())
            };
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    type SharedWriter = Arc<Mutex<RecWriter<File>>>;

    fn lock(writer: &SharedWriter) -> MutexGuard<'_, RecWriter<File>> {
        writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub struct Opts {
        app: String,
        version: String,
        out: Option<String>,
        argv: Vec<OsString>,
    }

    pub fn parse(args: &[String]) -> Result<Opts, String> {
        let (mut app, mut version, mut out) = (None, "unknown".to_string(), None);
        let mut it = args.iter();
        let mut argv: Vec<OsString> = Vec::new();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--app" => app = it.next().cloned(),
                "--app-version" => version = it.next().cloned().unwrap_or(version),
                "--out" => out = it.next().cloned(),
                "--" => {
                    argv = it.by_ref().map(OsString::from).collect();
                    break;
                }
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        let app = app.ok_or("missing --app")?;
        if argv.is_empty() {
            return Err("missing command after --".into());
        }
        Ok(Opts {
            app,
            version,
            out,
            argv,
        })
    }

    /// 返回录制文件路径与本进程应使用的退出码。
    pub fn record(opts: Opts) -> io::Result<(String, i32)> {
        // 先确认 stdin 是终端，再建文件、起子进程。
        let original = tcgetattr(io::stdin()).map_err(|_| {
            io::Error::other("stdin is not a terminal; run berth-rec from an interactive terminal")
        })?;
        let size = tcgetwinsize(io::stdin())?;
        let (cols, rows) = (size.ws_col.max(1), size.ws_row.max(1));
        let cwd = std::env::current_dir()?;
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = opts
            .out
            .unwrap_or_else(|| format!("{}-{secs}.berthrec.local", opts.app));
        let header = Header {
            app: opts.app,
            version: opts.version,
            cols,
            rows,
            platform: std::env::consts::OS.to_string(),
            env: public_env(std::env::vars_os()),
        };
        // 处理函数在 exec 时自动复位，子进程不受影响；信号在主循环的下一拍处理。
        set_signal_handlers(on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t)?;
        // 不套 BufWriter：头和每条记录各是一次 write(2)，进程随时被杀文件都完整。
        let writer: SharedWriter =
            Arc::new(Mutex::new(RecWriter::new(File::create(&path)?, &header)?));

        // SpawnSpec.env 是子进程的完整环境：原样传入当前环境，子进程看到的 TERM 等与外层终端一致。
        let command = opts.argv[0].clone();
        let spawned = Pty::spawn(&SpawnSpec {
            argv: opts.argv,
            cwd,
            env: std::env::vars_os().collect(),
            cols,
            rows,
        });
        let pty = match spawned {
            Ok(pty) => pty,
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(io::Error::new(
                    e.kind(),
                    format!("cannot run {command:?}: {e}"),
                ));
            }
        };
        let mut from_pty = pty.reader()?;
        let mut to_pty = pty.writer()?;

        // 任何线程 panic：先恢复终端，再打印 panic 信息并退出（已写入的记录都在盘上）。
        let _ = ORIGINAL.set(original.clone());
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_tty();
            default_hook(info);
            std::process::exit(101);
        }));
        let mut raw = original;
        raw.make_raw();
        tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
        let _guard = RawGuard;

        {
            let writer = writer.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let mut stdin = io::stdin();
                loop {
                    match stdin.read(&mut buf) {
                        Ok(n) if n > 0 => {
                            if to_pty.write_all(&buf[..n]).is_err() {
                                return;
                            }
                            let _ = lock(&writer).record(DIR_INPUT, &buf[..n]);
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        // raw 模式下读到 EOF 或出错说明终端没了：按 SIGHUP 处理。
                        _ => {
                            let _ = PENDING.compare_exchange(
                                0,
                                libc::SIGHUP,
                                Ordering::Relaxed,
                                Ordering::Relaxed,
                            );
                            return;
                        }
                    }
                }
            });
        }

        let (done_tx, done_rx) = mpsc::channel::<io::Result<()>>();
        {
            let writer = writer.clone();
            thread::spawn(move || {
                let mut stdout = io::stdout();
                let mut buf = [0u8; 16 * 1024];
                let result = loop {
                    match from_pty.read(&mut buf) {
                        Ok(n) if n > 0 => {
                            // 终端写不进去（窗口已关）不影响录制。
                            let _ = stdout.write_all(&buf[..n]).and_then(|()| stdout.flush());
                            if let Err(e) = lock(&writer).record(DIR_OUTPUT, &buf[..n]) {
                                break Err(e);
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        // EOF，或 Linux 上从设备全部关闭后的 EIO。
                        _ => break Ok(()),
                    }
                };
                let _ = done_tx.send(result);
            });
        }

        let mut last = (cols, rows);
        let result = loop {
            match done_rx.recv_timeout(TICK) {
                Ok(result) => break result,
                Err(RecvTimeoutError::Disconnected) => break Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let sig = PENDING.load(Ordering::Relaxed);
            if sig != 0 {
                // 先恢复终端；到这一刻为止的记录已经在文件里。再结束子进程组。
                restore_tty();
                let _ = pty.kill_tree(GRACE);
                return Ok((path, 128 + sig));
            }
            if let Ok(ws) = tcgetwinsize(io::stdin()) {
                let now = (ws.ws_col.max(1), ws.ws_row.max(1));
                if now != last {
                    last = now;
                    let _ = pty.resize(now.0, now.1);
                    let bytes = [now.0.to_le_bytes(), now.1.to_le_bytes()].concat();
                    let _ = lock(&writer).record(DIR_RESIZE, &bytes);
                }
            }
        };
        // 输出已到 EOF：恢复终端并交还信号的默认处理，再等子进程退出码。
        restore_tty();
        set_signal_handlers(libc::SIG_DFL)?;
        result?;
        let code = pty.wait()?;
        Ok((path, code))
    }
}
