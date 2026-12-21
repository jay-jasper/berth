use berth_shell::keys::*;

fn key(code: KeyCode, mods: Mods, text: Option<&str>) -> KeyInput {
    KeyInput {
        code,
        mods,
        text: text.map(str::to_owned),
        repeat: false,
        release: false,
    }
}
const CMD: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: false,
    logo: true,
};
const CTRL_SHIFT: Mods = Mods {
    shift: true,
    ctrl: true,
    alt: false,
    logo: false,
};
const CTRL: Mods = Mods {
    shift: false,
    ctrl: true,
    alt: false,
    logo: false,
};
const NONE: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: false,
    logo: false,
};

fn mac_table() -> ShortcutTable {
    let mut t = ShortcutTable::new(ShortcutStyle::MacCmd);
    t.insert(
        Chord {
            code: KeyCode::Char('t'),
            mods: CMD,
        },
        ShortcutId(1),
    )
    .unwrap();
    t
}

fn pc_table() -> ShortcutTable {
    let mut t = ShortcutTable::new(ShortcutStyle::CtrlShift);
    t.insert(
        Chord {
            code: KeyCode::Char('t'),
            mods: CTRL_SHIFT,
        },
        ShortcutId(1),
    )
    .unwrap();
    t
}

#[test]
fn hit_goes_to_shell_miss_goes_to_terminal() {
    assert_eq!(
        route_key(
            &mac_table(),
            &key(KeyCode::Char('t'), CMD, Some("t")),
            false
        ),
        KeyRoute::Shell(ShortcutId(1))
    );
    assert_eq!(
        route_key(
            &mac_table(),
            &key(KeyCode::Char('u'), CMD, Some("u")),
            false
        ),
        KeyRoute::Terminal
    );
    assert_eq!(
        route_key(
            &pc_table(),
            &key(KeyCode::Char('t'), CTRL_SHIFT, Some("T")),
            false
        ),
        KeyRoute::Shell(ShortcutId(1))
    );
    assert_eq!(
        route_key(&pc_table(), &key(KeyCode::Char('t'), CTRL, None), false),
        KeyRoute::Terminal
    );
}

#[test]
fn composing_routes_everything_to_ime() {
    assert_eq!(
        route_key(&mac_table(), &key(KeyCode::Char('t'), CMD, Some("t")), true),
        KeyRoute::Ime
    );
    assert_eq!(
        route_key(&pc_table(), &key(KeyCode::Enter, NONE, None), true),
        KeyRoute::Ime
    );
}

#[test]
fn terminal_keys_cannot_be_bound() {
    let mut mac = ShortcutTable::new(ShortcutStyle::MacCmd);
    for chord in [
        Chord {
            code: KeyCode::Escape,
            mods: NONE,
        },
        Chord {
            code: KeyCode::Tab,
            mods: NONE,
        },
        Chord {
            code: KeyCode::Tab,
            mods: Mods {
                shift: true,
                ..NONE
            },
        },
        Chord {
            code: KeyCode::Char('c'),
            mods: CTRL,
        },
        Chord {
            code: KeyCode::Char('x'),
            mods: Mods { alt: true, ..NONE },
        },
    ] {
        assert_eq!(
            mac.insert(chord, ShortcutId(9)),
            Err(ShortcutError::ReservedForTerminal(chord))
        );
    }
    let mut pc = ShortcutTable::new(ShortcutStyle::CtrlShift);
    let ctrl_t = Chord {
        code: KeyCode::Char('t'),
        mods: CTRL,
    };
    assert_eq!(
        pc.insert(ctrl_t, ShortcutId(9)),
        Err(ShortcutError::ReservedForTerminal(ctrl_t))
    );
}

#[test]
fn nsh_unbindable_keys_are_refused() {
    let mut pc = ShortcutTable::new(ShortcutStyle::CtrlShift);
    for chord in [
        Chord {
            code: KeyCode::Char('q'),
            mods: CTRL_SHIFT,
        },
        Chord {
            code: KeyCode::F(11),
            mods: CTRL_SHIFT,
        },
    ] {
        assert_eq!(
            pc.insert(chord, ShortcutId(9)),
            Err(ShortcutError::Unbindable(chord))
        );
    }
}

#[test]
fn duplicates_are_refused() {
    let mut t = mac_table();
    let chord = Chord {
        code: KeyCode::Char('t'),
        mods: CMD,
    };
    assert_eq!(
        t.insert(chord, ShortcutId(2)),
        Err(ShortcutError::Duplicate(chord))
    );
}

#[test]
fn altgr_text_goes_to_terminal() {
    // Windows 把 AltGr 报成 Ctrl+Alt；它产生了文字就是在打字，不是快捷键。
    let t = pc_table();
    let altgr = Mods {
        shift: true,
        ctrl: true,
        alt: true,
        logo: false,
    };
    assert_eq!(
        route_key(&t, &key(KeyCode::Char('t'), altgr, Some("ŧ")), false),
        KeyRoute::Terminal
    );
    let altgr_no_shift = Mods {
        shift: false,
        ..altgr
    };
    assert_eq!(
        route_key(
            &t,
            &key(KeyCode::Char('q'), altgr_no_shift, Some("@")),
            false
        ),
        KeyRoute::Terminal
    );
}

