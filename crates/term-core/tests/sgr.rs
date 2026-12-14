//! SGR 全集、下划线样式、光标样式，以及读回属性的 XTREPORTSGR（S4a 规格 6.3）。
//! 每条注明对应的 esctest2 用例或语料段。

use term_core::{Color, CursorShape, RenderCell, TermEngine, Terminal, Underline};

fn term(s: &str) -> Terminal {
    let mut t = Terminal::new(20, 3);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

/// 喂进去，再写一个字，看那个字的属性。
fn cell(s: &str) -> RenderCell {
    let t = term(&format!("{s}x"));
    *t.snapshot().cell(0, 0)
}

fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

/// 第 1 行第 `col` 列（1 起）那一格的 XTREPORTSGR 应答里的参数串。
fn report(t: &mut Terminal, col: u16) -> String {
    let reply = ask(t, &format!("\x1b[1;{col};1;{col}#|"));
    reply
        .strip_prefix("\x1b[")
        .and_then(|s| s.strip_suffix('m'))
        .unwrap_or_else(|| panic!("{reply:?}"))
        .to_string()
}

// esctest2: NonColorSGRTests.test_SGR_Bold / _Dim / _Italics / _Underline / _Blink / _Inverse /
// _Concealed / _CrossedOut / _DoubleUnderline（exerciseVideoAttribute：置位、再复位）
#[test]
fn every_flag_has_its_on_and_off_code() {
    type Get = fn(&RenderCell) -> bool;
    let flags: [(&str, u16, u16, Get); 8] = [
        ("bold", 1, 22, RenderCell::bold),
        ("faint", 2, 22, RenderCell::faint),
        ("italic", 3, 23, RenderCell::italic),
        ("blink", 5, 25, RenderCell::blink),
        ("inverse", 7, 27, RenderCell::inverse),
        ("hidden", 8, 28, RenderCell::hidden),
        ("strike", 9, 29, RenderCell::strike),
        ("overline", 53, 55, RenderCell::overline),
    ];
    for (name, on, off, get) in flags {
        assert!(!get(&cell("")), "{name} default");
        assert!(get(&cell(&format!("\x1b[{on}m"))), "{name} on");
        assert!(!get(&cell(&format!("\x1b[{on}m\x1b[{off}m"))), "{name} off");
        assert!(
            !get(&cell(&format!("\x1b[{on}m\x1b[0m"))),
            "{name} reset by 0"
        );
        assert!(
            !get(&cell(&format!("\x1b[{on}m\x1b[m"))),
            "{name} reset by empty"
        );
    }
    // 22 同时关粗体与淡色；别的关闭码只关自己的。
    let c = cell("\x1b[1;2;3;7m\x1b[22m");
    assert!(!c.bold() && !c.faint() && c.italic() && c.inverse());
    // 快闪（6）当作闪烁。
    assert!(cell("\x1b[6m").blink());
}

// esctest2: NonColorSGRTests.test_SGR_Underline / _DoubleUnderline；Kitty 的下划线样式扩展（`4:x`）
#[test]
fn underline_styles() {
    assert_eq!(cell("").underline(), Underline::None);
    assert_eq!(cell("\x1b[4m").underline(), Underline::Single);
    assert_eq!(cell("\x1b[21m").underline(), Underline::Double);
    assert_eq!(cell("\x1b[4:1m").underline(), Underline::Single);
    assert_eq!(cell("\x1b[4:2m").underline(), Underline::Double);
    assert_eq!(cell("\x1b[4:3m").underline(), Underline::Curly);
    assert_eq!(cell("\x1b[4:4m").underline(), Underline::Dotted);
    assert_eq!(cell("\x1b[4:5m").underline(), Underline::Dashed);
    // 关掉：24、`4:0`、0。
    assert_eq!(cell("\x1b[4:3m\x1b[24m").underline(), Underline::None);
    assert_eq!(cell("\x1b[4:3m\x1b[4:0m").underline(), Underline::None);
    assert_eq!(cell("\x1b[21m\x1b[0m").underline(), Underline::None);
    // 不认识的样式号：当成普通下划线（Kitty 文档的建议）。
    assert_eq!(cell("\x1b[4:9m").underline(), Underline::Single);
    // 后写的盖掉先写的。
    assert_eq!(cell("\x1b[4:3m\x1b[4m").underline(), Underline::Single);
}

// 语料 raw/01-sgr；nvim 的拼写检查波浪线用 58 着色
#[test]
fn underline_colour() {
    assert_eq!(cell("").underline_color(), Color::Default);
    assert_eq!(
        cell("\x1b[58:5:196m").underline_color(),
        Color::Indexed(196)
    );
    assert_eq!(
        cell("\x1b[58;5;196m").underline_color(),
        Color::Indexed(196)
    );
    assert_eq!(
        cell("\x1b[58:2::1:2:3m").underline_color(),
        Color::Rgb(1, 2, 3)
    );
    assert_eq!(
        cell("\x1b[58;2;1;2;3m").underline_color(),
        Color::Rgb(1, 2, 3)
    );
    assert_eq!(
        cell("\x1b[58:5:196m\x1b[59m").underline_color(),
        Color::Default
    );
    assert_eq!(
        cell("\x1b[58:5:196m\x1b[0m").underline_color(),
        Color::Default
    );
    // 下划线颜色不动前景、背景；39 / 49 也不动它。
    let c = cell("\x1b[31;42;58:5:9m\x1b[39;49m");
    assert_eq!(
        (c.fg(), c.bg(), c.underline_color()),
        (Color::Default, Color::Default, Color::Indexed(9))
    );
}

// esctest2: IndexedColorSGRTests.test_SGR_IndexedForeground / _IndexedBackground、
// DirectColorSGRTests.test_SGR_DirectForeground_Default / _Explicit 等
#[test]
fn colours_in_every_spelling() {
    assert_eq!(cell("\x1b[31m").fg(), Color::Indexed(1));
    assert_eq!(cell("\x1b[97m").fg(), Color::Indexed(15));
    assert_eq!(cell("\x1b[44m").bg(), Color::Indexed(4));
    assert_eq!(cell("\x1b[103m").bg(), Color::Indexed(11));
    assert_eq!(cell("\x1b[38;5;200m").fg(), Color::Indexed(200));
    assert_eq!(cell("\x1b[38:5:200m").fg(), Color::Indexed(200));
    assert_eq!(cell("\x1b[48;2;10;20;30m").bg(), Color::Rgb(10, 20, 30));
    // 冒号写法：带色彩空间位（空着或 0）与不带的老写法都认。
    assert_eq!(cell("\x1b[38:2::10:20:30m").fg(), Color::Rgb(10, 20, 30));
    assert_eq!(cell("\x1b[38:2:0:10:20:30m").fg(), Color::Rgb(10, 20, 30));
    assert_eq!(cell("\x1b[38:2:10:20:30m").fg(), Color::Rgb(10, 20, 30));
    assert_eq!(cell("\x1b[31m\x1b[39m").fg(), Color::Default);
    assert_eq!(cell("\x1b[41m\x1b[49m").bg(), Color::Default);
}

#[test]
fn unknown_parameters_do_not_disturb_their_neighbours() {
    // 不认识的参数跳过，前后的照常生效。
    let c = cell("\x1b[1;99;3;4:77:1;7m");
    assert!(c.bold() && c.italic() && c.inverse());
    // 38 后面的类型不认识：只吃掉类型那一个，后面的参数还是独立的 SGR。
    let c = cell("\x1b[38;9;1m");
    assert!(c.bold());
    assert_eq!(c.fg(), Color::Default);
    // 颜色的参数不会被再当成别的 SGR：`38;5;1` 里的 1 不是粗体，`48;2;4;5;7` 里的 4、5、7 也不是。
    assert!(!cell("\x1b[38;5;1m").bold());
    let c = cell("\x1b[48;2;4;5;7m");
    assert!(c.underline() == Underline::None && !c.blink() && !c.inverse());
    // 参数太多（超过解析器的上限）：前面的照常生效，不出错。
    let many = format!("\x1b[1;{}m", vec!["3"; 60].join(";"));
    assert!(cell(&many).bold());
}

// esctest2: SGRTests（AssertCharHasSGR 通过 XTREPORTSGR 读回）；格式见 xterm ctlseqs 的 XTREPORTSGR
#[test]
fn graphic_rendition_can_be_read_back() {
    let mut t =
        term("a\x1b[1;4;31mb\x1b[0;38:5:200;48:2::1:2:3mc\x1b[0;2;3;5;7;8;9;21;97;100md\x1b[0me");
    assert_eq!(report(&mut t, 1), "0");
    assert_eq!(report(&mut t, 2), "0;1;4;31");
    // 256 色与真彩用冒号写法报（esctest2 按这个格式解析）；真彩带着空的色彩空间位。
    assert_eq!(report(&mut t, 3), "0;38:5:200;48:2::1:2:3");
    // 16 色里亮的那一半报成 90–97 / 100–107。
    assert_eq!(report(&mut t, 4), "0;2;3;5;7;8;9;21;97;100");
    assert_eq!(report(&mut t, 5), "0");
}

#[test]
fn rendition_of_a_rectangle_is_what_its_cells_have_in_common() {
    // 第 1–3 列：粗体红、粗体绿、粗体红带下划线。
    let mut t = term("\x1b[1;31ma\x1b[32mb\x1b[31;4mc");
    assert_eq!(ask(&mut t, "\x1b[1;1;1;3#|"), "\x1b[0;1m");
    assert_eq!(ask(&mut t, "\x1b[1;1;1;1#|"), "\x1b[0;1;31m");
    // 省略矩形 = 整屏：后面全是没属性的空格。
    assert_eq!(ask(&mut t, "\x1b[#|"), "\x1b[0m");
    // 空的矩形也答（只有复位）。
    assert_eq!(ask(&mut t, "\x1b[3;1;2;1#|"), "\x1b[0m");
    // 读回不改画笔。
    t.feed(b"d", &mut Vec::new());
    assert_eq!(report(&mut t, 4), "0;1;4;31");
}

// DECSCUSR（`CSI Ps SP q`）：vim / nvim 在插入模式切成竖线光标
#[test]
fn cursor_style() {
    let style = |s: &str| {
        let m = term(s).modes();
        (m.cursor_shape, m.cursor_blink)
    };
    assert_eq!(style(""), (CursorShape::Block, false));
    assert_eq!(style("\x1b[1 q"), (CursorShape::Block, true));
    assert_eq!(style("\x1b[2 q"), (CursorShape::Block, false));
    assert_eq!(style("\x1b[3 q"), (CursorShape::Underline, true));
    assert_eq!(style("\x1b[4 q"), (CursorShape::Underline, false));
    assert_eq!(style("\x1b[5 q"), (CursorShape::Bar, true));
    assert_eq!(style("\x1b[6 q"), (CursorShape::Bar, false));
    // 0 与缺省：回到默认的样子。
    assert_eq!(style("\x1b[5 q\x1b[0 q"), (CursorShape::Block, false));
    assert_eq!(style("\x1b[5 q\x1b[ q"), (CursorShape::Block, false));
    // 不认识的值不动。
    assert_eq!(style("\x1b[5 q\x1b[9 q"), (CursorShape::Bar, true));
    // `?12` 只管闪不闪，不动形状；全复位回到默认。
    assert_eq!(style("\x1b[6 q\x1b[?12h"), (CursorShape::Bar, true));
    assert_eq!(style("\x1b[5 q\x1bc"), (CursorShape::Block, false));
}

#[test]
fn attributes_survive_editing_and_erasing_keeps_only_the_background() {
    // 属性跟着字走：插入、删除、滚动都带着。
    let mut t = term("\x1b[3;4:3;58:5:9mab\x1b[0m\x1b[1;1H\x1b[@");
    let snap = t.snapshot();
    assert!(snap.cell(1, 0).italic());
    assert_eq!(snap.cell(1, 0).underline(), Underline::Curly);
    assert_eq!(snap.cell(1, 0).underline_color(), Color::Indexed(9));
    // 擦出来的空白只留背景色（BCE），别的属性都没有。
    t.feed(b"\x1b[1;3;4;9;53;41;58:5:9m\x1b[2K", &mut Vec::new());
    let c = *t.snapshot().cell(0, 0);
    assert_eq!(c.bg(), Color::Indexed(1));
    assert!(!c.bold() && !c.italic() && !c.strike() && !c.overline());
    assert_eq!(
        (c.underline(), c.underline_color()),
        (Underline::None, Color::Default)
    );
}

#[test]
fn a_colour_group_cut_off_by_the_parameter_limit_is_dropped() {
    // 参数个数到了上限，最后一组冒号参数被截断：不能把剩下的半截当成另一种写法来解释。
    let mut seq = String::from("\x1b[1");
    for _ in 0..26 {
        seq.push_str(";3");
    }
    seq.push_str(";38:2::1:2:3m");
    let c = cell(&seq);
    assert!(c.bold() && c.italic());
    assert_eq!(c.fg(), Color::Default);
}
