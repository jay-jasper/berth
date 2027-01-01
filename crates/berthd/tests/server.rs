mod common;

use std::time::Duration;

use berthd::client::Client;
use common::*;
use term_proto::frame_msg::Frame;
use term_proto::io::{FrameStream, write_frame};
use term_proto::msg::command_envelope::Command;
use term_proto::msg::command_reply::Reply;
use term_proto::msg::*;

#[test]
fn hello_gets_ack_then_snapshot() {
    let d = start_in_process("hello");
    let c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    assert!(c.snapshot().panes.is_empty());
    assert!(!c.snapshot().instance.is_empty());
    d.finish();
}

#[test]
fn major_version_mismatch_is_refused() {
    let d = start_in_process("ver");
    let socket = d.paths.daemon_socket().unwrap();
    let stream = berthd::client::connect_stream(&socket).unwrap();
    let mut s = FrameStream::new(stream);
    write_frame(
        s.get_mut(),
        &Frame::Hello(Hello {
            proto_major: 99,
            ..Default::default()
        }),
    )
    .unwrap();
    match s.read().unwrap() {
        Some(Frame::HelloAck(a)) => assert!(!a.rejected.is_empty()),
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(s.read(), Ok(None) | Err(_)),
        "connection is closed after rejection"
    );
    d.finish();
}

#[test]
fn new_pane_capture_close() {
    let d = start_in_process("ncc");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&format!("echo ready && {}", sleep_cmd(30))));
    assert!(!id.is_empty());
    wait_capture(&mut c, &id, "ready");
    let r = c
        .command(Command::ClosePane(ClosePane {
            undo: false,
            pane: id.clone(),
            grace_ms: 500,
        }))
        .unwrap();
    assert!(matches!(r.reply, Some(Reply::Ack(_))));
    c.wait(Duration::from_secs(10), |s| {
        s.panes.iter().all(|p| p.id != id)
    })
    .unwrap();
    d.finish();
}

#[test]
fn patches_reach_other_clients() {
    let d = start_in_process("patch");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let mut b = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    b.wait(Duration::from_secs(10), |s| {
        s.panes.iter().any(|p| p.id == id && p.alive)
    })
    .unwrap();
    d.finish();
}

#[test]
fn unknown_command_is_unsupported() {
    let d = start_in_process("unk");
    let socket = d.paths.daemon_socket().unwrap();
    let mut s = FrameStream::new(berthd::client::connect_stream(&socket).unwrap());
    write_frame(
        s.get_mut(),
        &Frame::Hello(Hello {
            proto_major: PROTO_MAJOR,
            ..Default::default()
        }),
    )
    .unwrap();
    assert!(matches!(s.read().unwrap(), Some(Frame::HelloAck(_))));
    assert!(matches!(s.read().unwrap(), Some(Frame::Snapshot(_))));
    write_frame(
        s.get_mut(),
        &Frame::Command(CommandEnvelope {
            cmd_id: 5,
            base_epoch: 0,
            command: None,
        }),
    )
    .unwrap();
    match s.read().unwrap() {
        Some(Frame::CommandReply(CommandReply {
            reply: Some(Reply::Rejected(r)),
        })) => {
            assert_eq!((r.cmd_id, r.reason), (5, Reason::Unsupported as i32));
        }
        other => panic!("{other:?}"),
    }
    d.finish();
}

#[test]
fn pane_prefix_lookup() {
    let d = start_in_process("pfx");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&format!("echo prefix-ok && {}", sleep_cmd(30))));
    wait_capture(&mut c, &id[..4], "prefix-ok");
    let err = c.capture("zzzz", 0).unwrap_err();
    assert!(
        err.to_string().contains("NotFound") || err.to_string().contains("not found"),
        "{err}"
    );
    d.finish();
}

