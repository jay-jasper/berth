use berth_pty::client::{
    HolderEvent, HolderInfo, HolderInput, PtyHolder, SpawnedHolder, spawn_holder_with,
};
use berth_pty::holder::HolderOptions;
use berth_pty::protocol::{
    Frame, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, RESUME_LIVE, RESUME_OLDEST,
    error_code, read_frame, write_frame,
};
use berth_pty::socket::{default_socket, to_name};
use berth_pty::spawn::SpawnSpec;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Stream};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

// 用算出来的 6 位数当标记：它不会出现在命令的回显里，也不会出现在 shell 的启动横幅里。
#[cfg(unix)]
const FIRST: (&[u8], &str) = (b"echo $((123456+111111))\r", "234567");
#[cfg(windows)]
const FIRST: (&[u8], &str) = (b"set /a 123456+111111\r", "234567");

#[cfg(unix)]
const SECOND: (&[u8], &str) = (b"echo $((222222+123456))\r", "345678");
#[cfg(windows)]
const SECOND: (&[u8], &str) = (b"set /a 222222+123456\r", "345678");

/// 等大约一秒再输出标记的命令（在交互式 shell 里输入）。
#[cfg(unix)]
const DELAYED: (&[u8], &str) = (b"sleep 1; echo $((333333+123456))\r", "456789");
#[cfg(windows)]
const DELAYED: (&[u8], &str) = (
    b"ping -n 2 127.0.0.1 >nul & set /a 333333+123456\r",
    "456789",
);

fn holder_exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_berth-pty"))
}

/// 每个测试一个不重复的套接字 id（进程号 + 序号）。
fn unique_socket(tag: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    default_socket(&format!("t{}-{n}-{tag}", std::process::id())).unwrap()
}

fn spec(argv: &[&str]) -> SpawnSpec {
    SpawnSpec {
        argv: argv.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env: SpawnSpec::current_env(),
        cols: 80,
        rows: 24,
    }
}

/// 交互式 shell。
fn shell() -> SpawnSpec {
    if cfg!(windows) {
        spec(&["cmd.exe"])
    } else {
        spec(&["/bin/sh"])
    }
}

/// 非交互地运行一段脚本。
fn script(text: &str) -> SpawnSpec {
    if cfg!(windows) {
        spec(&["cmd.exe", "/c", text])
    } else {
        spec(&["/bin/sh", "-c", text])
    }
}

fn kill_pid(pid: u32) {
    #[cfg(unix)]
    if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output();
}

/// 测试结束（包括断言失败）时强杀持有进程，并删掉它来不及删除的套接字文件。
struct TestHolder {
    socket: String,
    pid: u32,
    child: Option<Child>,
}

impl TestHolder {
    fn start(spec: &SpawnSpec, tag: &str) -> TestHolder {
        TestHolder::start_with(spec, tag, &HolderOptions::default())
    }

    fn start_with(spec: &SpawnSpec, tag: &str, options: &HolderOptions) -> TestHolder {
        let socket = unique_socket(tag);
        let SpawnedHolder { child, .. } =
            spawn_holder_with(holder_exe(), spec, &socket, options).unwrap();
        TestHolder {
            socket,
            pid: child.id(),
            child: Some(child),
        }
    }

    /// 持有进程是由别的进程启动的：只知道它的 pid。
    fn adopt(socket: String, pid: u32) -> TestHolder {
        TestHolder {
            socket,
            pid,
            child: None,
        }
    }

    fn attach(&self, resume_from: u64) -> Session {
        Session::new(PtyHolder::connect(&self.socket, resume_from).unwrap())
    }

