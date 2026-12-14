//! OSC：程序经它告诉终端的事情（S4a 规格 6.6）。内容都是不可信的：剥控制字符、限长、畸形的整条丢弃。

use term_core::{TermEngine, TermEvent, Terminal};

/// 喂进去，收事件。
fn events(t: &mut Terminal, s: &str) -> Vec<TermEvent> {
    let mut out = Vec::new();
    t.feed(s.as_bytes(), &mut out);
    out
}

fn fresh(s: &str) -> Vec<TermEvent> {
    events(&mut Terminal::new(20, 5), s)
}

fn title(s: &str) -> TermEvent {
    TermEvent::Title(s.to_string())
}

fn cwd(host: &str, path: &str) -> TermEvent {
    TermEvent::Cwd {
        host: host.to_string(),
        path: path.to_string(),
    }
}

// ---- 标题 ----

#[test]
fn window_title() {
    assert_eq!(fresh("\x1b]0;hello\x07"), [title("hello")]);
    assert_eq!(fresh("\x1b]2;world\x1b\\"), [title("world")]);
    // 空标题也是标题。
    assert_eq!(fresh("\x1b]2;\x07"), [title("")]);
    // 标题里的分号是标题的一部分。
    assert_eq!(fresh("\x1b]2;a;b;c\x07"), [title("a;b;c")]);
    // 图标名（OSC 1）没有地方显示：忽略。
    assert_eq!(fresh("\x1b]1;icon\x07"), []);
    // 一次喂进来的几个标题只留最后一个。
    assert_eq!(fresh("\x1b]2;one\x07\x1b]2;two\x07"), [title("two")]);
}

#[test]
fn titles_are_sanitised() {
    // 控制字符剥掉（标题会显示在界面上、写进日志）。
    assert_eq!(fresh("\x1b]2;a\tb\rc\u{9b}d\u{7f}e\x07"), [title("abcde")]);
    // 不是合法 UTF-8 的字节换成替换符，不丢掉整条。
    let mut t = Terminal::new(20, 5);
    let mut out = Vec::new();
    t.feed(b"\x1b]2;a\xffb\x07", &mut out);
    assert_eq!(out, [title("a\u{fffd}b")]);
    // 没有分号、编号不是数字、编号不认识：都不是标题。
    assert_eq!(fresh("\x1b]2\x07\x1b]x;y\x07\x1b]99999;z\x07"), []);
}

// ---- 标题栈（XTWINOPS 22 / 23）：vim 进出时保存、恢复标题 ----

#[test]
fn title_stack() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(
        events(&mut t, "\x1b]2;shell\x07\x1b[22;0t\x1b]2;vim\x07"),
        [title("vim")]
    );
    // 弹出来：标题回到压栈时的那个，并通知出去。
    assert_eq!(events(&mut t, "\x1b[23;0t"), [title("shell")]);
    // 栈空了再弹：什么也不发生。
    assert_eq!(events(&mut t, "\x1b[23;0t"), []);
    // 参数 2（只管窗口标题）一样；参数 1（只管图标名）不动窗口标题。
    assert_eq!(
        events(&mut t, "\x1b[22;2t\x1b]2;x\x07\x1b[23;2t"),
        [title("shell")]
    );
    assert_eq!(
        events(&mut t, "\x1b[22;1t\x1b]2;y\x07\x1b[23;1t"),
        [title("y")]
    );
    // 不带第二个参数等于 0。
    assert_eq!(events(&mut t, "\x1b[22t\x1b]2;z\x07\x1b[23t"), [title("y")]);
}

#[test]
fn title_stack_is_bounded_and_survives_soft_reset() {
    let mut t = Terminal::new(20, 5);
    // 压很多层：只留最近的 10 层，不无限长。
    for i in 0..50 {
        events(&mut t, &format!("\x1b]2;t{i}\x07\x1b[22;0t"));
    }
    let mut popped = Vec::new();
    for _ in 0..50 {
        popped.extend(events(&mut t, "\x1b[23;0t"));
    }
    assert_eq!(popped.len(), 10);
    assert_eq!(popped[0], title("t49"));
    assert_eq!(popped[9], title("t40"));
    // 软复位不清标题栈；全复位清掉（标题本身留着——它不是屏幕的状态）。
    events(&mut t, "\x1b]2;keep\x07\x1b[22;0t\x1b]2;other\x07\x1b[!p");
    assert_eq!(events(&mut t, "\x1b[23;0t"), [title("keep")]);
    events(&mut t, "\x1b[22;0t\x1bc");
    assert_eq!(events(&mut t, "\x1b[23;0t"), []);
}