#[test]
fn client_disconnect_mid_command() {
    let d = start_in_process("drop");
    {
        let socket = d.paths.daemon_socket().unwrap();
        let mut s = FrameStream::new(berthd::client::connect_stream(&socket).unwrap());
        write_frame(
            s.get_mut(),
            &Frame::Hello(Hello {
                proto_major: PROTO_MAJOR,
                ..Default::default()
            }),
        )
        .unwrap();
        let _ = s.read();
        let _ = s.read();
        let cmd = Command::NewPane(NewPane {
            tab: String::new(),
            near: String::new(),
            title: String::new(),
            worktree: String::new(),
            argv: sh(&sleep_cmd(30)),
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
        });
        write_frame(
            s.get_mut(),
            &Frame::Command(CommandEnvelope {
                cmd_id: 1,
                base_epoch: 0,
                command: Some(cmd),
            }),
        )
        .unwrap();
        // 不读回复，直接断开。
    }
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    c.wait(Duration::from_secs(10), |s| {
        s.panes.len() == 1 && s.panes[0].alive
    })
    .unwrap();
    d.finish();
}

#[test]
fn close_dead_pane_removes_it() {
    let d = start_in_process("dead");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh("exit 3"));
    c.wait(Duration::from_secs(10), |s| {
        s.panes
            .iter()
            .any(|p| p.id == id && !p.alive && p.exit_code == Some(3))
    })
    .unwrap();
    c.command(Command::ClosePane(ClosePane {
        undo: false,
        pane: id.clone(),
        grace_ms: 0,
    }))
    .unwrap();
    c.wait(Duration::from_secs(2), |s| s.panes.is_empty())
        .unwrap();
    d.finish();
}

#[test]
fn stop_daemon_leaves_holders_running() {
    let mut d = start_in_process("stop");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let r = c.command(Command::StopDaemon(StopDaemon {})).unwrap();
    assert!(matches!(r.reply, Some(Reply::Ack(_))));
    d.handle.take().unwrap().join().unwrap().unwrap();
    let socket = d.paths.holder_socket(&id).unwrap();
    let holder =
        berth_pty::client::PtyHolder::connect(&socket, berth_pty::protocol::RESUME_LIVE).unwrap();
    let (mut out, mut input) = holder.split();
    input.kill_tree(Duration::from_secs(1)).unwrap();
    // 等 Exited 送达：否则持有进程会为了交付它而多等 10 分钟。
    while !matches!(
        out.recv(),
        Ok(berth_pty::client::HolderEvent::Exited(_)) | Err(_)
    ) {}
}

#[cfg(unix)]
#[test]
fn startup_queries_of_a_new_pane_are_answered() {
    // shell 在 daemon 连上之前发出的查询也要应答：之前没有任何终端应答过它们。
    let d = start_in_process("startq");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh("stty raw -echo; printf '\\033[c'; dd bs=1 count=4 2>/dev/null | od -An -c; sleep 30"),
    );
    wait_capture(&mut c, &id, "033   [   ?   6");
    d.finish();
}

#[test]
fn holder_takeover_is_recovered() {
    // 别的客户端短暂接管持有进程（daemon 收到 Detached）：daemon 重连，pane 仍然活着、输出继续。
    let d = start_in_process("takeover");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, ticker());
    wait_capture(&mut c, &id, "tick2");
    {
        let socket = d.paths.holder_socket(&id).unwrap();
        let _thief =
            berth_pty::client::PtyHolder::connect(&socket, berth_pty::protocol::RESUME_LIVE)
                .unwrap();
        std::thread::sleep(Duration::from_millis(300));
    }
    let seen = max_tick(&c.capture(&id, 0).unwrap()).unwrap_or(0);
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let alive = c.snapshot().panes.iter().any(|p| p.id == id && p.alive);
        let now = max_tick(&c.capture(&id, 0).unwrap()).unwrap_or(0);
        if alive && now > seen + 1 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "pane did not recover (alive={alive}, tick {now})"
        );
        std::thread::sleep(Duration::from_millis(100));
        let _ = c.wait(Duration::from_millis(1), |_| false);
    }
    d.finish();
}

#[test]
fn resume_replays_missed_patches() {
    let d = start_in_process("res1");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let base = a.snapshot().clone();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    let b = Client::connect_resume(&d.paths, ClientKind::Cli, base).unwrap();
    assert!(b.snapshot().panes.iter().any(|p| p.id == id));
    d.finish();
}

