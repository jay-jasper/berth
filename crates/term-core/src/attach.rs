//! attach 画面与脱离序列（S1 规格 5.5、5.6）：从终端状态生成字节，让「用户的终端」还原
//! 屏幕与模式；脱离时把它复原。只读终端状态，不改动它。

use std::fmt::Write as _;

use crate::engine::{Modes, MouseEncoding, MouseTracking, TermEngine};
use crate::grid::{CellWidth, Color, Grid, Pen};
use crate::terminal::Terminal;

fn color(out: &mut String, c: Color, base: u8) {
    // base 30（前景）或 40（背景）
    match c {
        Color::Default => {}
        Color::Indexed(n) if n < 8 => {
            let _ = write!(out, ";{}", base + n);
        }
        Color::Indexed(n) if n < 16 => {
            let _ = write!(out, ";{}", base + 60 + n - 8);
        }
        Color::Indexed(n) => {
            let _ = write!(out, ";{};5;{n}", base + 8);
        }
        Color::Rgb(r, g, b) => {
            let _ = write!(out, ";{};2;{r};{g};{b}", base + 8);
        }
    }
}

fn sgr(pen: Pen) -> String {
    let mut s = String::from("\x1b[0");
    if pen.attrs.bold {
        s.push_str(";1");
    }
    if pen.attrs.inverse {
        s.push_str(";7");
    }
    color(&mut s, pen.fg, 30);
    color(&mut s, pen.bg, 40);
    s.push('m');
    s
}

/// 保护属性（DECSCA）：不是 SGR 的一部分，单独开关。SPA 的保护区也恢复成 DECSCA 的
///（两种保护只在「哪一类擦除跳过它」上不同，attach 不区分）。
fn protect(out: &mut String, on: bool) {
    out.push_str(if on { "\x1b[1\"q" } else { "\x1b[0\"q" });
}

fn cup(out: &mut String, x: u16, y: u16) {
    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
}

/// 逐行画出网格：同属性连续格合并成一次 SGR；宽字符尾格跳过；行尾默认属性的空白不写。
/// 非 ASCII 的字素簇之后用 CHA 把列重新对齐：真实终端对某些字符（⚠️ 之类）的宽度判断
/// 可能与 term-core 不同，不对齐的话这一行后面全部错位。
fn paint(out: &mut String, grid: &Grid) {
    let mut cur = Pen::DEFAULT;
    for y in 0..grid.rows() {
        let row = grid.row(y);
        let blank = |c: &crate::grid::Cell| {
            c.width == CellWidth::Narrow && c.text.as_str() == " " && c.pen == Pen::DEFAULT
        };
        let Some(last) = row.iter().rposition(|c| !blank(c)) else {
            continue;
        };
        cup(out, 0, y);
        for (x, cell) in row[..=last].iter().enumerate() {
            if cell.width == CellWidth::WideTail {
                continue;
            }
            if cell.pen != cur {
                out.push_str(&sgr(cell.pen));
                if cell.pen.attrs.protected != cur.attrs.protected {
                    protect(out, cell.pen.attrs.protected);
                }
                cur = cell.pen;
            }
            let text = cell.text.as_str();
            out.push_str(text);
            let ascii = text.len() == 1 && text.as_bytes()[0] < 0x80;
            let next = x + if cell.width == CellWidth::WideHead {
                2
            } else {
                1
            };
            if !ascii && next <= last {
                let _ = write!(out, "\x1b[{}G", next + 1);
            }
        }
    }
    out.push_str("\x1b[0m");
    if cur.attrs.protected {
        protect(out, false);
    }
}