// ---- 当前目录（OSC 7）----

#[test]
fn working_directory() {
    assert_eq!(
        fresh("\x1b]7;file://myhost/home/me/src\x07"),
        [cwd("myhost", "/home/me/src")]
    );
    // 主机名可以空着。
    assert_eq!(fresh("\x1b]7;file:///tmp\x1b\\"), [cwd("", "/tmp")]);
    // 百分号编码的路径解码（空格、非 ASCII）。
    assert_eq!(
        fresh("\x1b]7;file://h/a%20b/%E4%B8%AD\x07"),
        [cwd("h", "/a b/中")]
    );
    // Windows 的盘符路径。
    assert_eq!(
        fresh("\x1b]7;file://h/C:/Users/x\x07"),
        [cwd("h", "/C:/Users/x")]
    );
    // 一次喂进来的几个只留最后一个。
    assert_eq!(
        fresh("\x1b]7;file:///a\x07\x1b]7;file:///b\x07"),
        [cwd("", "/b")]
    );
}

#[test]
fn malformed_working_directories_are_dropped() {
    for bad in [
        "\x1b]7;\x07",
        "\x1b]7;/just/a/path\x07",
        "\x1b]7;http://host/path\x07",
        "\x1b]7;file://host\x07",
        "\x1b]7;file:\x07",
        // 相对路径。
        "\x1b]7;file://host/../x/..\x07",
        // 解码之后不是合法的 UTF-8、编码写了一半。
        "\x1b]7;file:///a%FF\x07",
        "\x1b]7;file:///a%2\x07",
        "\x1b]7;file:///a%zz\x07",
        // 解码之后带控制字符（换行、NUL）的路径不要。
        "\x1b]7;file:///a%0Ab\x07",
        "\x1b]7;file:///a%00b\x07",
        // 主机名里有奇怪的东西。
        "\x1b]7;file://ho st/a\x07",
        "\x1b]7;file://h%0A/a\x07",
    ] {
        assert_eq!(fresh(bad), [], "{bad:?}");
    }
}

// ---- 颜色：OSC 4（调色板）、10 / 11 / 12（前景、背景、光标）、104 / 110 / 111 / 112（复位）----
// nvim、vim、fzf 等靠查 OSC 11 判断深色还是浅色主题。

/// 喂进去，取应答。
fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

/// 设一个调色板项，再查出来（应答里 `rgb:` 后面的部分）。
fn palette_after(spec: &str) -> String {
    let mut t = Terminal::new(20, 5);
    let reply = ask(&mut t, &format!("\x1b]4;5;{spec}\x1b\\\x1b]4;5;?\x1b\\"));
    reply
        .strip_prefix("\x1b]4;5;rgb:")
        .and_then(|s| s.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("{spec}: {reply:?}"))
        .to_string()
}

