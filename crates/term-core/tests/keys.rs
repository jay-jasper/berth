use term_core::keys::{
    Key, KeyEvent, KeyKind, LegacyModes, ModifierKey, Modifiers, encode_legacy, encode_legacy_with,
    encode_paste,
};

fn key(k: Key) -> KeyEvent {
    KeyEvent::new(k, Modifiers::default())
}

fn with(k: Key, shift: bool, alt: bool, ctrl: bool) -> KeyEvent {
    KeyEvent::new(
        k,
        Modifiers {
            shift,
            alt,
            ctrl,
            ..Modifiers::default()
        },
    )
}

#[test]
fn plain_chars_are_utf8() {
    assert_eq!(encode_legacy(&key(Key::Char('a')), false), b"a");
    assert_eq!(encode_legacy(&key(Key::Char('é')), false), "é".as_bytes());
}

#[test]
fn ctrl_and_alt_chars() {
    assert_eq!(
        encode_legacy(&with(Key::Char('c'), false, false, true), false),
        [3]
    );
    assert_eq!(
        encode_legacy(&with(Key::Char('x'), false, true, false), false),
        [0x1b, b'x']
    );
    assert_eq!(
        encode_legacy(&with(Key::Char('a'), false, true, true), false),
        [0x1b, 1]
    );
    assert_eq!(
        encode_legacy(&with(Key::Char(' '), false, false, true), false),
        [0]
    );
}

#[test]
fn editing_keys() {
    assert_eq!(encode_legacy(&key(Key::Enter), false), b"\r");
    assert_eq!(encode_legacy(&key(Key::Tab), false), b"\t");
    assert_eq!(
        encode_legacy(&with(Key::Tab, true, false, false), false),
        b"\x1b[Z"
    );
    assert_eq!(encode_legacy(&key(Key::Backspace), false), [0x7f]);
    assert_eq!(
        encode_legacy(&with(Key::Backspace, false, false, true), false),
        [0x08]
    );
    assert_eq!(encode_legacy(&key(Key::Escape), false), [0x1b]);
}

#[test]
fn alt_prefixes_every_key_without_a_csi_modifier_form() {
    let alt = |k: Key, shift: bool| encode_legacy(&with(k, shift, true, false), false);
    assert_eq!(alt(Key::Enter, false), b"\x1b\r");
    assert_eq!(alt(Key::Backspace, false), b"\x1b\x7f");
    assert_eq!(alt(Key::Tab, false), b"\x1b\t");
    assert_eq!(alt(Key::Tab, true), b"\x1b\x1b[Z");
    assert_eq!(alt(Key::Escape, false), b"\x1b\x1b");
}

#[test]
fn cursor_keys_respect_app_mode_and_modifiers() {
    assert_eq!(encode_legacy(&key(Key::Up), false), b"\x1b[A");
    assert_eq!(encode_legacy(&key(Key::Up), true), b"\x1bOA");
    assert_eq!(
        encode_legacy(&with(Key::Up, false, false, true), true),
        b"\x1b[1;5A"
    );
    assert_eq!(
        encode_legacy(&with(Key::Left, true, true, false), false),
        b"\x1b[1;4D"
    );
    assert_eq!(encode_legacy(&key(Key::Home), false), b"\x1b[H");
    assert_eq!(encode_legacy(&key(Key::End), true), b"\x1bOF");
}

#[test]
fn tilde_keys() {
    assert_eq!(encode_legacy(&key(Key::Delete), false), b"\x1b[3~");
    assert_eq!(
        encode_legacy(&with(Key::Delete, true, false, false), false),
        b"\x1b[3;2~"
    );
    assert_eq!(encode_legacy(&key(Key::PageUp), false), b"\x1b[5~");
    assert_eq!(encode_legacy(&key(Key::Insert), false), b"\x1b[2~");
}

#[test]
fn function_keys() {
    assert_eq!(encode_legacy(&key(Key::F(1)), false), b"\x1bOP");
    assert_eq!(
        encode_legacy(&with(Key::F(4), false, false, true), false),
        b"\x1b[1;5S"
    );
    assert_eq!(encode_legacy(&key(Key::F(5)), false), b"\x1b[15~");
    assert_eq!(encode_legacy(&key(Key::F(12)), false), b"\x1b[24~");
    assert_eq!(encode_legacy(&key(Key::F(13)), false), b"\x1b[25~");
    assert!(encode_legacy(&key(Key::F(21)), false).is_empty());
}

