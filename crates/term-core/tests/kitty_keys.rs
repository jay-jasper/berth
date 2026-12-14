use term_core::{TermEngine, Terminal};

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes(), &mut Vec::new());
}

#[test]
fn push_pop_and_set() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u");
    assert_eq!(t.modes().kitty_flags, 1);
    feed(&mut t, "\x1b[>5u\x1b[=2;2u");
    assert_eq!(t.modes().kitty_flags, 7);
    feed(&mut t, "\x1b[=4;3u");
    assert_eq!(t.modes().kitty_flags, 3);
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.modes().kitty_flags, 1);
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.modes().kitty_flags, 0);
}

#[test]
fn query_is_answered() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>5u\x1b[?u");
    assert_eq!(t.take_replies(), b"\x1b[?5u");
}

#[test]
fn main_and_alt_have_separate_stacks() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u\x1b[?1049h");
    assert_eq!(t.modes().kitty_flags, 0);
    feed(&mut t, "\x1b[>8u\x1b[?1049l");
    assert_eq!(t.modes().kitty_flags, 1);
}

#[test]
fn stack_is_bounded_and_pop_is_safe() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, &"\x1b[>3u".repeat(1000));
    feed(&mut t, "\x1b[<99u\x1b[<99u");
    assert_eq!(t.modes().kitty_flags, 0);
    feed(&mut t, &"\x1b[>1u".repeat(20));
    feed(&mut t, &"\x1b[<u".repeat(16));
    assert_eq!(t.modes().kitty_flags, 0, "at most 16 layers were kept");
}

// ---- 编码（S4a 计划 3）。出处：Kitty 键盘协议文档
// https://sw.kovidgoyal.net/kitty/keyboard-protocol/ 的各节与 "Functional key definitions" 表。----

use term_core::keys::{Key, KeyEvent, KeyKind, ModifierKey, Modifiers};

/// 协议的五个标志位。
const DISAMBIGUATE: u32 = 1;
const EVENT_TYPES: u32 = 2;
const ALTERNATES: u32 = 4;
const ALL_KEYS: u32 = 8;
const TEXT: u32 = 16;

/// `mods` 的写法：S(hift) A(lt) C(trl) U(per→super) H(yper) M(eta) L(caps lock) N(um lock)。
fn ev(key: Key, mods: &str) -> KeyEvent {
    KeyEvent::new(
        key,
        Modifiers {
            shift: mods.contains('S'),
            alt: mods.contains('A'),
            ctrl: mods.contains('C'),
            sup: mods.contains('U'),
            hyper: mods.contains('H'),
            meta: mods.contains('M'),
            caps_lock: mods.contains('L'),
            num_lock: mods.contains('N'),
        },
    )
}

fn kind(mut e: KeyEvent, k: KeyKind) -> KeyEvent {
    e.kind = k;
    e
}

fn text(mut e: KeyEvent, c: char) -> KeyEvent {
    e.text = Some(c);
    e
}

/// 把标志压进栈，再编码。
fn enc(flags: u32, e: &KeyEvent) -> String {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, &format!("\x1b[>{flags}u"));
    String::from_utf8(t.encode_key(e)).unwrap()
}

// "Disambiguate escape codes"
#[test]
fn disambiguate_leaves_plain_text_alone() {
    let f = DISAMBIGUATE;
    assert_eq!(enc(f, &ev(Key::Char('a'), "")), "a");
    assert_eq!(enc(f, &ev(Key::Char('A'), "S")), "A");
    assert_eq!(enc(f, &ev(Key::Char('é'), "")), "é");
    // 文字以事件里的为准（布局、死键算出来的）。
    assert_eq!(enc(f, &text(ev(Key::Char('2'), "S"), '@')), "@");
    // 锁定状态不算修饰键：CapsLock 开着打字还是文字。
    assert_eq!(enc(f, &ev(Key::Char('A'), "L")), "A");
    assert_eq!(enc(f, &ev(Key::Char('5'), "N")), "5");
    // Enter、Tab、退格不带修饰键时还是老样子——程序崩了没关掉这个模式，用户还能在 shell 里敲命令。
    assert_eq!(enc(f, &ev(Key::Enter, "")), "\r");
    assert_eq!(enc(f, &ev(Key::Tab, "")), "\t");
    assert_eq!(enc(f, &ev(Key::Backspace, "")), "\x7f");
}