// esctest2: ChangeColorTests.test_ChangeColor_RGB / _Hash3 / _Hash6 / _Hash9 / _Hash12 / _Multiple
#[test]
fn palette_entries_can_be_set_and_queried() {
    // `rgb:` 每个通道 1–4 位十六进制，按比例放大；`#` 的写法是高位对齐。存 8 位，报的时候写两遍。
    assert_eq!(palette_after("rgb:f0f0/f0f0/f0f0"), "f0f0/f0f0/f0f0");
    assert_eq!(palette_after("rgb:8080/0000/ffff"), "8080/0000/ffff");
    assert_eq!(palette_after("rgb:ff/00/80"), "ffff/0000/8080");
    assert_eq!(palette_after("rgb:f/0/8"), "ffff/0000/8888");
    assert_eq!(palette_after("rgb:fff/000/800"), "ffff/0000/8080");
    assert_eq!(palette_after("#fff"), "f0f0/f0f0/f0f0");
    assert_eq!(palette_after("#888"), "8080/8080/8080");
    assert_eq!(palette_after("#f0f0f0"), "f0f0/f0f0/f0f0");
    assert_eq!(palette_after("#f00f00f00"), "f0f0/f0f0/f0f0");
    assert_eq!(palette_after("#f000f000f000"), "f0f0/f0f0/f0f0");
    assert_eq!(palette_after("RGB:AB/CD/EF"), "abab/cdcd/efef");
    // 一条里设几个、查几个：逐个答，顺序不变。
    let mut t = Terminal::new(20, 5);
    assert_eq!(ask(&mut t, "\x1b]4;0;#102030;1;#405060\x1b\\"), "");
    assert_eq!(
        ask(&mut t, "\x1b]4;0;?;1;?\x1b\\"),
        "\x1b]4;0;rgb:1010/2020/3030\x1b\\\x1b]4;1;rgb:4040/5050/6060\x1b\\"
    );
}

#[test]
fn default_palette_is_the_xterm_256_colour_table() {
    let mut t = Terminal::new(20, 5);
    let mut q = |n: u16| {
        let reply = ask(&mut t, &format!("\x1b]4;{n};?\x1b\\"));
        reply[reply.find("rgb:").unwrap() + 4..reply.len() - 2].to_string()
    };
    assert_eq!(q(0), "0000/0000/0000");
    assert_eq!(q(1), "cdcd/0000/0000");
    assert_eq!(q(7), "e5e5/e5e5/e5e5");
    assert_eq!(q(9), "ffff/0000/0000");
    assert_eq!(q(15), "ffff/ffff/ffff");
    // 6×6×6 的色块：16 是黑，196 是纯红，231 是白。
    assert_eq!(q(16), "0000/0000/0000");
    assert_eq!(q(196), "ffff/0000/0000");
    assert_eq!(q(110), "8787/afaf/d7d7");
    assert_eq!(q(231), "ffff/ffff/ffff");
    // 24 级灰。
    assert_eq!(q(232), "0808/0808/0808");
    assert_eq!(q(255), "eeee/eeee/eeee");
}

// esctest2: ChangeDynamicColorTests.test_ChangeDynamicColor_RGB / _Hash* / _Multiple
#[test]
fn foreground_background_and_cursor_colours() {
    let mut t = Terminal::new(20, 5);
    // 宿主没说过默认色时：黑底浅字，光标跟前景。
    assert_eq!(
        ask(&mut t, "\x1b]10;?\x1b\\"),
        "\x1b]10;rgb:e5e5/e5e5/e5e5\x1b\\"
    );
    assert_eq!(
        ask(&mut t, "\x1b]11;?\x1b\\"),
        "\x1b]11;rgb:0000/0000/0000\x1b\\"
    );
    assert_eq!(
        ask(&mut t, "\x1b]12;?\x1b\\"),
        "\x1b]12;rgb:e5e5/e5e5/e5e5\x1b\\"
    );
    // 宿主给了主题的颜色：查到的是它（用户实际看到的）。
    t.set_default_colors((0x20, 0x20, 0x20), (0xfa, 0xfa, 0xfa), (0xff, 0x00, 0x00));
    assert_eq!(
        ask(&mut t, "\x1b]11;?\x1b\\"),
        "\x1b]11;rgb:fafa/fafa/fafa\x1b\\"
    );
    assert_eq!(
        ask(&mut t, "\x1b]12;?\x1b\\"),
        "\x1b]12;rgb:ffff/0000/0000\x1b\\"
    );
    // 程序改了之后查到的是程序设的。
    assert_eq!(
        ask(&mut t, "\x1b]11;#102030\x1b\\\x1b]11;?\x1b\\"),
        "\x1b]11;rgb:1010/2020/3030\x1b\\"
    );
    // 一条里后面的参数顺次是 11、12……：`OSC 10 ; ? ; ?` 问的是前景和背景。
    assert_eq!(
        ask(&mut t, "\x1b]10;?;?\x1b\\"),
        "\x1b]10;rgb:2020/2020/2020\x1b\\\x1b]11;rgb:1010/2020/3030\x1b\\"
    );
    assert_eq!(ask(&mut t, "\x1b]10;#aaaaaa;#bbbbbb;#cccccc\x1b\\"), "");
    assert_eq!(
        ask(&mut t, "\x1b]10;?;?;?\x1b\\"),
        "\x1b]10;rgb:aaaa/aaaa/aaaa\x1b\\\x1b]11;rgb:bbbb/bbbb/bbbb\x1b\\\x1b]12;rgb:cccc/cccc/cccc\x1b\\"
    );
}