#[test]
fn repeat_and_letter_case_do_not_matter_for_lookup() {
    let mut k = key(KeyCode::Char('t'), CMD, Some("T"));
    k.repeat = true;
    assert_eq!(mac_table().lookup(&k), Some(ShortcutId(1)));
}

#[test]
fn composing_keys_go_to_the_ime() {
    for code in [
        KeyCode::Enter,
        KeyCode::Backspace,
        KeyCode::Left,
        KeyCode::Char('a'),
    ] {
        assert_eq!(
            ime_route(&key(code, NONE, None), true, true),
            ImeRoute::Ime,
            "{code:?}"
        );
    }
    assert_eq!(
        ime_route(&key(KeyCode::Char('k'), CMD, Some("k")), true, true),
        ImeRoute::Ime
    );
}

#[test]
fn control_chords_and_special_keys_skip_the_ime() {
    assert_eq!(
        ime_route(&key(KeyCode::Char('c'), CTRL, None), false, true),
        ImeRoute::Raw
    );
    assert_eq!(
        ime_route(&key(KeyCode::Enter, NONE, None), false, true),
        ImeRoute::Raw
    );
    assert_eq!(
        ime_route(&key(KeyCode::F(5), NONE, None), false, true),
        ImeRoute::Raw
    );
}

#[test]
fn typing_goes_through_the_ime() {
    assert_eq!(
        ime_route(&key(KeyCode::Char('n'), NONE, Some("n")), false, true),
        ImeRoute::Ime
    );
}

#[test]
fn option_follows_the_option_as_alt_setting() {
    let opt = Mods { alt: true, ..NONE };
    assert_eq!(
        ime_route(&key(KeyCode::Char('a'), opt, Some("å")), false, true),
        ImeRoute::Raw
    );
    assert_eq!(
        ime_route(&key(KeyCode::Char('a'), opt, Some("å")), false, false),
        ImeRoute::Ime
    );
}

#[test]
fn wheel_accumulates_fractions_and_resets_on_reversal() {
    use berth_shell::keys::WheelAcc;
    let mut w = WheelAcc::default();
    // 三次 0.4 格：第三次才凑够一格。
    assert_eq!(
        [w.steps(4.0, 10.0), w.steps(4.0, 10.0), w.steps(4.0, 10.0)],
        [0, 0, 1]
    );
    // 掉头：之前的零头不算。
    assert_eq!(w.steps(-9.0, 10.0), 0);
    assert_eq!(w.steps(-11.0, 10.0), -2);
    // 一大段位移有上限；坏输入不出事。
    assert_eq!(w.steps(1e9, 1.0), WheelAcc::MAX_STEPS);
    assert_eq!(w.steps(f64::NAN, 1.0), 0);
    assert_eq!(w.steps(5.0, 0.0), 0);
}

#[test]
fn only_forwarded_presses_have_their_release_forwarded() {
    use berth_shell::keys::PressedKeys;
    let mut p = PressedKeys::default();
    // 没见过按下的松开（快捷键吃掉的、输入法吃掉的）：不送。
    assert!(!p.release(KeyCode::Enter));
    p.press(KeyCode::Char('a'));
    p.press(KeyCode::Char('a')); // 长按的重复
    assert!(p.release(KeyCode::Char('a')));
    assert!(!p.release(KeyCode::Char('a')));
    // 失焦之后：之前按着的都作废。
    p.press(KeyCode::Up);
    p.clear();
    assert!(!p.release(KeyCode::Up));
    // 记的数量有上限。
    for n in 0..100u32 {
        p.press(KeyCode::Other(n));
    }
    assert!(!p.release(KeyCode::Other(0)));
    assert!(p.release(KeyCode::Other(99)));
}

/// Ctrl+Shift+Alt 只能加方向键（分屏换栏）；加字母的留给 AltGr 打字。
#[test]
fn alt_is_only_for_arrows_outside_macos() {
    let mut t = ShortcutTable::new(ShortcutStyle::CtrlShift);
    let mods = Mods {
        ctrl: true,
        shift: true,
        alt: true,
        ..Mods::default()
    };
    let left = Chord {
        code: KeyCode::Left,
        mods,
    };
    let letter = Chord {
        code: KeyCode::Char('d'),
        mods,
    };
    assert!(t.insert(left, ShortcutId(1)).is_ok());
    assert!(t.insert(letter, ShortcutId(2)).is_err());
}

/// 来回切换的快捷键按着不放只算一次；别的照常重复。
#[test]
fn a_toggle_ignores_key_repeat() {
    let mut t = mac_table();
    let mut held = key(KeyCode::Char('t'), CMD, None);
    held.repeat = true;
    assert!(!t.ignores(&held, ShortcutId(1)));
    t.once(ShortcutId(1));
    assert!(t.ignores(&held, ShortcutId(1)));
    held.repeat = false;
    assert!(!t.ignores(&held, ShortcutId(1)));
}