#[test]
fn resume_with_unknown_instance_gets_snapshot() {
    let d = start_in_process("res2");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    let stale = term_proto::msg::Snapshot {
        windows: Default::default(),
        workspaces: Default::default(),
        layouts: Vec::new(),
        repos: Vec::new(),
        worktrees: Vec::new(),
        feed: Vec::new(),
        attention: Vec::new(),
        instance: "gone".into(),
        epoch: 99,
        panes: vec![],
    };
    let b = Client::connect_resume(&d.paths, ClientKind::Cli, stale).unwrap();
    assert_eq!(b.snapshot().instance, a.snapshot().instance);
    assert!(b.snapshot().panes.iter().any(|p| p.id == id));
    d.finish();
}

#[test]
fn split_client_reads_and_writes() {
    use term_proto::frame_msg::Frame;
    let d = start_in_process("res3");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut a, sh(&sleep_cmd(30)));
    let (snap, writer, frames) = Client::connect(&d.paths, ClientKind::Cli).unwrap().split();
    assert!(snap.panes.iter().any(|p| p.id == id));
    writer
        .send(&Frame::Subscribe(term_proto::msg::Subscribe {
            pane: id.clone(),
            unsubscribe: false,
            ..Default::default()
        }))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let f = frames.recv_timeout(left).unwrap().unwrap();
        if matches!(f, Frame::ScreenSnapshot(ref s) if s.pane == id) {
            break;
        }
    }
    d.finish();
}

/// 终审 I2：订阅的一方说了它的主题色之后，程序查询背景色（OSC 11）得到的是用户实际看到的那个。
#[cfg(unix)]
#[test]
fn subscriber_theme_answers_color_queries() {
    let d = start_in_process("theme");
    let mut a = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 程序等到一个字节的输入再问背景色，把应答原样显示出来。
    let id = new_pane(
        &mut a,
        sh(
            "stty -icanon -echo min 1; echo ready; head -c 1 >/dev/null; printf '\\033]11;?\\033\\\\'; cat -v",
        ),
    );
    wait_capture(&mut a, &id, "ready");
    let (_snap, writer, _frames) = Client::connect(&d.paths, ClientKind::Cli).unwrap().split();
    // 订阅与输入走同一条连接：daemon 按顺序处理，查询一定在主题之后。
    writer
        .send(&Frame::Subscribe(Subscribe {
            pane: id.clone(),
            unsubscribe: false,
            theme: Some(ThemeColors {
                fg: 0xD8_D8_D8,
                bg: 0x1E_2E_3E,
                cursor: 0xE0_A0_30,
            }),
            ..Default::default()
        }))
        .unwrap();
    writer
        .send(&Frame::PaneInput(PaneInput {
            pane: id.clone(),
            event: Some(pane_input::Event::Text("x".into())),
        }))
        .unwrap();
    let text = wait_capture(&mut a, &id, "rgb:");
    assert!(text.contains("^[]11;rgb:1e1e/2e2e/3e3e^[\\"), "{text}");
}

// ---- S4c：终端图片 ----

/// 一个能画图片的「窗口」：自己的一条连接，直接收发帧。
#[cfg(unix)]
struct Window {
    writer: berthd::client::ClientWriter,
    frames: std::sync::mpsc::Receiver<Result<Frame, berthd::client::ClientError>>,
}

#[cfg(unix)]
impl Window {
    /// 连上，上报 40×10、一格 10×20 像素，声明能画图片并订阅，等到第一份快照
    ///（它在图片打开之后才发）。
    fn open(d: &InProcess, id: &str) -> Window {
        let (_, writer, frames) = Client::connect(&d.paths, ClientKind::App).unwrap().split();
        let w = Window { writer, frames };
        w.send(Frame::PaneResize(PaneResize {
            pane: id.into(),
            cols: 40,
            rows: 10,
            cell_width: 10,
            cell_height: 20,
        }));
        w.send(Frame::Subscribe(Subscribe {
            pane: id.into(),
            images: true,
            ..Default::default()
        }));
        w.next(|f| matches!(f, Frame::ScreenSnapshot(_)).then_some(()));
        w
    }