#[test]
fn disambiguate_encodes_what_legacy_cannot_tell_apart() {
    let f = DISAMBIGUATE;
    // Esc 自己。
    assert_eq!(enc(f, &ev(Key::Escape, "")), "\x1b[27u");
    // 带 Ctrl / Alt / Super 等的文字键：键码是不带 Shift 的那个（小写）。
    assert_eq!(enc(f, &ev(Key::Char('a'), "C")), "\x1b[97;5u");
    assert_eq!(enc(f, &ev(Key::Char('a'), "A")), "\x1b[97;3u");
    assert_eq!(enc(f, &ev(Key::Char('A'), "SC")), "\x1b[97;6u");
    assert_eq!(enc(f, &ev(Key::Char('a'), "U")), "\x1b[97;9u");
    assert_eq!(enc(f, &ev(Key::Char('a'), "H")), "\x1b[97;17u");
    assert_eq!(enc(f, &ev(Key::Char('a'), "M")), "\x1b[97;33u");
    assert_eq!(enc(f, &ev(Key::Char('i'), "C")), "\x1b[105;5u");
    assert_eq!(enc(f, &ev(Key::Char(' '), "C")), "\x1b[32;5u");
    // 一旦要用转义码，锁定状态也带上（64、128）。
    assert_eq!(enc(f, &ev(Key::Char('a'), "CL")), "\x1b[97;69u");
    assert_eq!(enc(f, &ev(Key::Char('a'), "CN")), "\x1b[97;133u");
    // Enter、Tab、退格带了修饰键：这正是 agent 的 TUI 要的（Shift+Enter 换行）。
    assert_eq!(enc(f, &ev(Key::Enter, "S")), "\x1b[13;2u");
    assert_eq!(enc(f, &ev(Key::Enter, "C")), "\x1b[13;5u");
    assert_eq!(enc(f, &ev(Key::Enter, "A")), "\x1b[13;3u");
    assert_eq!(enc(f, &ev(Key::Tab, "S")), "\x1b[9;2u");
    assert_eq!(enc(f, &ev(Key::Tab, "C")), "\x1b[9;5u");
    assert_eq!(enc(f, &ev(Key::Backspace, "C")), "\x1b[127;5u");
    assert_eq!(enc(f, &ev(Key::Backspace, "A")), "\x1b[127;3u");
}