// esctest2: ResetColorTests、ChangeDynamicColor 的复位（OSC 110 / 111 / 112）
#[test]
fn colours_can_be_reset() {
    let mut t = Terminal::new(20, 5);
    ask(
        &mut t,
        "\x1b]4;1;#111111;2;#222222;3;#333333\x1b\\\x1b]10;#444444\x1b\\\x1b]11;#555555\x1b\\\x1b]12;#666666\x1b\\",
    );
    // 104 带编号：只复位那几个。
    ask(&mut t, "\x1b]104;1;3\x1b\\");
    assert_eq!(
        ask(&mut t, "\x1b]4;1;?;2;?;3;?\x1b\\"),
        "\x1b]4;1;rgb:cdcd/0000/0000\x1b\\\x1b]4;2;rgb:2222/2222/2222\x1b\\\x1b]4;3;rgb:cdcd/cdcd/0000\x1b\\"
    );
    // 104 不带编号：全部复位。
    ask(&mut t, "\x1b]104\x1b\\");
    assert_eq!(
        ask(&mut t, "\x1b]4;2;?\x1b\\"),
        "\x1b]4;2;rgb:0000/cdcd/0000\x1b\\"
    );
    // 110 / 111 / 112 各管各的。
    ask(&mut t, "\x1b]110\x1b\\");
    assert_eq!(
        ask(&mut t, "\x1b]10;?;?;?\x1b\\"),
        "\x1b]10;rgb:e5e5/e5e5/e5e5\x1b\\\x1b]11;rgb:5555/5555/5555\x1b\\\x1b]12;rgb:6666/6666/6666\x1b\\"
    );
    ask(&mut t, "\x1b]111\x1b\\\x1b]112\x1b\\");
    assert_eq!(
        ask(&mut t, "\x1b]11;?;?\x1b\\"),
        "\x1b]11;rgb:0000/0000/0000\x1b\\\x1b]12;rgb:e5e5/e5e5/e5e5\x1b\\"
    );
    // 全复位也把程序改过的颜色都还原；宿主给的默认色留着。
    t.set_default_colors((1, 2, 3), (4, 5, 6), (7, 8, 9));
    ask(&mut t, "\x1b]4;1;#111111\x1b\\\x1b]11;#555555\x1b\\\x1bc");
    assert_eq!(
        ask(&mut t, "\x1b]4;1;?\x1b\\\x1b]11;?\x1b\\"),
        "\x1b]4;1;rgb:cdcd/0000/0000\x1b\\\x1b]11;rgb:0404/0505/0606\x1b\\"
    );
}

#[test]
fn colour_replies_use_the_terminator_of_the_request() {
    let mut t = Terminal::new(20, 5);
    assert_eq!(
        ask(&mut t, "\x1b]11;?\x07"),
        "\x1b]11;rgb:0000/0000/0000\x07"
    );
    assert_eq!(
        ask(&mut t, "\x1b]4;1;?\x07"),
        "\x1b]4;1;rgb:cdcd/0000/0000\x07"
    );
    assert_eq!(
        ask(&mut t, "\x1b]11;?\x1b\\"),
        "\x1b]11;rgb:0000/0000/0000\x1b\\"
    );
}

