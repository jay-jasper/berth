//! attach 画面与脱离序列（S1 规格 5.5、5.6）：从终端状态生成字节，让「用户的终端」还原
//! 屏幕与模式；脱离时把它复原。只读终端状态，不改动它。

use std::fmt::Write as _;

use crate::charset::{Charset, Charsets};
use crate::engine::{CursorShape, Modes, MouseEncoding, MouseTracking, TermEngine};
use crate::grid::{Attrs, CellWidth, Grid, Pen};
use crate::links::LinkTable;
use crate::screen::SavedCursor;
use crate::terminal::Terminal;

/// 把画笔设成 `pen` 的 SGR：先复位，再列出不在默认值上的属性（`sgr::params_of`）。
fn sgr(pen: Pen) -> String {
    let params = crate::sgr::params_of(&pen, crate::sgr::Dialect::Repaint);
    format!("\x1b[{params}m")
}

/// 把四个字符集槽与锁定的槽设成给定的样子（都是默认值时什么也不写）。
fn charsets(out: &mut String, (slots, active): ([Charset; 4], u8)) {
    for (slot, intro) in slots.iter().zip(["\x1b(", "\x1b)", "\x1b*", "\x1b+"]) {
        if *slot == Charset::DecSpecial {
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
}

/// 把终端摆成一份保存的光标当时的样子——字符集、原点模式、位置、画笔、保护——
/// 好让紧接着的 `ESC 7`（或 `?1049h`）把它原样存下来。之后用 `unpose` 收拾。
/// 前提：边距已经设好（原点模式下的定位相对它们），左、上边距是 (`left`, `top`)。
fn pose(out: &mut String, saved: &SavedCursor, (left, top): (u16, u16)) {
    charsets(out, saved.charsets.state());
    if saved.origin {
        out.push_str("\x1b[?6h");
    }
    let (x, y) = if saved.origin {
        (saved.x.saturating_sub(left), saved.y.saturating_sub(top))
    } else {
        (saved.x, saved.y)
    };
    cup(out, x, y);
    out.push_str(&sgr(saved.pen));
    if saved.pen.attrs.has(Attrs::PROTECTED) {
        protect(out, true);
    }
}

fn unpose(out: &mut String, saved: &SavedCursor) {
    if saved.pen.attrs.has(Attrs::PROTECTED) {
        protect(out, false);
    }
    if saved.origin {
        out.push_str("\x1b[?6l");
    }
    if saved.charsets != Charsets::DEFAULT {
        out.push_str("\x1b(B\x1b)B\x1b*B\x1b+B\x0f");
    }
    out.push_str("\x1b[0m");
}

/// 保护属性（DECSCA）：不是 SGR 的一部分，单独开关。SPA 的保护区也恢复成 DECSCA 的
///（两种保护只在「哪一类擦除跳过它」上不同，attach 不区分）。
fn protect(out: &mut String, on: bool) {
    out.push_str(if on { "\x1b[1\"q" } else { "\x1b[0\"q" });
}

/// 左右边距（pane 没开 `?69` 时什么都不写）。设边距会把光标移到原点。
fn lr_margins(out: &mut String, margins: Option<(u16, u16)>) {
    if let Some((left, right)) = margins {
        let _ = write!(out, "\x1b[?69h\x1b[{};{}s", left + 1, right + 1);
    }
}

fn cup(out: &mut String, x: u16, y: u16) {
    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
}

/// 逐行画出网格：同属性连续格合并成一次 SGR；宽字符尾格跳过；行尾默认属性的空白不写。
/// 非 ASCII 的字素簇之后用 CHA 把列重新对齐：真实终端对某些字符（⚠️ 之类）的宽度判断
/// 可能与 term-core 不同，不对齐的话这一行后面全部错位。
/// 打开编号为 `link` 的超链接（0 = 关闭）。
fn hyperlink(out: &mut String, links: &LinkTable, link: u16) {
    match links.get(link) {
        Some(l) if l.id.is_empty() => {
            let _ = write!(out, "\x1b]8;;{}\x1b\\", l.uri);
        }
        Some(l) => {
            let _ = write!(out, "\x1b]8;id={};{}\x1b\\", l.id, l.uri);
        }
        None => out.push_str("\x1b]8;;\x1b\\"),
    }
}

fn paint(out: &mut String, grid: &Grid, links: &LinkTable) {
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
                if cell.pen.link != cur.link {
                    hyperlink(out, links, cell.pen.link);
                }
                let protected = cell.pen.attrs.has(Attrs::PROTECTED);
                if protected != cur.attrs.has(Attrs::PROTECTED) {
                    protect(out, protected);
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
    if cur.attrs.has(Attrs::PROTECTED) {
        protect(out, false);
    }
    if cur.link != 0 {
        hyperlink(out, links, 0);
    }
}

/// 生成 attach 画面。前提：目标终端的尺寸等于 `t.size()`（调用方先把 pane 改成 attach 端的
/// 尺寸再生成），否则每行都会折行、底部滚动。末尾附上解析器里还没走完的字节，后续的实时字节
/// 在目标终端里接成完整的序列。
pub fn attach_sequence(t: &Terminal) -> Vec<u8> {
    let s = &t.screen;
    let (_, rows) = t.size();
    let (kitty_main, kitty_alt) = s.kitty_tops();
    let mut out = String::from("\x1b[0m\x1b[?69l\x1b[r\x1b[H\x1b[2J");
    // 重画之前先把「一个簇占几格」对齐成 pane 里的算法（开或关都明说：外层终端的默认值不一定是关）。
    // 不然 pane 里占一格的 ZWJ 序列在外层会按码点摊开，画到下一格、下一行去。
    out.push_str(if s.graphemes {
        "\x1b[?2027h"
    } else {
        "\x1b[?2027l"
    });
    // 重画期间关掉自动换行：外层终端对某个字的宽度有不同看法时（不认 2027、Unicode 版本不同），
    // 多出来的只会压在行尾，不会折到下一行、把屏幕顶上去。画完再打开，下面按 pane 的状态设。
    out.push_str("\x1b[?7l");
    paint(&mut out, s.main_grid(), &s.links);
    if kitty_main != 0 {
        let _ = write!(out, "\x1b[>{kitty_main}u");
    }
    // 制表位与滚动区域是两个屏共用的，先设好（下面摆放保存的光标要用到上边距）。
    // 重画用的都是绝对定位，不受它们影响。
    // 只改屏幕上与默认不同的那几列（设一个，或清掉那一个）。不用 `CSI 3 g`：它会把屏幕宽度之外的
    // 制表位也清掉，那些列我们够不着、恢复不了——用户的终端以后变宽时就没有制表位了。
    for (x, stop) in s.tabs.changed() {
        cup(&mut out, x, 0);
        out.push_str(if stop { "\x1bH" } else { "\x1b[g" });
    }
    let (top, bottom) = s.scroll_region();
    if top != 0 || bottom != rows - 1 {
        let _ = write!(out, "\x1b[{};{}r", top + 1, bottom + 1);
    }
    // 左右边距也是两个屏共用的。只在摆光标时开着：重画从行首往右写，开着时会停在右边距上。
    let margins = s.lr_margins();
    lr_margins(&mut out, margins);
    let origin = (margins.map_or(0, |(left, _)| left), top);
    // DECSC 保存的光标，主屏、备用屏各一份。进度条之类的程序靠它在原处刷新；
    // 在备用屏时，主屏的那份还是 `?1049l` 要回到的位置。
    let (main_saved, alt_saved) = s.saved_cursors();
    if s.alt {
        // `?1049h` 自己会保存光标（存进主屏的那一份）：先摆成那份的样子再进去。
        pose(&mut out, &main_saved, origin);
        out.push_str("\x1b[?1049h");
        unpose(&mut out, &main_saved);
        if margins.is_some() {
            out.push_str("\x1b[?69l");
        }
        out.push_str("\x1b[H\x1b[2J");
        paint(&mut out, &s.grid, &s.links);
        lr_margins(&mut out, margins);
        if kitty_alt != 0 {
            let _ = write!(out, "\x1b[>{kitty_alt}u");
        }
    }
    out.push_str("\x1b[?7h");
    // 当前屏的那一份。（不在备用屏时，备用屏的那份不恢复：进备用屏的程序几乎都会重新保存。）
    let current = if s.alt { alt_saved } else { main_saved };
    if current != SavedCursor::HOME {
        pose(&mut out, &current, origin);
        out.push_str("\x1b7");
        unpose(&mut out, &current);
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
    if m.backarrow_bs {
        out.push_str("\x1b[?67h");
    }
    if m.reverse_video {
        out.push_str("\x1b[?5h");
    }
    // 光标样式：DECSCUSR 一次定下形状与闪不闪（`?12` 单独开的闪烁也并在这里）。
    if m.cursor_shape != CursorShape::Block || m.cursor_blink {
        let base = match m.cursor_shape {
            CursorShape::Block => 1,
            CursorShape::Underline => 3,
            CursorShape::Bar => 5,
        };
        let _ = write!(out, "\x1b[{} q", base + u8::from(!m.cursor_blink));
    }
    if m.newline {
        out.push_str("\x1b[20h");
    }
    // 原点模式改变光标定位的含义（相对滚动区域）：上面的定位都是绝对的，放在它们之后；
    // 置位会把光标移到原点，所以放在最后的光标定位之前，那一次定位按相对坐标写。
    if m.origin {
        out.push_str("\x1b[?6h");
    }
    let place = |out: &mut String, x: u16, y: u16| {
        if m.origin {
            cup(out, x.saturating_sub(origin.0), y.saturating_sub(origin.1));
        } else {
            cup(out, x, y);
        }
    };
    // 光标：待折行状态（刚写满最后一列或右边距）要靠重写那一格来恢复；那一格是宽字符的
    // 尾格时重写它的头格。
    let (x, y) = t.cursor();
    let row = s.grid.row(y);
    let rewrite = if s.wrap_pending() && x == s.right_limit() {
        match row.get(usize::from(x)) {
            Some(c) if c.width == CellWidth::Narrow => Some((x, *c)),
            Some(c) if c.width == CellWidth::WideTail && x >= 1 => {
                row.get(usize::from(x - 1)).map(|head| (x - 1, *head))
            }
            _ => None,
        }
    } else {
        None
    };
    // 这一格是由几个各自占格的码点拼成的簇（只有模式 2027 下才有）：不重写。外层终端要是不认
    // 2027，重写时第二个码点就会折行、在最后一行上把屏幕顶上去。代价是外层终端里少了「待换行」
    // 这个状态（下一个字压在最后一列上而不是折行），比滚乱一屏轻得多。
    let rewrite = rewrite.filter(|(_, cell)| {
        cell.text
            .as_str()
            .chars()
            .filter(|c| !crate::width::is_zero_width(*c))
            .count()
            <= 1
    });
    match rewrite {
        Some((cx, cell)) => {
            place(&mut out, cx, y);
            out.push_str(&sgr(cell.pen));
            out.push_str(cell.text.as_str());
        }
        None => place(&mut out, x, y),
    }
    if m.reverse_wrap {
        out.push_str("\x1b[?45h");
    }
    if m.reverse_wrap_ext {
        out.push_str("\x1b[?1045h");
    }
    if s.rect_extent != 0 {
        let _ = write!(out, "\x1b[{}*x", s.rect_extent);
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
    if s.pen().attrs.has(Attrs::PROTECTED) {
        protect(&mut out, true);
    }
    // 开着的超链接：接着写的字属于它。
    if s.pen().link != 0 {
        hyperlink(&mut out, &s.links, s.pen().link);
    }
    // 字符集放在最后：上面重画用的都是 Unicode 字符本身，但 ASCII 的字在画线字符集下会变样。
    charsets(&mut out, s.charsets());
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
    out.push_str("\x1b[?2004l\x1b[?1l\x1b[?2027l\x1b[?69l\x1b[?45l\x1b[?1045l\x1b[0*x");
    out.push_str("\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1015l");
    out.push_str("\x1b[?1004l");
    out.push_str("\x1b[4l\x1b[20l\x1b[?6l\x1b[?7h\x1b>\x1b[?67l\x1b[?5l\x1b[?12l\x1b[0 q");
    out.push_str("\x1b(B\x1b)B\x1b*B\x1b+B\x0f\x1b[0\"q\x1b]8;;\x1b\\");
    if m.custom_tabs {
        // 制表位回到每 8 列：屏幕上逐列设一个或清掉那一个（宽度之外的没动过，见 attach）。
        // 光标会被挪动；下面的 `CSI r` 本来也要把它移回原点。
        for x in 0..cols {
            let stop = crate::tabs::TabStops::is_default_stop(x);
            let _ = write!(
                out,
                "\x1b[{}G{}",
                x + 1,
                if stop { "\x1bH" } else { "\x1b[g" }
            );
        }
    }
    out.push_str("\x1b[>4m\x1b[?25h\x1b[r\x1b[0m");
    out.into_bytes()
}