    fn send(&self, f: Frame) {
        self.writer.send(&f).unwrap();
    }

    fn next<T>(&self, mut pick: impl FnMut(Frame) -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if let Some(v) = pick(self.frames.recv_timeout(left).unwrap().unwrap()) {
                return v;
            }
        }
    }

    fn fetch(&self, id: &str, handle: u64, offset: u64) -> ImageData {
        self.send(Frame::ImageFetch(ImageFetch {
            pane: id.into(),
            handle,
            offset,
        }));
        self.next(|f| match f {
            Frame::ImageData(d) => Some(d),
            _ => None,
        })
    }
}

/// 每收到一个键就跑一遍 `perl`（里面把结果打印成以 ` end` 结尾的一行）。
#[cfg(unix)]
fn perl_on_key(d: &InProcess, perl: &str) -> Vec<String> {
    let file = d.paths.data_dir.join("on_key.pl");
    let src = format!(
        "$| = 1; system 'stty -icanon -echo min 1'; print \"ready\\n\";\n\
         while (sysread(STDIN, my $k, 1)) {{\n{perl}\n}}\n"
    );
    std::fs::write(&file, src).unwrap();
    vec!["perl".into(), file.to_string_lossy().into_owned()]
}

/// 按一个键，等第 `n` 行结果。
#[cfg(unix)]
fn answer(c: &mut Client, id: &str, n: usize) -> String {
    c.input(id, pane_input::Event::Text("x".into())).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let text = c.capture(id, 0).unwrap();
        if let Some(line) = text.lines().filter(|l| l.ends_with(" end")).nth(n - 1) {
            return line.to_string();
        }
        assert!(std::time::Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// 发一条图片查询加 DA1，读到 DA1 的应答为止，把应答显示出来。
#[cfg(unix)]
const PROBE: &str = r#"
print "\e_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\e\\\e[c";
my $r = ''; while ($r !~ /\e\[\?[\d;]*c/) { sysread(STDIN, my $b, 100) or last; $r .= $b; }
$r =~ s/\e/^/g; print "$r end\n";
"#;

#[cfg(unix)]
#[test]
fn a_printed_image_reaches_a_window_that_can_draw() {
    let d = start_in_process("img1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 2×1 的 RGB：abcdef。
    let script = r#"
print "\e_Ga=T,f=24,s=2,v=1,i=7;YWJjZGVm\e\\";
my $r = ''; while ($r !~ /\\/) { sysread(STDIN, my $b, 100) or last; $r .= $b; }
$r =~ s/\e/^/g; print "$r end\n";
"#;
    let argv = perl_on_key(&d, script);
    let id = new_pane(&mut c, argv);
    wait_capture(&mut c, &id, "ready");
    let w = Window::open(&d, &id);
    assert!(answer(&mut c, &id, 1).contains("^_Gi=7;OK^\\"));
    // 放置在屏幕帧里。
    let placed = w.next(|f| {
        let images = match f {
            Frame::ScreenSnapshot(s) => s.images,
            Frame::ScreenDelta(d) => d.images,
            _ => None,
        }?;
        images.placements.first().copied()
    });
    assert_eq!((placed.source_width, placed.source_height), (2, 1));
    assert!((placed.width - 0.2).abs() < 1e-6 && (placed.height - 0.05).abs() < 1e-6);
    // 取字节；越界的偏移没有字节；不在的图答「没有」。
    let got = w.fetch(&id, placed.handle, 2);
    assert_eq!((got.width, got.height, got.total, got.offset), (2, 1, 6, 2));
    assert_eq!(
        (got.format, &got.bytes[..]),
        (ImageFormat::Rgb as i32, &b"cdef"[..])
    );
    assert!(w.fetch(&id, placed.handle, 99).bytes.is_empty());
    let missing = w.fetch(&id, placed.handle + 1000, 0);
    assert_eq!(missing.format, ImageFormat::Missing as i32);
}

#[cfg(unix)]
#[test]
fn images_are_claimed_only_while_a_capable_client_is_connected() {
    let d = start_in_process("img2");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let argv = perl_on_key(&d, PROBE);
    let id = new_pane(&mut c, argv.clone());
    wait_capture(&mut c, &id, "ready");
    // 没有能画图的窗口：只有 DA1。
    let no = answer(&mut c, &id, 1);
    assert!(no.contains("^[?62") && !no.contains("OK"), "{no}");
    let w = Window::open(&d, &id);
    let yes = answer(&mut c, &id, 2);
    assert!(yes.contains("^_Gi=31;OK^\\^[?62"), "{yes}");
    // 窗口切到别的 pane（退订）：仍然支持。没显示过的新 pane 也支持。
    w.send(Frame::Subscribe(Subscribe {
        pane: id.clone(),
        unsubscribe: true,
        ..Default::default()
    }));
    w.fetch(&id, 0, 0); // 上一条已经处理过了
    assert!(answer(&mut c, &id, 3).contains("OK"));
    let hidden = new_pane(&mut c, argv);
    wait_capture(&mut c, &hidden, "ready");
    assert!(answer(&mut c, &hidden, 1).contains("OK"));
    // 断开：不再支持。
    drop(w);
    // daemon 要过一会儿才知道断开了：多问几遍。
    let gone = (4..40).any(|n| {
        std::thread::sleep(Duration::from_millis(50));
        !answer(&mut c, &id, n).contains("OK")
    });
    assert!(gone);
}

#[cfg(unix)]
#[test]
fn a_client_that_asks_for_images_without_reading_is_dropped() {
    use std::io::Write;
    let d = start_in_process("img4");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 1024×1024 的 RGBA，4 MiB：一次取 1 MiB。
    let script = r#"
use MIME::Base64; my $d = encode_base64("\0" x (4 << 20), ''); my $first = 1;
while (length $d) {
  my $p = substr($d, 0, 4096, ''); my $m = length($d) ? 1 : 0;
  print $first ? "\e_Ga=T,f=32,s=1024,v=1024,i=7,m=$m;$p\e\\" : "\e_Gm=$m;$p\e\\"; $first = 0;
}
my $r = ''; while ($r !~ /\\/) { sysread(STDIN, my $b, 100) or last; $r .= $b; }
$r =~ s/\e/^/g; print "\r\n$r end\n";
"#;
    let argv = perl_on_key(&d, script);
    let id = new_pane(&mut c, argv);
    wait_capture(&mut c, &id, "ready");
    let w = Window::open(&d, &id);
    assert!(answer(&mut c, &id, 1).contains("OK"));
    let handle = w.next(|f| match f {
        Frame::ScreenDelta(d) => d.images?.placements.first().map(|p| p.handle),
        Frame::ScreenSnapshot(s) => s.images?.placements.first().map(|p| p.handle),
        _ => None,
    });
    // 另一条连接：握手之后只发取图请求，什么也不读。很快被断开（写失败）。
    let mut raw =
        std::os::unix::net::UnixStream::connect(d.paths.daemon_socket().unwrap()).unwrap();
    let hello = Frame::Hello(Hello {
        proto_major: term_proto::msg::PROTO_MAJOR,
        ..Default::default()
    });
    raw.write_all(&hello.encode().unwrap()).unwrap();
    let fetch = Frame::ImageFetch(ImageFetch {
        pane: id.clone(),
        handle,
        offset: 0,
    });
    let fetch = fetch.encode().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while raw.write_all(&fetch).is_ok() {
        assert!(std::time::Instant::now() < deadline, "never dropped");
        std::thread::sleep(Duration::from_millis(5));
    }
    // 一块一块读的那个不受影响。
    assert_eq!(w.fetch(&id, handle, 3 << 20).bytes.len(), 1 << 20);
}

#[cfg(unix)]
#[test]
fn the_pty_window_size_carries_pixels() {
    let d = start_in_process("img3");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let request = if cfg!(target_os = "macos") {
        "0x40087468"
    } else {
        "0x5413"
    };
    let script = format!(
        r#"my $w = "\0" x 8; ioctl(STDIN, {request}, $w) or die "ioctl: $!"; print join("x", unpack("S4", $w)), " end\n";"#
    );
    let argv = perl_on_key(&d, &script);
    let id = new_pane(&mut c, argv);
    wait_capture(&mut c, &id, "ready");
    let _w = Window::open(&d, &id);
    // 尺寸经持有进程到 PTY，比快照晚一点：多问几遍。
    let mut last = String::new();
    for n in 1..=6 {
        last = answer(&mut c, &id, n);
        if last == "10x40x400x200 end" {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{last}");
}

// ---- S5a：翻看历史 ----

#[cfg(unix)]
#[test]
fn history_is_fetched_by_absolute_row() {
    let d = start_in_process("hist1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(
        &mut c,
        sh("i=0; while [ $i -lt 700 ]; do echo row $i; i=$((i+1)); done; echo done; cat"),
    );
    wait_capture(&mut c, &id, "done");
    let w = Window::open(&d, &id);
    w.send(Frame::Subscribe(Subscribe {
        pane: id.clone(),
        ..Default::default()
    }));
    let range = w.next(|f| match f {
        Frame::ScreenSnapshot(s) => s.history,
        _ => None,
    });
    assert_eq!(range.first, 0);
    assert!(range.end > 680, "{range:?}");
    let fetch = |pane: &str, epoch, from, count| {
        w.send(Frame::HistoryFetch(HistoryFetch {
            pane: pane.into(),
            epoch,
            from,
            count,
            ..Default::default()
        }));
        w.next(|f| match f {
            Frame::HistoryRows(r) => Some(r),
            _ => None,
        })
    };
    let got = fetch(&id, range.epoch, 100, 3);
    let text: Vec<&str> = got.rows.iter().map(|r| r.runs[0].text.as_str()).collect();
    assert_eq!(
        (got.from, &text[..]),
        (100, &["row 100", "row 101", "row 102"][..])
    );
    // 一次最多 512 行；过期的 epoch、不存在的 pane 也要答，只是没有行。
    assert_eq!(fetch(&id, range.epoch, 0, u32::MAX).rows.len(), 512);
    assert!(fetch(&id, range.epoch + 1, 0, 10).rows.is_empty());
    assert!(fetch(&id, range.epoch, u64::MAX, 10).rows.is_empty());
    assert!(fetch("nope", 0, 0, 10).rows.is_empty());
    // 选区的文本：同样每个请求一条答复。
    let copy = |pane: &str, epoch, start_row, end_row| {
        w.send(Frame::TextFetch(TextFetch {
            pane: pane.into(),
            epoch,
            start_row,
            start_col: 4,
            end_row,
            end_col: 80,
            block: false,
        }));
        w.next(|f| match f {
            Frame::TextData(t) => Some(t.text),
            _ => None,
        })
    };
    assert_eq!(copy(&id, range.epoch, 100, 101), "100\nrow 101");
    let all = copy(&id, range.epoch, 0, u64::MAX);
    assert!(all.starts_with("0\nrow 1\n") && all.contains("row 699\ndone"));
    assert_eq!(copy(&id, range.epoch + 1, 0, 5), "");
    assert_eq!(copy("nope", 0, 0, 5), "");
}

#[cfg(unix)]
#[test]
fn clipboard_writes_reach_only_the_focused_window() {
    let d = start_in_process("clip1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    // 每来一个键写一次剪贴板（序号的 base64），再打印一行。
    let script = r#"
use MIME::Base64; our $n; $n++;
print "\e]52;c;", encode_base64("clip $n", ''), "\e\\", "$n end\n";
"#;
    let argv = perl_on_key(&d, script);
    let id = new_pane(&mut c, argv);
    wait_capture(&mut c, &id, "ready");
    let w = Window::open(&d, &id);
    let focus = |pane: &str| {
        w.send(Frame::Command(CommandEnvelope {
            cmd_id: 77,
            base_epoch: 0,
            command: Some(command_envelope::Command::SetFocus(SetFocus {
                pane: pane.into(),
            })),
        }));
        w.next(|f| matches!(f, Frame::CommandReply(_)).then_some(()));
    };
    let clip = || {
        w.next(|f| match f {
            Frame::ClipboardWrite(c) => Some((c.pane, c.text, c.primary)),
            _ => None,
        })
    };
    // 没有焦点：不发。有了焦点：只收到之后的那次。
    answer(&mut c, &id, 1);
    focus(&id);
    answer(&mut c, &id, 2);
    assert_eq!(clip(), (id.clone(), "clip 2".into(), false));
    for n in 3..=6 {
        answer(&mut c, &id, n);
        assert_eq!(clip().1, format!("clip {n}"));
    }
    focus("");
    // 失去焦点之后：不发。
    answer(&mut c, &id, 7);
    std::thread::sleep(Duration::from_millis(200));
    let leaked = |f: Result<Frame, _>| matches!(f, Ok(Frame::ClipboardWrite(_)));
    assert!(!w.frames.try_iter().any(leaked));
}

#[cfg(unix)]
#[test]
fn the_history_limit_comes_from_the_config_for_new_panes() {
    let d = start_with_config("conf1", Some("[terminal]\nscrollback_mib = 0\n"));
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let lines = "i=0; while [ $i -lt 100 ]; do echo row $i; i=$((i+1)); done; echo done; cat";
    let kept = |c: &mut Client, id: &str| {
        wait_capture(c, id, "done");
        c.capture(id, 1000).unwrap().contains("row 1\n")
    };
    let none = new_pane(&mut c, sh(lines));
    assert!(!kept(&mut c, &none));
    // 改了配置：新开的 pane 用新的，旧的不变。
    let file = d.paths.data_dir.join("config.toml");
    std::fs::write(&file, "[terminal]\nscrollback_mib = 1\n").unwrap();
    let some = new_pane(&mut c, sh(lines));
    assert!(kept(&mut c, &some) && !kept(&mut c, &none));
    // daemon 不写这个文件。
    let now = std::fs::read_to_string(&file).unwrap();
    assert_eq!(now, "[terminal]\nscrollback_mib = 1\n");
}

#[cfg(unix)]
#[test]
fn a_new_pane_opens_where_its_neighbour_is() {
    let d = start_in_process("near1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let dir = d.paths.data_dir.join("a b").canonicalize();
    let dir = dir.unwrap_or_else(|_| {
        let dir = d.paths.data_dir.join("a b");
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    });
    let report = |host: &str, dir: &str| {
        sh(&format!(
            "printf '\\033]7;file://{host}{dir}\\007'; echo ready; cat"
        ))
    };
    let path = dir.to_str().unwrap().replace(' ', "%%20"); // printf 的格式里 % 要写两个
    let open = |c: &mut Client, near: &str| {
        let reply = c
            .command(command_envelope::Command::NewPane(NewPane {
                argv: sh("pwd; echo done; cat"),
                cwd: "/".into(),
                cols: 200,
                rows: 24,
                near: near.into(),
                ..Default::default()
            }))
            .unwrap();
        let Some(command_reply::Reply::Ack(a)) = reply.reply else {
            panic!()
        };
        wait_capture(c, &a.pane, "done")
    };
    let here = new_pane(&mut c, report("localhost", &path));
    wait_capture(&mut c, &here, "ready");
    assert!(open(&mut c, &here).starts_with(dir.to_str().unwrap()));
    // 别的机器上的（ssh 过去的 shell 报的）、不存在的、没报过的：用给的目录。
    let far = new_pane(&mut c, report("other.example", &path));
    let gone = new_pane(&mut c, report("", "/no/such/dir"));
    let quiet = new_pane(&mut c, sh("echo ready; cat"));
    for pane in [&far, &gone, &quiet] {
        wait_capture(&mut c, pane, "ready");
        assert!(open(&mut c, pane).starts_with("/\n"));
    }
    assert!(open(&mut c, "nope").starts_with("/\n"));
}

/// Compose 框附的图片：窗口发的才收，按内容认；返回的路径能读回来。
#[test]
fn a_window_can_store_an_image() {
    use term_proto::msg::{PutFileRequest, request::Req, response::Resp};
    let d = start_in_process("putfile");
    let put = |kind, data: &[u8]| {
        let mut c = Client::connect(&d.paths, kind).unwrap();
        let data = data.to_vec();
        c.request(
            Req::PutFile(PutFileRequest { data }),
            Duration::from_secs(10),
        )
    };
    let mut big = b"\xff\xd8\xff".to_vec();
    big.resize(term_proto::image::MAX_IMAGE, 7);
    match put(ClientKind::App, &big) {
        Ok(Resp::PutFile(r)) => {
            assert!(r.path.ends_with(".jpg"), "{}", r.path);
            assert_eq!(std::fs::read(&r.path).unwrap(), big);
        }
        other => panic!("{other:?}"),
    }
    big.push(7);
    assert!(put(ClientKind::App, &big).is_err());
    assert!(put(ClientKind::App, b"#!/bin/sh\n").is_err());
    assert!(put(ClientKind::Cli, b"GIF89a").is_err());
}

/// 连上了却一直不握手的连接：10 秒后被断开（读到 EOF）。
#[cfg(unix)]
#[test]
fn a_silent_connection_is_closed() {
    use std::io::Read;
    let d = start_in_process("hs1");
    let mut raw =
        std::os::unix::net::UnixStream::connect(d.paths.daemon_socket().unwrap()).unwrap();
    raw.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let started = std::time::Instant::now();
    let mut buf = [0u8; 16];
    let n = raw.read(&mut buf).expect("closed before the read timeout");
    assert_eq!(n, 0, "EOF");
    assert!(
        started.elapsed() >= Duration::from_secs(9),
        "{:?}",
        started.elapsed()
    );
}

/// 运行状况：pane 数、连接数、处理过的消息数、各 pane 的历史占用。
#[test]
fn stats_report_the_daemon() {
    use term_proto::msg::{StatsRequest, request::Req, response::Resp};
    let d = start_in_process("stats1");
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&format!("echo hi&& {}", sleep_cmd(30))));
    wait_capture(&mut c, &id, "hi");
    match c
        .request(Req::Stats(StatsRequest {}), Duration::from_secs(5))
        .unwrap()
    {
        Resp::Stats(s) => {
            assert_eq!(s.panes, 1);
            assert!(s.conns >= 1);
            assert!(s.handled > 0);
            assert!(!s.version.is_empty());
            let p = s
                .pane_stats
                .iter()
                .find(|p| p.pane == id)
                .expect("pane listed");
            assert!(p.history_limit > 0);
        }
        other => panic!("{other:?}"),
    }
}

/// 让 agent 写命令由 daemon 做（远程窗口也能用）：用配置里的 agent，回来的去掉围栏、取第一行。
#[cfg(unix)]
#[test]
fn daemon_asks_the_agent_for_a_command() {
    use term_proto::msg::{WriteCommandRequest, request::Req, response::Resp};
    let config = "[terminal]\nai_agent = [\"sh\", \"-c\", \"printf '```\\\\ndu -sh *\\\\n```\\\\n'\", \"x\"]\n";
    let d = start_with_config("wcmd", Some(config));
    let mut c = Client::connect(&d.paths, ClientKind::Cli).unwrap();
    let id = new_pane(&mut c, sh(&sleep_cmd(30)));
    let req = Req::WriteCommand(WriteCommandRequest {
        pane: id,
        ask: "list sizes".into(),
    });
    match c.request(req, Duration::from_secs(30)).unwrap() {
        Resp::WriteCommand(r) => {
            assert_eq!(r.command, "du -sh *", "{r:?}");
            assert!(r.error.is_empty());
        }
        other => panic!("{other:?}"),
    }
}