#[test]
fn bad_colour_requests_change_nothing_and_say_nothing() {
    let mut t = Terminal::new(20, 5);
    for bad in [
        // 颜色名、别的色彩空间、写坏的十六进制：不认。
        "\x1b]4;1;red\x1b\\",
        "\x1b]4;1;rgbi:1/1/1\x1b\\",
        "\x1b]4;1;CIEXYZ:1/1/1\x1b\\",
        "\x1b]4;1;rgb:gg/00/00\x1b\\",
        "\x1b]4;1;rgb:ff/00\x1b\\",
        "\x1b]4;1;rgb:fffff/0/0\x1b\\",
        "\x1b]4;1;#ffff\x1b\\",
        "\x1b]4;1;#\x1b\\",
        // 编号不是数字、超出范围、缺了颜色。
        "\x1b]4;x;#ffffff\x1b\\",
        "\x1b]4;256;#ffffff\x1b\\",
        "\x1b]4;256;?\x1b\\",
        "\x1b]4;1\x1b\\",
        "\x1b]4\x1b\\",
        "\x1b]10;red\x1b\\",
        "\x1b]10\x1b\\",
        // 没实现的：特殊颜色（OSC 5）、鼠标与高亮的颜色（13–19）。
        "\x1b]5;0;?\x1b\\",
        "\x1b]13;?\x1b\\",
        "\x1b]17;?\x1b\\",
        "\x1b]19;?\x1b\\",
    ] {
        assert_eq!(ask(&mut t, bad), "", "{bad:?}");
    }
    assert_eq!(
        ask(&mut t, "\x1b]4;1;?\x1b\\"),
        "\x1b]4;1;rgb:cdcd/0000/0000\x1b\\"
    );
    // 一条里有好有坏：好的照做，坏的跳过。
    assert_eq!(
        ask(&mut t, "\x1b]4;1;bogus;2;#010203;2;?\x1b\\"),
        "\x1b]4;2;rgb:0101/0202/0303\x1b\\"
    );
    // 一条里塞很多查询：应答的总量有上限，放不下的整条不发。
    let many = format!("\x1b]4;{}\x1b\\", vec!["1;?"; 900].join(";"));
    let reply = ask(&mut t, &many);
    assert!(reply.len() <= 4096 && (reply.is_empty() || reply.ends_with("\x1b\\")));
}

#[test]
fn changing_colours_repaints() {
    // 调色板变了，屏幕上用那个颜色的字都要重画：整屏标脏。
    let mut t = Terminal::new(10, 3);
    t.feed(b"\x1b[31mred", &mut Vec::new());
    let _ = t.take_delta();
    t.feed(b"\x1b]4;1;#00ff00\x1b\\", &mut Vec::new());
    assert_eq!(t.take_delta().unwrap().dirty_rows.len(), 3);
    // 查询不重画。
    t.feed(b"\x1b]4;1;?\x1b\\", &mut Vec::new());
    assert!(t.take_delta().is_none());
    // 给渲染用的访问器：程序改过的才有值。
    assert_eq!(t.colors().indexed(1), Some((0, 255, 0)));
    assert_eq!(t.colors().indexed(2), None);
    assert_eq!(t.colors().background(), None);
}

// ---- 剪贴板写入（OSC 52）----

use term_core::{ClipboardSelection, MarkKind};

fn clip(selection: ClipboardSelection, data: &[u8]) -> TermEvent {
    TermEvent::Clipboard {
        selection,
        data: data.to_vec(),
    }
}

#[test]
fn clipboard_writes_are_decoded() {
    use ClipboardSelection::{Clipboard, Primary};
    // `OSC 52 ; 选哪个 ; base64 ST`。
    assert_eq!(fresh("\x1b]52;c;aGVsbG8=\x07"), [clip(Clipboard, b"hello")]);
    assert_eq!(fresh("\x1b]52;p;aGk=\x1b\\"), [clip(Primary, b"hi")]);
    // 不写、写了几个：按第一个认识的；都不认识就当剪贴板（xterm 的默认是 s0，我们没有那些）。
    assert_eq!(fresh("\x1b]52;;aGk=\x07"), [clip(Clipboard, b"hi")]);
    assert_eq!(fresh("\x1b]52;pc;aGk=\x07"), [clip(Primary, b"hi")]);
    assert_eq!(fresh("\x1b]52;s0;aGk=\x07"), [clip(Clipboard, b"hi")]);
    // 没有填充、内容不是文本、空（清空剪贴板）都可以。
    assert_eq!(fresh("\x1b]52;c;aGk\x07"), [clip(Clipboard, b"hi")]);
    assert_eq!(fresh("\x1b]52;c;AP8A\x07"), [clip(Clipboard, &[0, 255, 0])]);
    assert_eq!(fresh("\x1b]52;c;\x07"), [clip(Clipboard, b"")]);
}