/// 生成 attach 画面。前提：目标终端的尺寸等于 `t.size()`（调用方先把 pane 改成 attach 端的
/// 尺寸再生成），否则每行都会折行、底部滚动。末尾附上解析器里还没走完的字节，后续的实时字节
/// 在目标终端里接成完整的序列。
pub fn attach_sequence(t: &Terminal) -> Vec<u8> {
    let s = &t.screen;
    let (cols, rows) = t.size();
    let (kitty_main, kitty_alt) = s.kitty_tops();
    let mut out = String::from("\x1b[0m\x1b[r\x1b[H\x1b[2J");
    paint(&mut out, s.main_grid());
    if kitty_main != 0 {
        let _ = write!(out, "\x1b[>{kitty_main}u");
    }
    if s.alt {
        // `?1049h` 会保存当前光标与画笔：先摆成主屏当时的样子，离开备用屏后才对得上。
        if let Some((x, y, pen)) = s.alt_saved_state() {
            cup(&mut out, x, y);
            out.push_str(&sgr(pen));
        }
        out.push_str("\x1b[?1049h\x1b[0m\x1b[H\x1b[2J");
        paint(&mut out, &s.grid);
        if kitty_alt != 0 {
            let _ = write!(out, "\x1b[>{kitty_alt}u");
        }
    }
    // 制表位（两个屏共用）：程序自己设过才恢复。
    if !s.tabs.is_default() {
        out.push_str("\x1b[3g");
        for x in s.tabs.columns() {
            cup(&mut out, x, 0);
            out.push_str("\x1bH");
        }
    }
    let (top, bottom) = s.scroll_region();
    if top != 0 || bottom != rows - 1 {
        let _ = write!(out, "\x1b[{};{}r", top + 1, bottom + 1);
    }
    let m = t.modes();
    if m.app_cursor {
        out.push_str("\x1b[?1h");
    }
    if m.bracketed_paste {
        out.push_str("\x1b[?2004h");
    }
    match m.mouse {
        MouseTracking::Off => {}
        MouseTracking::Normal => out.push_str("\x1b[?1000h"),
        MouseTracking::Button => out.push_str("\x1b[?1002h"),
        MouseTracking::Any => out.push_str("\x1b[?1003h"),
    }
    match m.mouse_encoding {
        MouseEncoding::Default => {}
        MouseEncoding::Sgr => out.push_str("\x1b[?1006h"),
        MouseEncoding::Urxvt => out.push_str("\x1b[?1015h"),
    }
    if m.focus_reporting {
        out.push_str("\x1b[?1004h");
    }
    if m.modify_other_keys != 0 {
        let _ = write!(out, "\x1b[>4;{}m", m.modify_other_keys);
    }
    if m.app_keypad {
        out.push_str("\x1b=");
    }
    if m.reverse_video {
        out.push_str("\x1b[?5h");
    }
    if m.cursor_blink {
        out.push_str("\x1b[?12h");
    }
    if m.newline {
        out.push_str("\x1b[20h");
    }
    // DECSC（`ESC 7`）保存的位置：进度条之类的程序靠它在原处刷新。
    let (sx, sy, spen) = s.saved_cursor();
    if (sx, sy, spen) != (0, 0, Pen::DEFAULT) {
        cup(&mut out, sx, sy);
        out.push_str(&sgr(spen));
        if spen.attrs.protected {
            protect(&mut out, true);
        }
        out.push_str("\x1b7");
        if spen.attrs.protected {
            protect(&mut out, false);
        }
    }
    // 原点模式改变光标定位的含义（相对滚动区域）：上面的定位都是绝对的，放在它们之后；
    // 置位会把光标移到原点，所以放在最后的光标定位之前，那一次定位按相对坐标写。
    if m.origin {
        out.push_str("\x1b[?6h");
    }
    let place = |out: &mut String, x: u16, y: u16| {
        cup(out, x, if m.origin { y.saturating_sub(top) } else { y });
    };
    // 光标：待折行状态（刚写满最后一列）要靠重写最后一格来恢复；最后一格是宽字符的
    // 尾格时重写它的头格。
    let (x, y) = t.cursor();
    let row = s.grid.row(y);
    let last_col = usize::from(cols - 1);
    let rewrite = if s.wrap_pending() && x == cols - 1 {
        match row.get(last_col) {
            Some(c) if c.width == CellWidth::Narrow => Some((cols - 1, *c)),
            Some(c) if c.width == CellWidth::WideTail && cols >= 2 => {
                row.get(last_col - 1).map(|head| (cols - 2, *head))
            }
            _ => None,
        }
    } else {
        None
    };
    match rewrite {
        Some((cx, cell)) => {
            place(&mut out, cx, y);
            out.push_str(&sgr(cell.pen));
            out.push_str(cell.text.as_str());
        }
        None => place(&mut out, x, y),
    }
    // 这两个改变「写字」的含义，放在所有重画之后。
    if m.autowrap_off {
        out.push_str("\x1b[?7l");
    }
    if m.insert {
        out.push_str("\x1b[4h");
    }
    if m.cursor_hidden {
        out.push_str("\x1b[?25l");
    }
    out.push_str(&sgr(s.pen()));
    if s.pen().attrs.protected {
        protect(&mut out, true);
    }
    // 字符集放在最后：上面重画用的都是 Unicode 字符本身，但 ASCII 的字在画线字符集下会变样。
    let (slots, active) = s.charsets();
    for (slot, intro) in slots.iter().zip(["\x1b(", "\x1b)", "\x1b*", "\x1b+"]) {
        if *slot == crate::charset::Charset::DecSpecial {
            out.push_str(intro);
            out.push('0');
        }
    }
    out.push_str(match active {
        1 => "\x0e",
        2 => "\x1bn",
        3 => "\x1bo",
        _ => "",
    });
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(t.pending_bytes());
    bytes
}

/// 脱离序列。`cols` 是终端的宽度（恢复默认的制表位要用）。
/// Kitty 键盘标志：attach 可能在主屏、备用屏各压过一层，透传期间程序还可能压更多，
/// 所以两个屏的栈都弹空（前台程序运行时 shell 的栈本应为空）。
pub fn detach_sequence(m: &Modes, cols: u16) -> Vec<u8> {
    let mut out = String::new();
    if m.alt_screen {
        out.push_str("\x1b[<16u\x1b[?1049l");
    }
    out.push_str("\x1b[<16u");
    out.push_str("\x1b[?2004l\x1b[?1l");
    out.push_str("\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1015l");
    out.push_str("\x1b[?1004l");
    out.push_str("\x1b[4l\x1b[20l\x1b[?6l\x1b[?7h\x1b>\x1b[?5l\x1b[?12l");
    out.push_str("\x1b(B\x1b)B\x1b*B\x1b+B\x0f\x1b[0\"q");
    if m.custom_tabs {
        // 制表位回到每 8 列（光标会被挪动；下面的 `CSI r` 本来也要把它移回原点）。
        out.push_str("\x1b[3g");
        for x in (0..cols).step_by(8) {
            let _ = write!(out, "\x1b[{}G\x1bH", x + 1);
        }
    }
    out.push_str("\x1b[>4m\x1b[?25h\x1b[r\x1b[0m");
    out.into_bytes()
}