// "Functional key definitions"
#[test]
fn functional_keys() {
    let f = DISAMBIGUATE;
    let table: [(Key, &str, &str); 21] = [
        (Key::Up, "\x1b[A", "\x1b[1;5A"),
        (Key::Down, "\x1b[B", "\x1b[1;5B"),
        (Key::Right, "\x1b[C", "\x1b[1;5C"),
        (Key::Left, "\x1b[D", "\x1b[1;5D"),
        (Key::Home, "\x1b[H", "\x1b[1;5H"),
        (Key::End, "\x1b[F", "\x1b[1;5F"),
        (Key::KpBegin, "\x1b[E", "\x1b[1;5E"),
        (Key::Insert, "\x1b[2~", "\x1b[2;5~"),
        (Key::Delete, "\x1b[3~", "\x1b[3;5~"),
        (Key::PageUp, "\x1b[5~", "\x1b[5;5~"),
        (Key::PageDown, "\x1b[6~", "\x1b[6;5~"),
        (Key::F(1), "\x1b[P", "\x1b[1;5P"),
        (Key::F(2), "\x1b[Q", "\x1b[1;5Q"),
        // F3 不能用 `CSI R`（那是光标位置报告的结尾）：用 `13 ~`。
        (Key::F(3), "\x1b[13~", "\x1b[13;5~"),
        (Key::F(4), "\x1b[S", "\x1b[1;5S"),
        (Key::F(5), "\x1b[15~", "\x1b[15;5~"),
        (Key::F(12), "\x1b[24~", "\x1b[24;5~"),
        (Key::F(13), "\x1b[57376u", "\x1b[57376;5u"),
        (Key::F(35), "\x1b[57398u", "\x1b[57398;5u"),
        (Key::PrintScreen, "\x1b[57361u", "\x1b[57361;5u"),
        (Key::Menu, "\x1b[57363u", "\x1b[57363;5u"),
    ];
    for (key, plain, with_ctrl) in table {
        assert_eq!(enc(f, &ev(key, "")), plain, "{key:?}");
        assert_eq!(enc(f, &ev(key, "C")), with_ctrl, "Ctrl+{key:?}");
    }
    // 小键盘的 Enter 有自己的编号，不再和主键盘的混在一起。
    assert_eq!(enc(f, &ev(Key::KpEnter, "")), "\x1b[57414u");
    assert_eq!(enc(f, &ev(Key::KpEnter, "S")), "\x1b[57414;2u");
}

// 文档："all non text keypad keys will be reported as separate keys"——产生文字的小键盘键
// 在没开「全部按键」时仍然是打字（kitty 的 encode_glfw_key_event 先发文字，再谈功能键编码）。
#[test]
fn keypad_keys_that_type_still_type() {
    let f = DISAMBIGUATE;
    let table: [(Key, &str, u32); 9] = [
        (Key::KpDigit(0), "0", 57399),
        (Key::KpDigit(9), "9", 57408),
        (Key::KpDecimal, ".", 57409),
        (Key::KpDivide, "/", 57410),
        (Key::KpMultiply, "*", 57411),
        (Key::KpSubtract, "-", 57412),
        (Key::KpAdd, "+", 57413),
        (Key::KpEqual, "=", 57415),
        (Key::KpSeparator, ",", 57416),
    ];
    for (key, typed, code) in table {
        // 打字：NumLock 开着（小键盘出数字的前提）也一样，不带上锁定位。
        assert_eq!(enc(f, &ev(key, "")), typed, "{key:?}");
        assert_eq!(enc(f, &ev(key, "N")), typed, "{key:?} with NumLock");
        // 事件里带了文字就用它（布局可能把小数点变成逗号）。
        assert_eq!(enc(f, &text(ev(key, ""), 'x')), "x", "{key:?} with text");
        // 带了 Ctrl / Alt 等：用小键盘自己的键码。
        assert_eq!(
            enc(f, &ev(key, "C")),
            format!("\x1b[{code};5u"),
            "Ctrl+{key:?}"
        );
        // 「全部按键」开着：都用键码。
        assert_eq!(
            enc(f | ALL_KEYS, &ev(key, "")),
            format!("\x1b[{code}u"),
            "{key:?} all keys"
        );
        // 松开（开了事件类型）：和主键盘的文字键一样，用键码报。
        assert_eq!(
            enc(f | EVENT_TYPES, &kind(ev(key, ""), KeyKind::Release)),
            format!("\x1b[{code};1:3u"),
            "{key:?} release"
        );
    }
}

