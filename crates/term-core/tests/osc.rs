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