#[test]
fn bracketed_paste_strips_end_marker() {
    assert_eq!(encode_paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
}

#[test]
fn bracketed_paste_strips_end_marker_until_none_remains() {
    // 剥一次会把两段残片拼成新的结束标记。
    assert_eq!(
        encode_paste("a\x1b[20\x1b[201~1~b", true),
        b"\x1b[200~ab\x1b[201~"
    );
    assert_eq!(
        encode_paste("\x1b[\x1b[2\x1b[201~01~201~", true),
        b"\x1b[200~\x1b[201~"
    );
}

#[test]
fn plain_paste_converts_newlines() {
    assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
}

// ---- legacy 编码表（S4a 计划 3）。出处：xterm ctlseqs 的 "PC-Style Function Keys"、
// "VT220-Style Function Keys"、"Alt and Meta Keys"、"modifyOtherKeys"。----

const PLAIN: LegacyModes = LegacyModes {
    app_cursor: false,
    app_keypad: false,
    backarrow_bs: false,
    modify_other_keys: 0,
};

fn enc(ev: &KeyEvent, modes: LegacyModes) -> String {
    String::from_utf8(encode_legacy_with(ev, &modes)).unwrap()
}

fn mods(spec: &str) -> Modifiers {
    Modifiers {
        shift: spec.contains('S'),
        alt: spec.contains('A'),
        ctrl: spec.contains('C'),
        meta: spec.contains('M'),
        ..Modifiers::default()
    }
}

#[test]
fn function_keys_f13_to_f20() {
    for (n, code) in [
        (13, 25),
        (14, 26),
        (15, 28),
        (16, 29),
        (17, 31),
        (18, 32),
        (19, 33),
        (20, 34),
    ] {
        assert_eq!(enc(&key(Key::F(n)), PLAIN), format!("\x1b[{code}~"), "F{n}");
        assert_eq!(
            enc(&KeyEvent::new(Key::F(n), mods("C")), PLAIN),
            format!("\x1b[{code};5~"),
            "Ctrl+F{n}"
        );
    }
}

#[test]
fn modifier_parameter_table() {
    // 参数 = 1 + Shift(1) + Alt(2) + Ctrl(4) + Meta(8)。
    for (spec, param) in [
        ("S", 2),
        ("A", 3),
        ("SA", 4),
        ("C", 5),
        ("SC", 6),
        ("AC", 7),
        ("SAC", 8),
        ("M", 9),
        ("SM", 10),
        ("ACM", 15),
        ("SACM", 16),
    ] {
        assert_eq!(
            enc(&KeyEvent::new(Key::Up, mods(spec)), PLAIN),
            format!("\x1b[1;{param}A"),
            "{spec}"
        );
        assert_eq!(
            enc(&KeyEvent::new(Key::Delete, mods(spec)), PLAIN),
            format!("\x1b[3;{param}~"),
            "{spec}"
        );
        assert_eq!(
            enc(&KeyEvent::new(Key::F(1), mods(spec)), PLAIN),
            format!("\x1b[1;{param}P"),
            "{spec}"
        );
    }
    // Super / Hyper 在 legacy 编码里没有位置：当作没按。
    let sup = Modifiers {
        sup: true,
        hyper: true,
        ..Modifiers::default()
    };
    assert_eq!(enc(&KeyEvent::new(Key::Up, sup), PLAIN), "\x1b[A");
    // CapsLock / NumLock 是状态，不是修饰键。
    let locks = Modifiers {
        caps_lock: true,
        num_lock: true,
        ..Modifiers::default()
    };
    assert_eq!(enc(&KeyEvent::new(Key::F(5), locks), PLAIN), "\x1b[15~");
}

#[test]
fn keypad_in_numeric_and_application_mode() {
    let app = LegacyModes {
        app_keypad: true,
        ..PLAIN
    };
    let table: [(Key, &str, &str); 9] = [
        (Key::KpDigit(0), "0", "\x1bOp"),
        (Key::KpDigit(5), "5", "\x1bOu"),
        (Key::KpDigit(9), "9", "\x1bOy"),
        (Key::KpDecimal, ".", "\x1bOn"),
        (Key::KpDivide, "/", "\x1bOo"),
        (Key::KpMultiply, "*", "\x1bOj"),
        (Key::KpSubtract, "-", "\x1bOm"),
        (Key::KpAdd, "+", "\x1bOk"),
        (Key::KpEnter, "\r", "\x1bOM"),
    ];
    for (k, numeric, application) in table {
        assert_eq!(enc(&key(k), PLAIN), numeric, "{k:?} numeric");
        assert_eq!(enc(&key(k), app), application, "{k:?} application");
    }
    assert_eq!(enc(&key(Key::KpEqual), PLAIN), "=");
    assert_eq!(enc(&key(Key::KpEqual), app), "\x1bOX");
    assert_eq!(enc(&key(Key::KpSeparator), PLAIN), ",");
    assert_eq!(enc(&key(Key::KpSeparator), app), "\x1bOl");
    // 小键盘中间的 5（Begin）：`CSI E`；应用光标键模式下 `SS3 E`；带修饰键回到 CSI。
    let cursor = LegacyModes {
        app_cursor: true,
        ..PLAIN
    };
    assert_eq!(enc(&key(Key::KpBegin), PLAIN), "\x1b[E");
    assert_eq!(enc(&key(Key::KpBegin), cursor), "\x1bOE");
    assert_eq!(
        enc(&KeyEvent::new(Key::KpBegin, mods("S")), cursor),
        "\x1b[1;2E"
    );
    // Meta 和 Alt 一样加 ESC 前缀（xterm 的 metaSendsEscape）。
    assert_eq!(
        enc(&KeyEvent::new(Key::Char('a'), mods("M")), PLAIN),
        "\x1ba"
    );
    assert_eq!(enc(&KeyEvent::new(Key::Enter, mods("M")), PLAIN), "\x1b\r");
    // 数字模式下带 Alt：和主键盘的字符一样加 ESC 前缀。
    assert_eq!(
        enc(&KeyEvent::new(Key::KpDigit(1), mods("A")), PLAIN),
        "\x1b1"
    );
}

#[test]
fn backarrow_key_mode() {
    // DECBKM（`?67`）复位：退格键发 DEL，Ctrl+退格发 BS；置位反过来。
    let bs = LegacyModes {
        backarrow_bs: true,
        ..PLAIN
    };
    assert_eq!(enc(&key(Key::Backspace), PLAIN), "\x7f");
    assert_eq!(
        enc(&KeyEvent::new(Key::Backspace, mods("C")), PLAIN),
        "\x08"
    );
    assert_eq!(enc(&key(Key::Backspace), bs), "\x08");
    assert_eq!(enc(&KeyEvent::new(Key::Backspace, mods("C")), bs), "\x7f");
    assert_eq!(
        enc(&KeyEvent::new(Key::Backspace, mods("A")), bs),
        "\x1b\x08"
    );
}

#[test]
fn modify_other_keys_level_2() {
    // `CSI 27 ; 修饰参数 ; 码点 ~`：带 Ctrl / Alt / Meta 的字符键，和带任何修饰键的 Enter / Tab / 退格 / Esc。
    let m2 = LegacyModes {
        modify_other_keys: 2,
        ..PLAIN
    };
    assert_eq!(
        enc(&KeyEvent::new(Key::Char('a'), mods("C")), m2),
        "\x1b[27;5;97~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Char('A'), mods("SC")), m2),
        "\x1b[27;6;65~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Char('x'), mods("A")), m2),
        "\x1b[27;3;120~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Char('1'), mods("C")), m2),
        "\x1b[27;5;49~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Enter, mods("S")), m2),
        "\x1b[27;2;13~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Enter, mods("C")), m2),
        "\x1b[27;5;13~"
    );
    assert_eq!(enc(&KeyEvent::new(Key::Tab, mods("C")), m2), "\x1b[27;5;9~");
    assert_eq!(
        enc(&KeyEvent::new(Key::Escape, mods("S")), m2),
        "\x1b[27;2;27~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Backspace, mods("C")), m2),
        "\x1b[27;5;127~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Char(' '), mods("S")), m2),
        "\x1b[27;2;32~"
    );
    // 不带修饰键的、只带 Shift 的可打印字符：照常。
    assert_eq!(enc(&key(Key::Char('a')), m2), "a");
    assert_eq!(enc(&KeyEvent::new(Key::Char('A'), mods("S")), m2), "A");
    assert_eq!(enc(&key(Key::Enter), m2), "\r");
    // 功能键、光标键本来就有带修饰参数的写法，不变。
    assert_eq!(enc(&KeyEvent::new(Key::Up, mods("C")), m2), "\x1b[1;5A");
    assert_eq!(enc(&KeyEvent::new(Key::F(5), mods("S")), m2), "\x1b[15;2~");
}

#[test]
fn modify_other_keys_level_1_leaves_the_well_known_keys_alone() {
    let m1 = LegacyModes {
        modify_other_keys: 1,
        ..PLAIN
    };
    // 有传统编码的照旧：Ctrl+字母、Tab、Enter、退格。
    assert_eq!(enc(&KeyEvent::new(Key::Char('a'), mods("C")), m1), "\x01");
    assert_eq!(enc(&KeyEvent::new(Key::Enter, mods("S")), m1), "\r");
    assert_eq!(enc(&KeyEvent::new(Key::Tab, mods("C")), m1), "\t");
    assert_eq!(enc(&KeyEvent::new(Key::Char('x'), mods("A")), m1), "\x1bx");
    // 没有传统编码的 Ctrl 组合：用 CSI 27。
    assert_eq!(
        enc(&KeyEvent::new(Key::Char('1'), mods("C")), m1),
        "\x1b[27;5;49~"
    );
    assert_eq!(
        enc(&KeyEvent::new(Key::Char(','), mods("C")), m1),
        "\x1b[27;5;44~"
    );
}

#[test]
fn releases_and_bare_modifiers_send_nothing_in_legacy() {
    let mut release = key(Key::Char('a'));
    release.kind = KeyKind::Release;
    assert_eq!(enc(&release, PLAIN), "");
    let mut repeat = key(Key::Up);
    repeat.kind = KeyKind::Repeat;
    assert_eq!(enc(&repeat, PLAIN), "\x1b[A");
    for k in [
        Key::Modifier(ModifierKey::LeftShift),
        Key::Modifier(ModifierKey::RightControl),
        Key::Modifier(ModifierKey::LeftSuper),
        Key::CapsLock,
        Key::NumLock,
        Key::ScrollLock,
        Key::PrintScreen,
        Key::Pause,
    ] {
        assert_eq!(enc(&key(k), PLAIN), "", "{k:?}");
    }
    // Menu 键有传统编码（xterm：`CSI 29 ~`）。
    assert_eq!(enc(&key(Key::Menu), PLAIN), "\x1b[29~");
    assert_eq!(
        enc(&KeyEvent::new(Key::Menu, mods("S")), PLAIN),
        "\x1b[29;2~"
    );
}

#[test]
fn terminal_picks_the_modes_itself() {
    use term_core::{TermEngine, Terminal};
    let mut t = Terminal::new(20, 5);
    assert_eq!(t.encode_key(&key(Key::KpDigit(3))), b"3");
    t.feed(b"\x1b=\x1b[?1h\x1b[?67h\x1b[>4;2m", &mut Vec::new());
    assert_eq!(t.encode_key(&key(Key::KpDigit(3))), b"\x1bOs");
    assert_eq!(t.encode_key(&key(Key::Up)), b"\x1bOA");
    assert_eq!(t.encode_key(&key(Key::Backspace)), b"\x08");
    assert_eq!(
        t.encode_key(&KeyEvent::new(Key::Char('a'), mods("C"))),
        b"\x1b[27;5;97~"
    );
    // 退格键模式能查、能复位。
    assert!(t.modes().backarrow_bs);
    t.feed(b"\x1b[?67$p", &mut Vec::new());
    assert_eq!(t.take_replies(), b"\x1b[?67;1$y");
    t.feed(b"\x1bc", &mut Vec::new());
    assert_eq!(t.encode_key(&key(Key::Backspace)), b"\x7f");
}