// kitty 把三个锁定键也当修饰键看（keys.c 的 is_modifier_key）：没开「全部按键」时它们自己不上报。
#[test]
fn lock_keys_are_reported_only_with_all_keys() {
    for key in [Key::CapsLock, Key::NumLock, Key::ScrollLock] {
        for flags in [
            DISAMBIGUATE,
            DISAMBIGUATE | EVENT_TYPES,
            DISAMBIGUATE | ALTERNATES,
        ] {
            assert_eq!(enc(flags, &ev(key, "")), "", "{key:?} flags {flags}");
            assert_eq!(
                enc(flags, &kind(ev(key, ""), KeyKind::Release)),
                "",
                "{key:?} release"
            );
        }
    }
    let f = DISAMBIGUATE | ALL_KEYS;
    assert_eq!(enc(f, &ev(Key::CapsLock, "L")), "\x1b[57358;65u");
    assert_eq!(enc(f, &ev(Key::ScrollLock, "")), "\x1b[57359u");
    assert_eq!(enc(f, &ev(Key::NumLock, "N")), "\x1b[57360;129u");
    // PrintScreen、Pause、Menu 是普通的功能键，照常上报。
    assert_eq!(enc(DISAMBIGUATE, &ev(Key::Pause, "")), "\x1b[57362u");
}