#[test]
fn clipboard_reads_and_garbage_are_dropped() {
    // 读请求（`?`）：不答，也不产生事件——剪贴板的内容不凭程序的一句话交出去。
    let mut t = Terminal::new(20, 5);
    assert_eq!(events(&mut t, "\x1b]52;c;?\x07"), []);
    assert_eq!(t.take_replies(), b"");
    // 不是 base64、缺了分号。
    for bad in [
        "\x1b]52;c;!!!!\x07",
        "\x1b]52;c;aGk=aGk=\x07",
        "\x1b]52;c\x07",
        "\x1b]52\x07",
        "\x1b]52;c;a\x07",
    ] {
        assert_eq!(fresh(bad), [], "{bad:?}");
    }
}

#[test]
fn clipboard_writes_may_be_large_but_not_unbounded() {
    // OSC 52 的上限比别的 OSC 高（100 KiB 的内容）：一屏代码复制得下。
    let data = vec![b'x'; 60_000];
    let encoded: String = {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        data.chunks(3)
            .flat_map(|c| {
                let n = u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]);
                [18, 12, 6, 0].map(|s| T[(n >> s & 63) as usize] as char)
            })
            .collect()
    };
    assert_eq!(
        fresh(&format!("\x1b]52;c;{encoded}\x07")),
        [clip(ClipboardSelection::Clipboard, &data)]
    );
    // 超过上限的整条丢弃；之后的输出照常处理。
    let huge = "QUJD".repeat(40_000);
    let mut t = Terminal::new(20, 5);
    assert_eq!(events(&mut t, &format!("\x1b]52;c;{huge}\x07ok")), []);
    assert_eq!(t.row_text(0).trim_end(), "ok");
    // 别的 OSC 的上限没变：一个很长的标题还是整条丢弃。
    assert_eq!(fresh(&format!("\x1b]2;{}\x07", "t".repeat(5000))), []);
}

// ---- 命令标记（OSC 133）：shell 集成用它标出提示符、命令、输出 ----

#[test]
fn shell_integration_marks() {
    let mark = |kind, exit| TermEvent::Mark { kind, exit };
    assert_eq!(fresh("\x1b]133;A\x07"), [mark(MarkKind::PromptStart, None)]);
    assert_eq!(
        fresh("\x1b]133;B\x07"),
        [mark(MarkKind::CommandStart, None)]
    );
    assert_eq!(fresh("\x1b]133;C\x07"), [mark(MarkKind::OutputStart, None)]);
    assert_eq!(fresh("\x1b]133;D\x07"), [mark(MarkKind::CommandEnd, None)]);
    assert_eq!(
        fresh("\x1b]133;D;0\x07"),
        [mark(MarkKind::CommandEnd, Some(0))]
    );
    assert_eq!(
        fresh("\x1b]133;D;127\x07"),
        [mark(MarkKind::CommandEnd, Some(127))]
    );
    // 后面的键值参数（`aid=`、`cl=`……）忽略；退出码不是数字就当没有。
    assert_eq!(
        fresh("\x1b]133;A;aid=1;cl=m\x07"),
        [mark(MarkKind::PromptStart, None)]
    );
    assert_eq!(
        fresh("\x1b]133;D;err=x\x07"),
        [mark(MarkKind::CommandEnd, None)]
    );
    assert_eq!(
        fresh("\x1b]133;D;-1\x07"),
        [mark(MarkKind::CommandEnd, Some(-1))]
    );
    // 不认识的字母、空的：不是标记。
    assert_eq!(fresh("\x1b]133;Z\x07\x1b]133;\x07\x1b]133\x07"), []);
    // 一条命令的四个标记按顺序都留着（不互相覆盖）。
    assert_eq!(
        fresh("\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07").len(),
        4
    );
}
