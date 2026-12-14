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
    b.feed(&detach_sequence(&a.modes()), &mut Vec::new());
    assert_eq!(b.modes(), Modes::default());
}

#[test]
fn screen_wide_modes_round_trip() {
    // 插入、换行带回车、关闭自动换行、小键盘、整屏反显、光标闪烁。
    //（原点模式改变光标定位的含义，和光标操作一起测：`origin_mode_round_trips`。）
    let mut a = Terminal::new(20, 6);
    feed(
        &mut a,
        "one\r\ntwo\x1b[2;4r\x1b[4h\x1b[20h\x1b[?7l\x1b=\x1b[?5h\x1b[?12h\x1b[2;3H",
    );
    let m = a.modes();
    assert!(m.insert && m.newline && m.autowrap_off);
    assert!(m.app_keypad && m.reverse_video && m.cursor_blink);
    assert_same(&a, &replay(&a));
}

#[test]
fn detach_restores_the_screen_wide_modes_too() {
    let mut a = Terminal::new(20, 6);
    feed(
        &mut a,
        "\x1b[4h\x1b[20h\x1b[?6h\x1b[?7l\x1b=\x1b[?5h\x1b[?12h",
    );
    let mut b = replay(&a);
    b.feed(&detach_sequence(&a.modes()), &mut Vec::new());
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