    /// 等持有进程自己退出。
    fn wait_gone(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let child = self
            .child
            .as_mut()
            .expect("holder was not started by this test");
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn socket_file_exists(&self) -> bool {
        cfg!(unix) && Path::new(&self.socket).exists()
    }
}

impl Drop for TestHolder {
    fn drop(&mut self) {
        match self.child.as_mut() {
            Some(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            None => kill_pid(self.pid),
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// 一条连接：后台线程收事件，测试线程按需等待。
struct Session {
    info: HolderInfo,
    input: HolderInput,
    events: Receiver<HolderEvent>,
    /// 收到的输出字节（按到达顺序拼接）。
    bytes: Vec<u8>,
    /// 第一个 Output 事件的偏移。
    first_offset: Option<u64>,
    /// 最后一个 Output 事件结尾之后的偏移。
    next_offset: u64,
    /// 偏移不连续的次数。
    gaps: u32,
    /// 等输出时顺带收到的其他事件。
    others: VecDeque<HolderEvent>,
}

impl Session {
    fn new(client: PtyHolder) -> Session {
        let info = client.info();
        let (mut output, input) = client.split();
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(event) = output.recv() {
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        Session {
            info,
            input,
            events,
            bytes: Vec::new(),
            first_offset: None,
            next_offset: 0,
            gaps: 0,
            others: VecDeque::new(),
        }
    }

    /// 收一个事件：Output 记入 `bytes`，其他事件放进 `others`。超时或连接结束返回 false。
    fn step(&mut self, deadline: Instant) -> bool {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        match self.events.recv_timeout(left) {
            Ok(HolderEvent::Output { offset, bytes }) => {
                if self.first_offset.is_none() {
                    self.first_offset = Some(offset);
                } else if offset != self.next_offset {
                    self.gaps += 1;
                }
                self.next_offset = offset + bytes.len() as u64;
                self.bytes.extend(bytes);
                true
            }
            Ok(other) => {
                self.others.push_back(other);
                true
            }
            Err(_) => false,
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    /// 等输出里出现 `needle`。
    fn wait_for(&mut self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let needle = needle.as_bytes();
        let mut from = 0;
        loop {
            if self.bytes[from..]
                .windows(needle.len())
                .any(|w| w == needle)
            {
                return true;
            }
            from = self.bytes.len().saturating_sub(needle.len());
            if !self.step(deadline) {
                return false;
            }
        }
    }

    /// 等下一个不是 Output 的事件。
    fn wait_event(&mut self, timeout: Duration) -> Option<HolderEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(event) = self.others.pop_front() {
                return Some(event);
            }
            if !self.step(deadline) {
                return None;
            }
        }
    }

    fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
        match self.wait_event(timeout) {
            Some(HolderEvent::Exited(code)) => Some(code),
            _ => None,
        }
    }

    fn run(&mut self, command: (&[u8], &str)) {
        self.input.send_input(command.0).unwrap();
        assert!(
            self.wait_for(command.1, WAIT),
            "no {:?} in {:?}",
            command.1,
            self.text()
        );
    }
}

#[test]
fn shell_survives_client_disconnect_and_reconnect() {
    let mut holder = TestHolder::start(&shell(), "survive");
    {
        let mut session = holder.attach(RESUME_OLDEST);
        assert!(session.info.root_pid > 0);
        assert_eq!((session.info.cols, session.info.rows), (80, 24));
        assert_eq!(session.info.exited, None);
        session.run(FIRST);
    }
    {
        let mut session = holder.attach(RESUME_LIVE);
        session.input.resize(100, 30).unwrap();
        session.run(SECOND);
        session.input.send_input(b"exit\r").unwrap();
        assert_eq!(session.wait_exit(WAIT), Some(0));
    }
    assert!(
        holder.wait_gone(WAIT),
        "holder did not exit after delivering the exit code"
    );
    assert!(
        !holder.socket_file_exists(),
        "holder left its socket file behind"
    );
}

#[test]
fn resize_is_reported_to_the_next_client() {
    let holder = TestHolder::start(&shell(), "size");
    {
        let mut session = holder.attach(RESUME_LIVE);
        session.input.resize(132, 43).unwrap();
        session.run(FIRST);
    }
    let session = holder.attach(RESUME_LIVE);
    assert_eq!((session.info.cols, session.info.rows), (132, 43));
}

#[test]
fn output_produced_before_the_first_attach_is_delivered() {
    let text = if cfg!(windows) {
        "echo early-marker-771 & ping -n 30 127.0.0.1 >nul"
    } else {
        "echo early-marker-771; sleep 30"
    };
    let holder = TestHolder::start(&script(text), "early");
    // 故意晚一点再连：输出早就产生了。
    thread::sleep(Duration::from_millis(500));
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.info.history_end > 0, "{:?}", session.info);
    assert!(
        session.wait_for("early-marker-771", WAIT),
        "{:?}",
        session.text()
    );
    assert_eq!(session.first_offset, Some(0));
}

#[test]
fn reconnect_replays_exactly_the_missing_bytes() {
    let holder = TestHolder::start(&shell(), "resume");
    let (seen, resume_at) = {
        let mut session = holder.attach(RESUME_OLDEST);
        session.run(FIRST);
        assert_eq!(session.gaps, 0);
        // 这条命令大约一秒后才输出，那时已经没有客户端了。
        session.input.send_input(DELAYED.0).unwrap();
        (session.bytes.clone(), session.next_offset)
    };
    thread::sleep(Duration::from_millis(1500));

    // 从上次收到的位置继续：第一帧正好接上，标记在重放的字节里。
    let mut session = holder.attach(resume_at);
    assert!(
        session.info.history_end > resume_at,
        "{:?} vs {resume_at}",
        session.info
    );
    assert!(session.wait_for(DELAYED.1, WAIT), "{:?}", session.text());
    assert_eq!(session.first_offset, Some(resume_at));
    assert_eq!(session.gaps, 0);
    let missed = session.bytes.clone();
    drop(session);

    // 从头重放：先是上次看到过的字节，紧接着是错过的字节。
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for(DELAYED.1, WAIT), "{:?}", session.text());
    assert_eq!(session.first_offset, Some(0));
    assert!(session.bytes.len() > seen.len());
    let mut expected = seen;
    expected.extend(missed);
    let common = expected.len().min(session.bytes.len());
    assert!(
        session.bytes[..common] == expected[..common],
        "replay differs from what was seen live"
    );

    // 只要新输出：历史一个字节都不重放。
    let mut session = holder.attach(RESUME_LIVE);
    let boundary = session.info.history_end;
    session.run(SECOND);
    assert_eq!(session.first_offset, Some(boundary));
    assert!(!session.text().contains(FIRST.1), "{:?}", session.text());
}

/// 不是独立的测试：`client_process_death_does_not_kill_the_shell` 把本测试程序再运行一遍并只跑这个
/// 函数，让它充当「启动了持有进程、随后被强杀的客户端进程」。平时直接返回。
#[test]
fn helper_client_process() {
    let Ok(socket) = std::env::var("BERTH_TEST_HELPER_SOCKET") else {
        return;
    };
    let spawned =
        spawn_holder_with(holder_exe(), &shell(), &socket, &HolderOptions::default()).unwrap();
    let mut session = Session::new(PtyHolder::connect(&socket, RESUME_OLDEST).unwrap());
    session.run(FIRST);
    println!("helper-ready holder_pid={}", spawned.pid());
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

#[test]
fn client_process_death_does_not_kill_the_shell() {
    let socket = unique_socket("death");
    let mut helper = Command::new(std::env::current_exe().unwrap())
        .args([
            "helper_client_process",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("BERTH_TEST_HELPER_SOCKET", &socket)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // 等客户端进程报告它已经连上并跑完了第一条命令。
    let mut lines = BufReader::new(helper.stdout.take().unwrap()).lines();
    let holder_pid = lines.find_map(|line| {
        let line = line.ok()?;
        line.split("helper-ready holder_pid=")
            .nth(1)?
            .trim()
            .parse::<u32>()
            .ok()
    });
    // 强杀客户端进程（Unix：SIGKILL；Windows：TerminateProcess）。
    helper.kill().unwrap();
    helper.wait().unwrap();
    let holder = TestHolder::adopt(
        socket,
        holder_pid.expect("the client process never became ready"),
    );

    let mut session = holder.attach(RESUME_OLDEST);
    assert_eq!(session.info.exited, None);
    assert!(
        session.wait_for(FIRST.1, WAIT),
        "history lost: {:?}",
        session.text()
    );
    session.run(SECOND);
    session.input.send_input(b"exit\r").unwrap();
    assert_eq!(session.wait_exit(WAIT), Some(0));
}

#[test]
fn newer_client_takes_over_and_the_old_one_is_told() {
    let holder = TestHolder::start(&shell(), "takeover");
    let mut old = holder.attach(RESUME_LIVE);
    old.run(FIRST);
    let mut new = holder.attach(RESUME_LIVE);
    assert_eq!(old.wait_event(WAIT), Some(HolderEvent::Detached));
    new.run(SECOND);
    // 被取代的客户端再发输入也不会被执行。
    let _ = old.input.send_input(b"exit\r");
    new.run(FIRST);
}

#[test]
fn exit_code_and_output_wait_for_a_late_client() {
    let text = if cfg!(windows) {
        "echo last-words-642 & exit 7"
    } else {
        "echo last-words-642; exit 7"
    };
    let mut holder = TestHolder::start(&script(text), "late");
    // 根进程早就退出了，持有进程还留着输出和退出码。
    thread::sleep(Duration::from_millis(1000));
    let mut session = holder.attach(RESUME_OLDEST);
    assert_eq!(session.info.exited, Some(7));
    assert_eq!(session.wait_exit(WAIT), Some(7));
    assert!(
        session.text().contains("last-words-642"),
        "{:?}",
        session.text()
    );
    assert!(
        holder.wait_gone(WAIT),
        "holder did not exit after delivering the exit code"
    );
    assert!(
        !holder.socket_file_exists(),
        "holder left its socket file behind"
    );
}

#[test]
fn holder_exits_when_nobody_collects_the_exit_code() {
    let options = HolderOptions {
        exit_linger: Duration::from_millis(300),
        ..HolderOptions::default()
    };
    let mut holder = TestHolder::start_with(&script("exit 3"), "linger", &options);
    assert!(holder.wait_gone(WAIT), "holder lingered past exit_linger");
    assert!(
        !holder.socket_file_exists(),
        "holder left its socket file behind"
    );
}

#[test]
fn spawn_failure_reports_the_real_reason() {
    let options = HolderOptions::default();

    let socket = unique_socket("badcmd");
    let bad_command = spec(&["/nonexistent-dir/berth-no-such-program"]);
    let err = spawn_holder_with(holder_exe(), &bad_command, &socket, &options)
        .err()
        .expect("spawn succeeded");
    assert!(err.to_string().contains("berth-no-such-program"), "{err}");
    assert!(
        !cfg!(unix) || !Path::new(&socket).exists(),
        "socket file left behind"
    );

    let socket = unique_socket("badcwd");
    let mut bad_cwd = shell();
    bad_cwd.cwd = std::env::temp_dir().join("berth-no-such-dir-931");
    let err = spawn_holder_with(holder_exe(), &bad_cwd, &socket, &options)
        .err()
        .expect("spawn succeeded");
    assert!(err.to_string().contains("berth-no-such-dir-931"), "{err}");
    assert!(
        !cfg!(unix) || !Path::new(&socket).exists(),
        "socket file left behind"
    );
}

#[test]
fn second_holder_on_a_live_socket_is_refused() {
    let holder = TestHolder::start(&shell(), "live");
    let err = spawn_holder_with(
        holder_exe(),
        &shell(),
        &holder.socket,
        &HolderOptions::default(),
    )
    .err()
    .expect("a second holder started on the same socket");
    assert!(err.to_string().contains("berth-pty:"), "{err}");
    assert!(
        !cfg!(unix) || err.to_string().contains("already listening"),
        "{err}"
    );
    // 第一个持有进程不受影响。
    let mut session = holder.attach(RESUME_LIVE);
    session.run(FIRST);
}

#[cfg(unix)]
#[test]
fn stale_socket_file_is_reclaimed_but_other_files_are_not_touched() {
    // 监听后直接丢弃 std 的 UnixListener：套接字文件留在原地，没有进程监听。
    let socket = unique_socket("stale");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(Path::new(&socket).exists());
    let SpawnedHolder { child, .. } =
        spawn_holder_with(holder_exe(), &shell(), &socket, &HolderOptions::default()).unwrap();
    let holder = TestHolder {
        socket,
        pid: child.id(),
        child: Some(child),
    };
    holder.attach(RESUME_LIVE).run(FIRST);

    // 路径上是普通文件：拒绝启动，文件原样保留。
    let path = unique_socket("file");
    std::fs::write(&path, "precious").unwrap();
    let err = spawn_holder_with(holder_exe(), &shell(), &path, &HolderOptions::default())
        .err()
        .expect("started");
    assert!(err.to_string().contains("not a socket"), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "precious");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn holder_arguments_roundtrip() {
    use berth_pty::holder::parse_args;
    let custom = HolderOptions {
        ring_bytes: 123_456,
        stall_timeout: Duration::from_millis(1500),
        exit_linger: Duration::from_millis(250),
    };
    let mut args: Vec<OsString> = vec!["--socket".into(), "the-socket".into()];
    assert_eq!(
        parse_args(args.clone()).unwrap(),
        ("the-socket".to_string(), HolderOptions::default())
    );
    assert!(HolderOptions::default().to_args().is_empty());
    args.extend(custom.to_args());
    assert_eq!(
        parse_args(args).unwrap(),
        ("the-socket".to_string(), custom)
    );
    assert!(parse_args(Vec::new()).unwrap_err().contains("--socket"));
    assert!(
        parse_args(vec!["--cwd".into(), "/".into()])
            .unwrap_err()
            .contains("unknown argument")
    );
    assert!(
        parse_args(vec!["--socket".into()])
            .unwrap_err()
            .contains("missing value")
    );
}

/// 直接用协议帧与持有进程对话的连接。
fn raw_connect(socket: &str) -> Stream {
    Stream::connect(to_name(socket).unwrap()).unwrap()
}

#[test]
fn holder_refuses_versions_it_does_not_speak() {
    let holder = TestHolder::start(&shell(), "version");
    let stream = raw_connect(&holder.socket);
    let hello = Frame::ClientHello {
        min_version: PROTOCOL_VERSION + 1,
        max_version: PROTOCOL_VERSION + 9,
        resume_from: 0,
    };
    write_frame(&mut &stream, &hello).unwrap();
    assert_eq!(
        read_frame(&mut &stream).unwrap(),
        Frame::Refused {
            min_version: MIN_PROTOCOL_VERSION,
            max_version: PROTOCOL_VERSION
        }
    );
    assert!(
        read_frame(&mut &stream).is_err(),
        "connection stayed open after Refused"
    );

    // 第一帧不是 ClientHello：报错后关闭。
    let stream = raw_connect(&holder.socket);
    write_frame(&mut &stream, &Frame::Input(b"exit\r".to_vec())).unwrap();
    assert!(matches!(
        read_frame(&mut &stream).unwrap(),
        Frame::Error { code, .. } if code == error_code::HANDSHAKE
    ));

    // 这些失败的连接都不影响正常的客户端。
    holder.attach(RESUME_LIVE).run(FIRST);
}

#[test]
fn silent_connection_does_not_block_other_clients() {
    let holder = TestHolder::start(&shell(), "silent");
    // 连上之后什么都不发，也不关闭。
    let silent = raw_connect(&holder.socket);
    let mut session = holder.attach(RESUME_LIVE);
    session.run(FIRST);
    // 没握手的连接取代不了任何人。
    let _second_silent = raw_connect(&holder.socket);
    session.run(SECOND);
    drop(silent);
}

#[test]
fn client_maps_refusal_to_a_version_error() {
    // 一个只会拒绝的假持有进程。
    let socket = unique_socket("refuse");
    let listener = ListenerOptions::new()
        .name(to_name(&socket).unwrap())
        .create_sync()
        .unwrap();
    let server = thread::spawn(move || {
        let stream = listener.accept().unwrap();
        assert!(matches!(
            read_frame(&mut &stream).unwrap(),
            Frame::ClientHello { .. }
        ));
        write_frame(
            &mut &stream,
            &Frame::Refused {
                min_version: 5,
                max_version: 6,
            },
        )
        .unwrap();
    });
    let started = Instant::now();
    let result = PtyHolder::connect_with_retry(&socket, RESUME_OLDEST, WAIT);
    assert!(
        matches!(result, Err(ProtocolError::Version { min: 5, max: 6 })),
        "{:?}",
        result.err()
    );
    assert!(
        started.elapsed() < WAIT / 2,
        "a version mismatch must not be retried"
    );
    server.join().unwrap();
}

#[test]
fn unknown_frames_are_skipped_by_both_sides() {
    let holder = TestHolder::start(&shell(), "unknown");
    let stream = raw_connect(&holder.socket);
    let hello = Frame::ClientHello {
        min_version: MIN_PROTOCOL_VERSION,
        max_version: PROTOCOL_VERSION,
        resume_from: RESUME_LIVE,
    };
    write_frame(&mut &stream, &hello).unwrap();
    assert!(matches!(
        read_frame(&mut &stream).unwrap(),
        Frame::Hello { .. }
    ));
    // 持有进程跳过它不认识的帧，后面的输入照常执行。
    write_frame(&mut &stream, &Frame::Unknown(0x7e)).unwrap();
    write_frame(&mut &stream, &Frame::Input(FIRST.0.to_vec())).unwrap();
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(FIRST.1) {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            String::from_utf8_lossy(&seen)
        );
        if let Frame::Output { bytes, .. } = read_frame(&mut &stream).unwrap() {
            seen.extend(bytes);
        }
    }

    // 客户端跳过它不认识的帧：假持有进程在 Hello 前后各塞一个。
    let socket = unique_socket("fake");
    let listener = ListenerOptions::new()
        .name(to_name(&socket).unwrap())
        .create_sync()
        .unwrap();
    let server = thread::spawn(move || {
        let stream = listener.accept().unwrap();
        read_frame(&mut &stream).unwrap();
        let hello = Frame::Hello {
            version: PROTOCOL_VERSION,
            root_pid: 1,
            cols: 80,
            rows: 24,
            output_start: 0,
            output_end: 0,
            exited: None,
        };
        for frame in [
            Frame::Unknown(0xf1),
            hello,
            Frame::Unknown(0xf2),
            Frame::Exited { code: 9 },
        ] {
            write_frame(&mut &stream, &frame).unwrap();
        }
    });
    let mut session = Session::new(PtyHolder::connect(&socket, RESUME_OLDEST).unwrap());
    assert_eq!(session.wait_exit(WAIT), Some(9));
    server.join().unwrap();
}

/// 把终端切到 raw 模式、从不读取输入的程序：窗口大小变化时打印新的大小。
#[cfg(unix)]
const DEAF: &str =
    "stty raw -echo; trap 'stty size' WINCH; echo armed; while :; do sleep 0.2; done";

#[cfg(unix)]
#[test]
fn input_to_a_program_that_never_reads_does_not_block_resize_or_kill() {
    let holder = TestHolder::start(&script(DEAF), "deaf");
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    // 远超 PTY 输入缓冲的输入：持有进程只有 PTY 写线程会被卡住。
    session.input.send_input(&vec![b'x'; 300_000]).unwrap();
    session.input.resize(100, 30).unwrap();
    assert!(
        session.wait_for("30 100", WAIT),
        "resize was not applied: {:?}",
        session.text()
    );
    session.input.kill_tree(Duration::from_millis(200)).unwrap();
    assert!(session.wait_exit(WAIT).is_some(), "kill was not applied");
}

#[cfg(unix)]
#[test]
fn input_overflow_is_reported_and_the_program_survives() {
    let holder = TestHolder::start(&script(DEAF), "overflow");
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    // 程序不读输入，输入在持有进程里积压，超过上限后这个客户端被断开。
    let _ = session.input.send_input(&vec![
        b'x';
        berth_pty::holder::INPUT_QUEUE_BYTES + (1 << 20)
    ]);
    match session.wait_event(WAIT) {
        Some(HolderEvent::Error { code, .. }) => assert_eq!(code, error_code::INPUT_OVERFLOW),
        other => panic!("expected an input overflow error, got {other:?}"),
    }
    // 程序还活着，新的客户端照常工作。
    let mut session = holder.attach(RESUME_LIVE);
    assert_eq!(session.info.exited, None);
    session.input.resize(100, 30).unwrap();
    assert!(session.wait_for("30 100", WAIT), "{:?}", session.text());
}

#[cfg(unix)]
#[test]
fn large_input_arrives_intact() {
    const LEN: usize = 1_500_000;
    let file = std::env::temp_dir().join(format!("berth-large-input-{}", std::process::id()));
    let text = format!(
        "stty raw -echo; echo armed; head -c {LEN} > '{}'; echo stored-$((600000+54321))",
        file.display()
    );
    let holder = TestHolder::start(&script(&text), "large");
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    let payload: Vec<u8> = (0..LEN)
        .map(|i| b"0123456789abcdefghijklmnopqrstuvwxyz"[i % 36])
        .collect();
    session.input.send_input(&payload).unwrap();
    let stored = session.wait_for("stored-654321", Duration::from_secs(120));
    let received = std::fs::read(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    assert!(
        stored,
        "the program never received all the input ({} of {LEN} bytes)",
        received.len()
    );
    assert!(
        received == payload,
        "input was altered on the way ({} of {LEN} bytes)",
        received.len()
    );
}

#[cfg(unix)]
#[test]
fn attached_client_receives_large_output_without_gaps() {
    // 环形缓冲只有 64 KiB，输出约 2.3 MB：客户端在正常接收时，持有进程宁可让程序等，也不覆盖没发出去的字节。
    let options = HolderOptions {
        ring_bytes: 64 * 1024,
        ..HolderOptions::default()
    };
    let holder = TestHolder::start_with(
        &script("seq 1 300000; echo end-$((500000+66666))"),
        "nogap",
        &options,
    );
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(
        session.wait_for("end-566666", Duration::from_secs(120)),
        "output never completed"
    );
    assert_eq!(session.first_offset, Some(0));
    assert_eq!(session.gaps, 0);
    let text = session.text();
    let numbers: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(numbers.len(), 300_001);
    assert!(
        numbers
            .iter()
            .take(300_000)
            .enumerate()
            .all(|(i, n)| n.parse() == Ok(i + 1)),
        "lines are missing"
    );
}

#[cfg(unix)]
#[test]
fn stalled_client_is_detached_and_the_program_keeps_running() {
    let options = HolderOptions {
        ring_bytes: 64 * 1024,
        stall_timeout: Duration::from_millis(1000),
        ..HolderOptions::default()
    };
    let holder = TestHolder::start_with(&shell(), "stall", &options);
    // 第一个客户端连上后一直不读。
    let stuck = PtyHolder::connect(&holder.socket, RESUME_LIVE).unwrap();
    let (mut stuck_output, mut stuck_input) = stuck.split();
    // 输出（约 1.49 MB）远大于环形缓冲加套接字缓冲：没人收的话，程序会一直卡在写终端上，
    // 走不到 touch。停滞超时过后持有进程不再等这个客户端，程序才能跑完。
    let done = std::env::temp_dir().join(format!("berth-stall-done-{}", std::process::id()));
    let _ = std::fs::remove_file(&done);
    let command = format!(
        "seq 1 200000; touch '{}'; echo end-$((500000+55555))\r",
        done.display()
    );
    stuck_input.send_input(command.as_bytes()).unwrap();
    let deadline = Instant::now() + WAIT;
    while !done.exists() {
        assert!(
            Instant::now() < deadline,
            "the program is still blocked by the client that never reads"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(&done);

    // 新客户端连上时全部输出都已经在持有进程里了，环形缓冲只留着最后一段。
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.info.history_end > 1_400_000, "{:?}", session.info);
    assert!(
        session.info.output_start > 0,
        "the ring never wrapped: {:?}",
        session.info
    );
    assert!(session.wait_for("end-555555", WAIT), "{:?}", session.info);
    session.run(FIRST);

    // 不读的那个客户端已被断开：读完滞留的帧之后是 Detached 或连接错误，不会再有新输出。
    let deadline = Instant::now() + WAIT;
    loop {
        assert!(
            Instant::now() < deadline,
            "the stalled client is still being served"
        );
        match stuck_output.recv() {
            Ok(HolderEvent::Output { .. }) => {}
            Ok(HolderEvent::Detached) | Err(_) => break,
            Ok(other) => panic!("unexpected {other:?}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn later_kill_with_a_shorter_grace_period_wins() {
    let holder = TestHolder::start(
        &script("trap '' HUP; echo armed; while :; do sleep 1; done"),
        "kill",
    );
    let mut session = holder.attach(RESUME_OLDEST);
    assert!(session.wait_for("armed", WAIT));
    let started = Instant::now();
    session.input.kill_tree(Duration::from_secs(120)).unwrap();
    session.input.kill_tree(Duration::from_millis(200)).unwrap();
    assert_eq!(session.wait_exit(WAIT), Some(128 + libc::SIGKILL));
    assert!(started.elapsed() < Duration::from_secs(60));
}