// 没开「消歧义」也没开「全部按键」（只开了事件类型、备用键或关联文字）：按键还是老办法编码
//（kitty 这时也基本是 legacy；程序几乎总会带上「消歧义」）。
#[test]
fn flags_without_disambiguate_or_all_keys_stay_legacy() {
    for flags in [
        EVENT_TYPES,
        ALTERNATES,
        TEXT,
        EVENT_TYPES | ALTERNATES | TEXT,
    ] {
        assert_eq!(enc(flags, &ev(Key::Escape, "")), "\x1b", "flags {flags}");
        assert_eq!(
            enc(flags, &ev(Key::Char('a'), "C")),
            "\x01",
            "flags {flags}"
        );
        assert_eq!(enc(flags, &ev(Key::Enter, "S")), "\r", "flags {flags}");
        assert_eq!(
            enc(flags, &kind(ev(Key::Up, ""), KeyKind::Release)),
            "",
            "flags {flags}"
        );
    }
    // 这时光标键还认 `?1`。
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?1h\x1b[>4u");
    assert_eq!(t.encode_key(&ev(Key::Up, "")), b"\x1bOA");
}

#[test]
fn enhanced_keys_ignore_the_legacy_cursor_and_keypad_modes() {
    // 开了协议之后光标键不再因为 `?1` 变成 SS3 形式，小键盘也不看 DECKPAM。
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[?1h\x1b=\x1b[>1u");
    assert_eq!(t.encode_key(&ev(Key::Up, "")), b"\x1b[A");
    assert_eq!(t.encode_key(&ev(Key::KpDigit(1), "")), b"1");
    assert_eq!(t.encode_key(&ev(Key::KpEnter, "")), b"\x1b[57414u");
    // 弹掉标志：回到 legacy，模式又起作用。
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.encode_key(&ev(Key::Up, "")), b"\x1bOA");
    assert_eq!(t.encode_key(&ev(Key::KpDigit(1), "")), b"\x1bOq");
}

// "Report event types"
#[test]
fn releases_and_repeats_need_the_event_type_flag() {
    // 没开：松开不上报，重复和按下一样。
    let f = DISAMBIGUATE;
    assert_eq!(enc(f, &kind(ev(Key::Up, ""), KeyKind::Release)), "");
    assert_eq!(enc(f, &kind(ev(Key::Escape, ""), KeyKind::Release)), "");
    assert_eq!(enc(f, &kind(ev(Key::Char('a'), "C"), KeyKind::Release)), "");
    assert_eq!(enc(f, &kind(ev(Key::Up, ""), KeyKind::Repeat)), "\x1b[A");
    // 开了：事件类型写在修饰键字段的冒号后面（2 重复、3 松开）；这时修饰键字段不能省。
    let f = DISAMBIGUATE | EVENT_TYPES;
    assert_eq!(enc(f, &ev(Key::Up, "")), "\x1b[A");
    assert_eq!(
        enc(f, &kind(ev(Key::Up, ""), KeyKind::Repeat)),
        "\x1b[1;1:2A"
    );
    assert_eq!(
        enc(f, &kind(ev(Key::Up, ""), KeyKind::Release)),
        "\x1b[1;1:3A"
    );
    assert_eq!(
        enc(f, &kind(ev(Key::Up, "C"), KeyKind::Release)),
        "\x1b[1;5:3A"
    );
    assert_eq!(
        enc(f, &kind(ev(Key::F(5), ""), KeyKind::Release)),
        "\x1b[15;1:3~"
    );
    assert_eq!(
        enc(f, &kind(ev(Key::Escape, ""), KeyKind::Release)),
        "\x1b[27;1:3u"
    );
    assert_eq!(
        enc(f, &kind(ev(Key::Char('a'), "C"), KeyKind::Repeat)),
        "\x1b[97;5:2u"
    );
    // 文字键：按下、重复还是文字（文字带不了事件类型），松开用转义码报。
    assert_eq!(enc(f, &ev(Key::Char('a'), "")), "a");
    assert_eq!(enc(f, &kind(ev(Key::Char('a'), ""), KeyKind::Repeat)), "a");
    assert_eq!(
        enc(f, &kind(ev(Key::Char('a'), ""), KeyKind::Release)),
        "\x1b[97;1:3u"
    );
    // Enter、Tab、退格没有松开事件（除非「全部按键」也开着）。
    for key in [Key::Enter, Key::Tab, Key::Backspace] {
        assert_eq!(enc(f, &kind(ev(key, ""), KeyKind::Release)), "", "{key:?}");
    }
    let f = f | ALL_KEYS;
    assert_eq!(
        enc(f, &kind(ev(Key::Enter, ""), KeyKind::Release)),
        "\x1b[13;1:3u"
    );
}

// "Report all keys as escape codes"
#[test]
fn all_keys_as_escape_codes() {
    let f = DISAMBIGUATE | ALL_KEYS;
    assert_eq!(enc(f, &ev(Key::Char('a'), "")), "\x1b[97u");
    assert_eq!(enc(f, &ev(Key::Char('A'), "S")), "\x1b[97;2u");
    assert_eq!(enc(f, &ev(Key::Char(' '), "")), "\x1b[32u");
    assert_eq!(enc(f, &ev(Key::Enter, "")), "\x1b[13u");
    assert_eq!(enc(f, &ev(Key::Tab, "")), "\x1b[9u");
    assert_eq!(enc(f, &ev(Key::Backspace, "")), "\x1b[127u");
    // 修饰键自己的按下与松开也上报（按下时修饰键字段里已经有它，松开时已经没有）。
    assert_eq!(
        enc(f, &ev(Key::Modifier(ModifierKey::LeftShift), "S")),
        "\x1b[57441;2u"
    );
    assert_eq!(
        enc(f, &ev(Key::Modifier(ModifierKey::RightControl), "C")),
        "\x1b[57448;5u"
    );
    assert_eq!(
        enc(f, &ev(Key::Modifier(ModifierKey::LeftSuper), "U")),
        "\x1b[57444;9u"
    );
    assert_eq!(
        enc(f, &ev(Key::Modifier(ModifierKey::IsoLevel3Shift), "")),
        "\x1b[57453u"
    );
    let f = f | EVENT_TYPES;
    assert_eq!(
        enc(
            f,
            &kind(
                ev(Key::Modifier(ModifierKey::LeftShift), ""),
                KeyKind::Release
            )
        ),
        "\x1b[57441;1:3u"
    );
    // 没开「全部按键」时修饰键自己不上报。
    assert_eq!(
        enc(
            DISAMBIGUATE | EVENT_TYPES,
            &ev(Key::Modifier(ModifierKey::LeftShift), "S")
        ),
        ""
    );
}

// "Report alternate keys"
#[test]
fn alternate_keys() {
    let shifted = |mut e: KeyEvent, c: char| {
        e.shifted = Some(c);
        e
    };
    let base = |mut e: KeyEvent, c: char| {
        e.base = Some(c);
        e
    };
    let f = DISAMBIGUATE | ALTERNATES | ALL_KEYS;
    // 按着 Shift：键码后面跟上 Shift 之后的那个字符。
    assert_eq!(
        enc(f, &shifted(ev(Key::Char('a'), "S"), 'A')),
        "\x1b[97:65;2u"
    );
    // 没按 Shift 就不报它。
    assert_eq!(enc(f, &shifted(ev(Key::Char('a'), ""), 'A')), "\x1b[97u");
    // 标准布局下的键（和这个键不一样时才报）：西里尔字母 с 在 US 布局的 c 键上。
    assert_eq!(
        enc(f, &base(ev(Key::Char('с'), "C"), 'c')),
        "\x1b[1089::99;5u"
    );
    assert_eq!(
        enc(f, &base(shifted(ev(Key::Char('с'), "S"), 'С'), 'c')),
        "\x1b[1089:1057:99;2u"
    );
    assert_eq!(enc(f, &base(ev(Key::Char('a'), "C"), 'a')), "\x1b[97;5u");
    // 只在用转义码的时候才有地方放：没开「全部按键」时，Shift+a 还是文字。
    let f = DISAMBIGUATE | ALTERNATES;
    assert_eq!(enc(f, &shifted(ev(Key::Char('A'), "S"), 'A')), "A");
    assert_eq!(
        enc(f, &shifted(ev(Key::Char('A'), "SC"), 'A')),
        "\x1b[97:65;6u"
    );
    // 没开这个标志：不报。
    assert_eq!(
        enc(DISAMBIGUATE, &shifted(ev(Key::Char('A'), "SC"), 'A')),
        "\x1b[97;6u"
    );
}

// "Report associated text"
#[test]
fn associated_text() {
    let f = DISAMBIGUATE | ALL_KEYS | TEXT;
    // 没有修饰键时修饰键字段空着：两个分号。
    assert_eq!(enc(f, &text(ev(Key::Char('a'), ""), 'a')), "\x1b[97;;97u");
    assert_eq!(enc(f, &text(ev(Key::Char('A'), "S"), 'A')), "\x1b[97;2;65u");
    assert_eq!(enc(f, &text(ev(Key::Char('2'), "S"), '@')), "\x1b[50;2;64u");
    // 没有文字的键、控制字符：不带文字字段。
    assert_eq!(enc(f, &ev(Key::Enter, "")), "\x1b[13u");
    assert_eq!(enc(f, &ev(Key::Up, "")), "\x1b[A");
    assert_eq!(
        enc(f, &text(ev(Key::Char('a'), "C"), '\u{1}')),
        "\x1b[97;5u"
    );
    // 松开事件不带文字。
    let f = f | EVENT_TYPES;
    assert_eq!(
        enc(
            f,
            &kind(text(ev(Key::Char('a'), ""), 'a'), KeyKind::Release)
        ),
        "\x1b[97;1:3u"
    );
    assert_eq!(
        enc(f, &kind(text(ev(Key::Char('a'), ""), 'a'), KeyKind::Repeat)),
        "\x1b[97;1:2;97u"
    );
}

#[test]
fn each_screen_encodes_with_its_own_flags() {
    let mut t = Terminal::new(10, 2);
    feed(&mut t, "\x1b[>1u\x1b[?1049h");
    // 备用屏的栈是空的：legacy。
    assert_eq!(t.encode_key(&ev(Key::Escape, "")), b"\x1b");
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.encode_key(&ev(Key::Escape, "")), b"\x1b[27u");
    // 全复位清空栈。
    feed(&mut t, "\x1bc");
    assert_eq!(t.encode_key(&ev(Key::Escape, "")), b"\x1b");
}
