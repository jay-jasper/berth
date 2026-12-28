use term_core::attach::{attach_sequence, detach_sequence};
use term_core::{Modes, TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

fn replay(a: &Terminal) -> Terminal {
    let (cols, rows) = a.size();
    let mut b = Terminal::new(cols, rows);
    b.feed(&attach_sequence(a), &mut Vec::new());
    b
}

fn assert_same(a: &Terminal, b: &Terminal) {
    assert_eq!(a.snapshot(), b.snapshot(), "screen differs");
    assert_eq!(a.modes(), b.modes(), "modes differ");
    assert_eq!(a.cursor(), b.cursor(), "cursor differs");
}

#[test]
fn plain_screen_with_colors_round_trips() {
    let mut a = Terminal::new(20, 4);
    feed(
        &mut a,
        "$ ls\r\n\x1b[1;31mred\x1b[0m \x1b[7minv\x1b[0m \x1b[38;5;200mx\x1b[48;2;1;2;3my\x1b[0m\r\n$ ",
    );
    assert_same(&a, &replay(&a));
}

#[test]
fn modes_round_trip() {
    let mut a = Terminal::new(20, 4);
    feed(
        &mut a,
        "\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[>5u\x1b[>4;2m\x1b[?25lhi",
    );
    assert_same(&a, &replay(&a));
}

#[test]
fn alt_screen_round_trips_and_main_survives() {
    let mut a = Terminal::new(20, 4);
    feed(
        &mut a,
        "shell prompt\r\n$ vim\x1b[?1049h\x1b[2;5Hediting\x1b[3;8r\x1b[2;3H",
    );
    let mut b = replay(&a);
    assert_same(&a, &b);
    feed(&mut a, "\x1b[?1049l");
    feed(&mut b, "\x1b[?1049l");
    assert_same(&a, &b);
}

#[test]
fn wide_chars_and_last_column_round_trip() {
    let mut a = Terminal::new(6, 3);
    feed(&mut a, "中文ab\r\nxyzuvw");
    let mut b = replay(&a);
    assert_same(&a, &b);
    // 光标处于待折行状态：下一个字符要换到下一行，两边一致。
    feed(&mut a, "Z");
    feed(&mut b, "Z");
    assert_same(&a, &b);
}

#[test]
fn detach_restores_defaults() {
    let mut a = Terminal::new(20, 4);
    feed(
        &mut a,
        "\x1b[?1049h\x1b[?2004h\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[>1u\x1b[>4;1m\x1b[?25l\x1b[?1h",
    );
    let mut b = replay(&a);
    b.feed(&detach_sequence(&a.modes(), a.size().0), &mut Vec::new());
    assert_eq!(b.modes(), Modes::default());
}

#[test]
fn screen_wide_modes_round_trip() {
    // 插入、换行带回车、关闭自动换行、小键盘、整屏反显、光标闪烁。
    //（原点模式改变光标定位的含义，和光标操作一起测：`origin_mode_round_trips`。）
    let mut a = Terminal::new(20, 6);
    feed(
        &mut a,
        "one\r\ntwo\x1b[2;4r\x1b[4h\x1b[20h\x1b[?7l\x1b=\x1b[?67h\x1b[?5h\x1b[?12h\x1b[2;3H",
    );
    let m = a.modes();
    assert!(m.insert && m.newline && m.autowrap_off && m.backarrow_bs);
    assert!(m.app_keypad && m.reverse_video && m.cursor_blink);
    assert_same(&a, &replay(&a));
}

#[test]
fn detach_restores_the_screen_wide_modes_too() {
    let mut a = Terminal::new(20, 6);
    feed(
        &mut a,
        "\x1b[4h\x1b[20h\x1b[?6h\x1b[?7l\x1b=\x1b[?67h\x1b[?5h\x1b[?12h",
    );
    let mut b = replay(&a);
    b.feed(&detach_sequence(&a.modes(), a.size().0), &mut Vec::new());
    assert_eq!(b.modes(), Modes::default());
}

#[test]
fn origin_mode_round_trips() {
    // 原点模式下光标定位相对滚动区域：attach 最后那次定位要写成相对坐标。
    let mut a = Terminal::new(20, 8);
    feed(&mut a, "one\r\ntwo\r\nthree\x1b[3;6r\x1b[?6h\x1b[2;5Hx");
    assert!(a.modes().origin);
    assert_eq!(a.cursor(), (5, 3));
    assert_same(&a, &replay(&a));
    // 写满最后一列（待换行）时也一样。
    let mut a = Terminal::new(5, 6);
    feed(&mut a, "\x1b[2;4r\x1b[?6h\x1b[2;1Habcde");
    let b = replay(&a);
    assert_same(&a, &b);
    let mut b = b;
    feed(&mut a, "Z");
    feed(&mut b, "Z");
    assert_same(&a, &b);
}

#[test]
fn tab_stops_charsets_and_protection_round_trip() {
    // 自己设的制表位、G0 指定成画线字符、画笔带保护属性、屏幕上有带保护的字。
    let mut a = Terminal::new(30, 4);
    feed(
        &mut a,
        "\x1b[3g\x1b[1;6H\x1bH\x1b[1;21H\x1bH\r\x1b[1\"qkeep\x1b[0\"q gone\r\n\x1b(0\x1b[1\"q",
    );
    assert!(a.modes().custom_tabs);
    let mut b = replay(&a);
    assert_same(&a, &b);
    // 状态看不见，用行为比：接着写画线字符、按制表符、做选择性擦除，两边应该一样。
    for t in [&mut a, &mut b] {
        feed(t, "q\tq\tq\x1b[1;1H\x1b[?2K\x1b[2;1H\x1b[?2K");
    }
    assert_same(&a, &b);
    assert_eq!(a.row_text(0).trim_end(), "keep");
    assert_eq!(a.row_text(1).trim_end(), "─    ─              ─");
}

#[test]
fn detach_puts_tab_stops_and_charsets_back() {
    let mut a = Terminal::new(30, 4);
    feed(&mut a, "\x1b[3g\x1b[1;6H\x1bH\x1b)0\x0e\x1b[1\"q\x1b[2;3H");
    let mut b = replay(&a);
    b.feed(&detach_sequence(&a.modes(), a.size().0), &mut Vec::new());
    assert_eq!(b.modes(), Modes::default());
    // 制表位回到每 8 列，字符集回到 ASCII，保护关了（写下的字能被选择性擦除）。
    feed(&mut b, "\x1b[2;1Hq\tq\tq\x1b[3;1Hgone\x1b[3;1H\x1b[?K");
    assert_eq!(b.row_text(1).trim_end(), "q       q       q");
    assert_eq!(b.row_text(2).trim_end(), "");
    // 而且没有多出来的制表位：变宽之后还是每 8 列。
    b.resize(60, 4);
    feed(&mut b, "\x1b[4;1H\t\t\t\t\tx");
    assert_eq!(b.cursor().0, 41);
    assert!(!b.modes().custom_tabs);
}

#[test]
fn every_attribute_and_the_cursor_style_round_trip() {
    let mut a = Terminal::new(40, 4);
    feed(
        &mut a,
        "\x1b[1mb\x1b[0;2mf\x1b[0;3mi\x1b[0;4mu\x1b[0;21md\x1b[0;4:3;58:5:196mc\x1b[0;4:4mo\x1b[0;4:5;58:2::1:2:3ma\
         \x1b[0;5mk\x1b[0;7mv\x1b[0;8mh\x1b[0;9ms\x1b[0;53mo\x1b[0;38:5:200;48:2::9:8:7mx\x1b[0;97;100my\
         \x1b[0;1;3;4:3mz\x1b[5 q",
    );
    assert_eq!(a.modes().cursor_shape, term_core::CursorShape::Bar);
    assert!(a.modes().cursor_blink);
    let mut b = replay(&a);
    assert_same(&a, &b);
    // 画笔也带过去了：接着写的字两边一样。
    for t in [&mut a, &mut b] {
        feed(t, "more");
    }
    assert_same(&a, &b);
    // 脱离之后光标样式回到默认。
    b.feed(&detach_sequence(&a.modes(), a.size().0), &mut Vec::new());
    assert_eq!(b.modes(), Modes::default());
}

// attach 的重画是发给用户自己的终端的：256 色与真彩用分号写法（最通行）；下划线样式与下划线颜色
// 只有冒号写法；双下划线写成 `4:2`（`21` 在一些终端里是「取消粗体」）。
/// 明说的常亮方块（DECSCUSR 2）与只开了闪烁（`?12`）的默认光标，attach 之后还是那样。
#[test]
fn an_explicit_block_and_a_plain_blink_round_trip() {
    for s in ["\x1b[2 q", "\x1b[1 q", "\x1b[?12h", ""] {
        let mut a = Terminal::new(10, 2);
        feed(&mut a, s);
        let b = replay(&a);
        assert_eq!(a.modes(), b.modes(), "{s:?}");
    }
}

#[test]
fn repaint_uses_the_most_widely_understood_colour_syntax() {
    let mut a = Terminal::new(20, 2);
    feed(&mut a, "\x1b[1;21;38:5:200;48:2::1:2:3;58:5:9mx");
    let bytes = String::from_utf8(attach_sequence(&a)).unwrap();
    assert!(bytes.contains(";38;5;200;48;2;1;2;3"), "{bytes:?}");
    assert!(
        bytes.contains(";4:2") && bytes.contains(";58:5:9"),
        "{bytes:?}"
    );
    assert!(
        !bytes.contains(";21") && !bytes.contains("38:5") && !bytes.contains("48:2"),
        "{bytes:?}"
    );
    assert_same(&a, &replay(&a));
}

/// attach 之后两边喂同样的字节，结果应该一样。
fn same_after(a: &mut Terminal, more: &str) {
    let mut b = replay(a);
    assert_same(a, &b);
    feed(a, more);
    feed(&mut b, more);
    assert_same(a, &b);
}

#[test]
fn the_saved_cursor_slot_is_restored_in_full() {
    // 在备用屏时，主屏保存的光标也要在：回主屏、恢复光标，落在同一处。
    let mut a = Terminal::new(10, 6);
    feed(&mut a, "\x1b[3;3H\x1b7\x1b[?47h\x1b[1;1H");
    same_after(&mut a, "\x1b[?47l\x1b8Z");
    let mut a = Terminal::new(10, 6);
    feed(&mut a, "\x1b[3;3H\x1b[?1049h\x1b[1;1Halt");
    same_after(&mut a, "\x1b[?1049lZ\x1b[6;6H\x1b8Y");
    // 保存时开着原点模式。
    let mut a = Terminal::new(10, 6);
    feed(&mut a, "\x1b[2;4r\x1b[?6h\x1b[2;3H\x1b7\x1b[?6l\x1b[5;5H");
    same_after(&mut a, "\x1b8Z\x1b[1;1HQ");
    // 保存时 G0 是画线字符集。
    let mut a = Terminal::new(10, 6);
    feed(&mut a, "\x1b(0\x1b7\x1b(B\x1b[5;5H");
    same_after(&mut a, "\x1b8q");
    // 保存的位置在左上角、画笔默认，但字符集不是默认的：不能当成「没保存过」。
    let mut a = Terminal::new(10, 6);
    feed(&mut a, "\x1b)0\x0e\x1b7\x0f\x1b[5;5H");
    same_after(&mut a, "\x1b8q");
    // 备用屏自己的保存位置。
    let mut a = Terminal::new(10, 6);
    feed(
        &mut a,
        "\x1b[2;2H\x1b7\x1b[?1049h\x1b[4;4H\x1b[1m\x1b7\x1b[0m\x1b[1;1H",
    );
    same_after(&mut a, "\x1b8A\x1b[?1049l\x1b[6;6H\x1b8B");
}

#[test]
fn hyperlinks_round_trip() {
    let mut a = Terminal::new(30, 4);
    feed(
        &mut a,
        "plain \x1b]8;id=doc;https://example.com/a?b=1&c=2\x1b\\li\x1b[1mnk\x1b[0m\x1b]8;;\x1b\\ \x1b]8;;http://two/\x1b\\x\r\nnext line",
    );
    let mut b = replay(&a);
    assert_same(&a, &b);
    let uri = |t: &Terminal, x: u16, y: u16| {
        let id = t.snapshot().cell(x, y).link();
        t.link(id).map(|l| (l.id.to_string(), l.uri.to_string()))
    };
    for (x, y) in [(0, 0), (6, 0), (9, 0), (10, 0), (11, 0), (0, 1)] {
        assert_eq!(uri(&a, x, y), uri(&b, x, y), "({x},{y})");
    }
    assert_eq!(
        uri(&b, 6, 0).unwrap(),
        (
            "doc".to_string(),
            "https://example.com/a?b=1&c=2".to_string()
        )
    );
    // 开着的链接也带过去：接着写的字两边都属于它。
    for t in [&mut a, &mut b] {
        feed(t, "!");
    }
    assert_eq!(uri(&a, 9, 1), uri(&b, 9, 1));
    assert!(uri(&b, 9, 1).is_some());
}

#[test]
fn left_right_margins_survive_attach_and_are_cleared_on_detach() {
    // 主屏写满，再开边距；光标停在边距里、待换行、开着原点模式；另有一份保存的光标。
    let setup = "AAAAAAAAAAAA\r\nBBBBBBBBBBBB\r\nCCCCCCCCCCCC\
                 \x1b[?69h\x1b[5;9s\x1b[1;3r\x1b[?6h\x1b[2;2H\x1b7\x1b[1;4Hxy";
    for alt in [false, true] {
        let mut a = Terminal::new(12, 4);
        if alt {
            a.feed(b"main\x1b[?1049h", &mut Vec::new());
        }
        a.feed(setup.as_bytes(), &mut Vec::new());
        let mut b = Terminal::new(12, 4);
        b.feed(&attach_sequence(&a), &mut Vec::new());
        assert_eq!(b.modes(), a.modes());
        assert_eq!(b.cursor(), a.cursor());
        // 接着走同样的字节，两边一直一样：折行、边距里的滚动、恢复保存的光标。
        for more in [
            "z",
            "\x1b[3;1H\n",
            "\x1b8Q",
            "\x1b[?69l\x1b[?6l\x1b[4;1Hend",
        ] {
            a.feed(more.as_bytes(), &mut Vec::new());
            b.feed(more.as_bytes(), &mut Vec::new());
            for y in 0..4 {
                assert_eq!(
                    b.row_text(y),
                    a.row_text(y),
                    "alt={alt} after {more:?} row {y}"
                );
            }
            assert_eq!(b.cursor(), a.cursor(), "alt={alt} after {more:?}");
        }
    }
    let mut a = Terminal::new(12, 4);
    a.feed(b"\x1b[?69h\x1b[5;9s\x1b[?45;1045h", &mut Vec::new());
    let mut b = Terminal::new(12, 4);
    b.feed(&attach_sequence(&a), &mut Vec::new());
    assert_eq!(b.modes(), a.modes());
    b.feed(&detach_sequence(&a.modes(), 12), &mut Vec::new());
    assert_eq!(b.modes(), Terminal::new(12, 4).modes());
}

#[test]
fn a_cursor_saved_outside_the_margins_is_replayed_where_it_was() {
    // 终审 M4：原点模式下保存的位置在后来设的左右边距之外。
    let mut a = Terminal::new(8, 2);
    a.feed(b"\x1b[?6h\x1b7\x1b[?69h\x1b[3;6s", &mut Vec::new());
    let mut b = Terminal::new(8, 2);
    b.feed(&attach_sequence(&a), &mut Vec::new());
    for t in [&mut a, &mut b] {
        t.feed(b"\x1b8X", &mut Vec::new());
    }
    assert_eq!((b.row_text(0), b.cursor()), (a.row_text(0), a.cursor()));
}
