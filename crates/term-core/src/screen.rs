//! 屏幕语义：实现 Perform，处理 P0a 需要的 C0、ESC、CSI、SGR、OSC 子集。

use crate::engine::{MouseEncoding, MouseTracking, TermEvent};
use crate::grid::{CellWidth, Color, Grid, Pen};
use crate::parser::{Params, Perform};
use crate::width::{is_wide, is_zero_width};

/// Kitty 键盘标志栈的深度上限；超出时丢弃最老的一层。
const KITTY_STACK_MAX: usize = 16;

/// 未被取走的应答最多缓冲这么多字节；放不下的应答整条丢弃。
const MAX_REPLY_BYTES: usize = 4096;

#[derive(Clone, Copy)]
struct SavedCursor {
    x: u16,
    y: u16,
    pen: Pen,
    wrap_pending: bool,
}

pub(crate) struct Screen {
    /// 当前显示的网格（主屏或备用屏）。
    pub grid: Grid,
    /// 另一套网格：在备用屏时这里是主屏，反之是备用屏。
    other: Grid,
    /// 当前在备用屏。
    pub alt: bool,
    /// `?1049h` 时保存的主屏光标。
    alt_saved: Option<SavedCursor>,
    pub x: u16,
    pub y: u16,
    pub cursor_visible: bool,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub mouse: MouseTracking,
    pub mouse_encoding: MouseEncoding,
    pub focus_reporting: bool,
    pub synchronized_output: bool,
    /// DEC 2026 结束（从开到关）的次数：一块输出里「结束又开始」也能被看出来。
    pub sync_ends: u64,
    pub modify_other_keys: u8,
    /// Kitty 键盘标志栈：主屏、备用屏各一个（Kitty 协议规定）。
    kitty_main: Vec<u32>,
    kitty_alt: Vec<u32>,
    pub replies: Vec<u8>,
    pub events: Vec<TermEvent>,
    /// OSC 7501 记录表（属于终端，不属于屏幕：主 / 备用屏切换不影响）。
    pub status: crate::status::StatusTable,
    pub dirty: Vec<bool>,
    wrap_pending: bool,
    pen: Pen,
    saved: SavedCursor,
    scroll_top: u16,
    scroll_bottom: u16,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        Screen {
            grid: Grid::new(cols, rows),
            other: Grid::new(cols, rows),
            alt: false,
            alt_saved: None,
            x: 0,
            y: 0,
            cursor_visible: true,
            app_cursor: false,
            bracketed_paste: false,
            mouse: MouseTracking::Off,
            mouse_encoding: MouseEncoding::Default,
            focus_reporting: false,
            synchronized_output: false,
            sync_ends: 0,
            modify_other_keys: 0,
            kitty_main: Vec::new(),
            kitty_alt: Vec::new(),
            replies: Vec::new(),
            status: crate::status::StatusTable::new(),
            events: Vec::new(),
            dirty: vec![true; rows as usize],
            wrap_pending: false,
            pen: Pen::DEFAULT,
            saved: SavedCursor {
                x: 0,
                y: 0,
                pen: Pen::DEFAULT,
                wrap_pending: false,
            },
            scroll_top: 0,
            scroll_bottom: rows - 1,
        }
    }

    fn cols(&self) -> u16 {
        self.grid.cols()
    }

    fn rows(&self) -> u16 {
        self.grid.rows()
    }

    fn mark(&mut self, y: u16) {
        if let Some(d) = self.dirty.get_mut(y as usize) {
            *d = true;
        }
    }

    fn mark_rows(&mut self, top: u16, bottom: u16) {
        for y in top..=bottom {
            self.mark(y);
        }
    }

    fn mark_all(&mut self) {
        self.dirty.iter_mut().for_each(|d| *d = true);
    }

    fn move_to(&mut self, x: u16, y: u16) {
        self.mark(self.y);
        self.x = x.min(self.cols() - 1);
        self.y = y.min(self.rows() - 1);
        self.wrap_pending = false;
        self.mark(self.y);
    }

    /// 把 [top, scroll_bottom] 上滚 n 行（LF、SU、DL 共用）。
    fn scroll_up(&mut self, top: u16, n: u16) {
        let bottom = self.scroll_bottom;
        self.grid.scroll_up(top, bottom, n, self.pen);
        self.mark_rows(top, bottom);
    }

    /// 把 [top, scroll_bottom] 下滚 n 行（RI、SD、IL 共用）。
    fn scroll_down(&mut self, top: u16, n: u16) {
        let bottom = self.scroll_bottom;
        self.grid.scroll_down(top, bottom, n, self.pen);
        self.mark_rows(top, bottom);
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_bottom {
            self.scroll_up(self.scroll_top, 1);
        } else if self.y < self.rows() - 1 {
            self.move_to(self.x, self.y + 1);
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_top {
            self.scroll_down(self.scroll_top, 1);
        } else if self.y > 0 {
            self.move_to(self.x, self.y - 1);
        }
    }

    fn in_scroll_region(&self) -> bool {
        (self.scroll_top..=self.scroll_bottom).contains(&self.y)
    }

    /// IL：在光标行插入 n 个空行；光标回到行首（DEC STD 070，xterm 同）。
    fn insert_lines(&mut self, n: u16) {
        if self.in_scroll_region() {
            self.scroll_down(self.y, n);
            self.move_to(0, self.y);
        }
    }

    /// DL：删除光标行起的 n 行；光标回到行首。
    fn delete_lines(&mut self, n: u16) {
        if self.in_scroll_region() {
            self.scroll_up(self.y, n);
            self.move_to(0, self.y);
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.y >= rows {
            let n = self.y - rows + 1;
            let bottom = self.rows() - 1;
            self.grid.scroll_up(0, bottom, n, Pen::DEFAULT);
            self.y -= n;
        }
        // 在备用屏时，另存的主屏也按同样的规则保持（保存的）光标行可见。
        if self.alt
            && let Some(saved) = self.alt_saved.as_mut()
            && saved.y >= rows
        {
            let n = saved.y - rows + 1;
            let bottom = self.other.rows() - 1;
            self.other.scroll_up(0, bottom, n, Pen::DEFAULT);
            saved.y -= n;
        }
        self.grid.resize(cols, rows);
        self.other.resize(cols, rows);
        self.x = self.x.min(cols - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
        self.dirty = vec![true; rows as usize];
    }

    fn cursor_state(&self) -> SavedCursor {
        SavedCursor {
            x: self.x,
            y: self.y,
            pen: self.pen,
            wrap_pending: self.wrap_pending,
        }
    }

    fn restore_cursor(&mut self, saved: SavedCursor) {
        self.pen = saved.pen;
        self.move_to(saved.x, saved.y);
        self.wrap_pending = saved.wrap_pending && self.x == self.cols() - 1;
    }

    /// 切到备用屏（已在备用屏时什么也不做）。`?47`：不清屏；`?1047`：清屏；`?1049`：保存光标并清屏。
    fn enter_alt(&mut self, clear: bool, save_cursor: bool) {
        if self.alt {
            return;
        }
        if save_cursor {
            self.alt_saved = Some(self.cursor_state());
        }
        std::mem::swap(&mut self.grid, &mut self.other);
        self.alt = true;
        if clear {
            self.grid = Grid::new(self.cols(), self.rows());
        }
        self.mark_all();
    }

    /// 回到主屏（已在主屏时什么也不做）。`?1047`：先清备用屏；`?1049`：恢复光标。
    fn leave_alt(&mut self, clear: bool, restore_cursor: bool) {
        if !self.alt {
            return;
        }
        if clear {
            self.grid = Grid::new(self.cols(), self.rows());
        }
        std::mem::swap(&mut self.grid, &mut self.other);
        self.alt = false;
        if restore_cursor && let Some(saved) = self.alt_saved.take() {
            self.restore_cursor(saved);
        }
        self.mark_all();
    }

    fn kitty_stack(&mut self) -> &mut Vec<u32> {
        if self.alt {
            &mut self.kitty_alt
        } else {
            &mut self.kitty_main
        }
    }

    /// 当前屏 Kitty 键盘标志栈的栈顶（空栈为 0）。
    pub fn kitty_flags(&self) -> u32 {
        let stack = if self.alt {
            &self.kitty_alt
        } else {
            &self.kitty_main
        };
        stack.last().copied().unwrap_or(0)
    }

    /// 主屏网格（在备用屏时是另存的那份）。
    pub fn main_grid(&self) -> &Grid {
        if self.alt { &self.other } else { &self.grid }
    }

    /// `?1049h` 保存的主屏光标与画笔。
    pub fn alt_saved_state(&self) -> Option<(u16, u16, Pen)> {
        self.alt_saved.map(|s| (s.x, s.y, s.pen))
    }

    /// 主屏、备用屏 Kitty 标志栈的栈顶。
    pub fn kitty_tops(&self) -> (u32, u32) {
        (
            self.kitty_main.last().copied().unwrap_or(0),
            self.kitty_alt.last().copied().unwrap_or(0),
        )
    }

    /// DECSC（`ESC 7`）保存的光标与画笔。
    pub fn saved_cursor(&self) -> (u16, u16, Pen) {
        (self.saved.x, self.saved.y, self.saved.pen)
    }

    pub fn pen(&self) -> Pen {
        self.pen
    }

    pub fn scroll_region(&self) -> (u16, u16) {
        (self.scroll_top, self.scroll_bottom)
    }

    pub fn wrap_pending(&self) -> bool {
        self.wrap_pending
    }

    fn reset(&mut self) {
        let (cols, rows) = (self.cols(), self.rows());
        let replies = std::mem::take(&mut self.replies);
        let events = std::mem::take(&mut self.events);
        // RIS 清空 OSC 7501 记录表（docs/02 第 2.2 节）。
        let had_status = !self.status.is_empty();
        *self = Screen {
            replies,
            events,
            ..Screen::new(cols, rows)
        };
        if had_status {
            self.push_event(TermEvent::Status);
        }
    }

    fn reply(&mut self, bytes: &[u8]) {
        if self.replies.len() + bytes.len() <= MAX_REPLY_BYTES {
            self.replies.extend_from_slice(bytes);
        }
    }

    /// DECRQCRA 的应答 `DCS Pid ! ~ XXXX ST`：矩形里每一格的码点之和（16 位）。
    /// 矩形是 1 起的闭区间（上、左、下、右），夹到屏幕上；夹完没有格子就是 0。
    ///
    /// 算法是 xterm 334 起、`checksumExtension` 取 23 时的那一种（esctest2 按它判，见 `tools/esctest`）：
    /// 不取负、不把属性算进去、空白不省略、码点不截成 8 位、组合字符也加。空格与没写过的格都是 0x20；
    /// 宽字符算在头一格，后半格不算。
    fn report_checksum(&mut self, id: u16, (top, left, bottom, right): (u16, u16, u16, u16)) {
        let (bottom, right) = (bottom.min(self.rows()), right.min(self.cols()));
        let mut sum: u32 = 0;
        for y in top..=bottom {
            for x in left..=right {
                let cell = self.grid.cell(x - 1, y - 1);
                if cell.width == CellWidth::WideTail {
                    continue;
                }
                for c in cell.text.as_str().chars() {
                    sum = sum.wrapping_add(u32::from(c));
                }
            }
        }
        self.reply(format!("\x1bP{id}!~{:04X}\x1b\\", sum & 0xFFFF).as_bytes());
    }

    /// 待取走的事件里至多一个 Bell、一个 Title（后到的标题替换先到的）。
    fn push_event(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Bell if self.events.contains(&TermEvent::Bell) => return,
            TermEvent::Bell => {}
            TermEvent::Title(_) => self.events.retain(|e| !matches!(e, TermEvent::Title(_))),
            TermEvent::Status if self.events.contains(&TermEvent::Status) => return,
            TermEvent::Status | TermEvent::Osc9(_) | TermEvent::Notify { .. } => {}
        }
        self.events.push(ev);
    }

    fn erase_display(&mut self, mode: u16) {
        let (x, y, pen, cols, rows) = (self.x, self.y, self.pen, self.cols(), self.rows());
        match mode {
            0 => {
                self.grid.erase(y, x, cols, pen);
                for r in y + 1..rows {
                    self.grid.erase(r, 0, cols, pen);
                }
            }
            1 => {
                for r in 0..y {
                    self.grid.erase(r, 0, cols, pen);
                }
                self.grid.erase(y, 0, x + 1, pen);
            }
            2 | 3 => {
                for r in 0..rows {
                    self.grid.erase(r, 0, cols, pen);
                }
            }
            _ => return,
        }
        self.mark_all();
    }

    fn erase_line(&mut self, mode: u16) {
        let (x, y, pen, cols) = (self.x, self.y, self.pen, self.cols());
        match mode {
            0 => self.grid.erase(y, x, cols, pen),
            1 => self.grid.erase(y, 0, x + 1, pen),
            2 => self.grid.erase(y, 0, cols, pen),
            _ => return,
        }
        self.mark(y);
    }

    /// 光标左侧最近写入的 cell：零宽码点并入它的字素簇。行首且没有待折行时没有这样的 cell。
    fn prev_cell(&self) -> Option<(u16, u16)> {
        if self.wrap_pending {
            Some((self.x, self.y))
        } else if self.x > 0 {
            Some((self.x - 1, self.y))
        } else {
            None
        }
    }

    /// 把码点并入前一个 cell 的字素簇；没有前一个 cell 或超过长度上限时丢弃。
    fn attach(&mut self, c: char) {
        if let Some((x, y)) = self.prev_cell()
            && self.grid.append(x, y, c)
        {
            self.mark(y);
        }
    }

    fn sgr(&mut self, params: &Params) {
        if params.is_empty() {
            self.pen = Pen::DEFAULT;
            return;
        }
        let mut groups = params.groups();
        while let Some(group) = groups.next() {
            let p = group[0];
            if group.len() > 1 {
                // 冒号写法：整组一起解释；不支持的组（4:x、58:…）整组忽略。
                if let (38 | 48, Some(color)) = (p, colon_color(&group[1..])) {
                    self.set_color(p, color);
                }
                continue;
            }
            match p {
                0 => self.pen = Pen::DEFAULT,
                1 => self.pen.attrs.bold = true,
                22 => self.pen.attrs.bold = false,
                7 => self.pen.attrs.inverse = true,
                27 => self.pen.attrs.inverse = false,
                30..=37 => self.pen.fg = Color::Indexed((p - 30) as u8),
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Indexed((p - 40) as u8),
                49 => self.pen.bg = Color::Default,
                90..=97 => self.pen.fg = Color::Indexed((p - 90 + 8) as u8),
                100..=107 => self.pen.bg = Color::Indexed((p - 100 + 8) as u8),
                // 分号写法：38 / 48 / 58 吃掉后面属于自己的参数；58（下划线颜色）解析后忽略。
                38 | 48 | 58 => {
                    if let Some(color) = semicolon_color(&mut groups) {
                        self.set_color(p, color);
                    }
                }
                _ => {}
            }
        }
    }

    fn set_color(&mut self, selector: u16, color: Color) {
        match selector {
            38 => self.pen.fg = color,
            48 => self.pen.bg = color,
            _ => {}
        }
    }
}

fn channel(v: u16) -> u8 {
    v.min(255) as u8
}

/// `38:5:n`、`38:2:r:g:b`、`38:2:<色彩空间>:r:g:b` 里主参数之后的部分。
fn colon_color(sub: &[u16]) -> Option<Color> {
    match *sub {
        [5, n, ..] => Some(Color::Indexed(channel(n))),
        [2, r, g, b] | [2, _, r, g, b, ..] => Some(Color::Rgb(channel(r), channel(g), channel(b))),
        _ => None,
    }
}

/// `38;5;n` 与 `38;2;r;g;b`：从后续的组里取参数。类型不认识时只吃掉类型那一组，
/// 参数不全时吃到序列结束；取走的参数不会再被当成别的 SGR。
fn semicolon_color<'a>(groups: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    let mut single = || match groups.next() {
        Some(&[v]) => Some(v),
        _ => None,
    };
    match single()? {
        5 => Some(Color::Indexed(channel(single()?))),
        2 => {
            let (r, g, b) = (single()?, single()?, single()?);
            Some(Color::Rgb(channel(r), channel(g), channel(b)))
        }
        _ => None,
    }
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        // P0a 的字素簇规则（不是完整的 UAX #29）：零宽码点并入前一个 cell，光标不动。
        // ZWJ 之后的码点仍按自己的宽度另占 cell（wcwidth 兼容，docs/01 第 6 节）。
        if is_zero_width(c) {
            self.attach(c);
            return;
        }
        let wide = is_wide(c);
        let cols = self.cols();
        if wide && cols < 2 {
            return;
        }
        if self.wrap_pending {
            self.x = 0;
            self.linefeed();
        }
        if wide && self.x == cols - 1 {
            let (x, y, pen) = (self.x, self.y, self.pen);
            self.grid.erase(y, x, x + 1, pen);
            self.mark(y);
            self.x = 0;
            self.linefeed();
        }
        let (x, y) = (self.x, self.y);
        self.grid.put(x, y, c, self.pen, wide);
        self.mark(y);
        let advance = if wide { 2 } else { 1 };
        if x + advance >= cols {
            self.x = cols - 1;
            self.wrap_pending = true;
        } else {
            self.x = x + advance;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.push_event(TermEvent::Bell),
            0x08 => {
                if self.x > 0 {
                    self.move_to(self.x - 1, self.y);
                } else {
                    self.wrap_pending = false;
                }
            }
            0x09 => {
                let next = (self.x / 8 + 1).saturating_mul(8);
                self.move_to(next, self.y);
            }
            0x0A..=0x0C => self.linefeed(),
            0x0D => self.move_to(0, self.y),
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
    ) {
        let arg = |i: usize, default: u16| params.main(i).filter(|&v| v != 0).unwrap_or(default);
        let raw = |i: usize| params.main(i).unwrap_or(0);
        if !intermediates.is_empty() {
            // DECRQCRA：`CSI Pid ; Pp ; Pt ; Pl ; Pb ; Pr * y`（页号 Pp 不看；矩形缺省是整屏）。
            if (private, intermediates, action) == (None, &b"*"[..], b'y') {
                let rect = (arg(2, 1), arg(3, 1), arg(4, u16::MAX), arg(5, u16::MAX));
                self.report_checksum(raw(0), rect);
            }
            return;
        }
        let (x, y) = (self.x, self.y);
        match (private, action) {
            (None, b'A') => self.move_to(x, y.saturating_sub(arg(0, 1))),
            (None, b'B') => self.move_to(x, y.saturating_add(arg(0, 1))),
            (None, b'C') => self.move_to(x.saturating_add(arg(0, 1)), y),
            (None, b'D') => self.move_to(x.saturating_sub(arg(0, 1)), y),
            (None, b'G') => self.move_to(arg(0, 1) - 1, y),
            (None, b'd') => self.move_to(x, arg(0, 1) - 1),
            (None, b'H') | (None, b'f') => self.move_to(arg(1, 1) - 1, arg(0, 1) - 1),
            (None, b'J') => self.erase_display(raw(0)),
            (None, b'K') => self.erase_line(raw(0)),
            (None, b'X') => {
                self.grid.erase(y, x, x.saturating_add(arg(0, 1)), self.pen);
                self.mark(y);
            }
            (None, b'@') => {
                self.grid.insert_blanks(x, y, arg(0, 1), self.pen);
                self.mark(y);
            }
            (None, b'P') => {
                self.grid.delete_chars(x, y, arg(0, 1), self.pen);
                self.mark(y);
            }
            (None, b'L') => self.insert_lines(arg(0, 1)),
            (None, b'M') => self.delete_lines(arg(0, 1)),
            (None, b'S') => self.scroll_up(self.scroll_top, arg(0, 1)),
            (None, b'T') => self.scroll_down(self.scroll_top, arg(0, 1)),
            (None, b'r') => {
                let rows = self.rows();
                let top = arg(0, 1) - 1;
                let bottom = arg(1, rows).min(rows) - 1;
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.move_to(0, 0);
                }
            }
            (None, b'm') => self.sgr(params),
            // Kitty 键盘协议「渐进增强」：压栈、弹栈、修改栈顶、查询。
            (Some(b'>'), b'u') => {
                let flags = u32::from(raw(0));
                let stack = self.kitty_stack();
                if stack.len() == KITTY_STACK_MAX {
                    stack.remove(0);
                }
                stack.push(flags);
            }
            (Some(b'<'), b'u') => {
                let n = usize::from(arg(0, 1));
                let stack = self.kitty_stack();
                let keep = stack.len().saturating_sub(n);
                stack.truncate(keep);
            }
            (Some(b'='), b'u') => {
                let flags = u32::from(raw(0));
                let mode = arg(1, 1);
                let stack = self.kitty_stack();
                if stack.is_empty() {
                    stack.push(0);
                }
                let top = stack.last_mut().expect("non-empty");
                match mode {
                    1 => *top = flags,
                    2 => *top |= flags,
                    3 => *top &= !flags,
                    _ => {}
                }
            }
            (Some(b'?'), b'u') => {
                let reply = format!("\x1b[?{}u", self.kitty_flags());
                self.reply(reply.as_bytes());
            }
            // modifyOtherKeys：`CSI > 4 ; n m` 设置，`CSI > 4 m` 关闭（不是 SGR）。
            (Some(b'>'), b'm') if raw(0) == 4 => {
                self.modify_other_keys = params.main(1).unwrap_or(0).min(2) as u8;
            }
            (None, b'n') => match raw(0) {
                5 => self.reply(b"\x1b[0n"),
                6 => self.reply(format!("\x1b[{};{}R", y + 1, x + 1).as_bytes()),
                _ => {}
            },
            // DECXCPR。VT400 起应答的末尾多一个页号；DA2 现在报的级别低于它，所以不带。
            (Some(b'?'), b'n') if raw(0) == 6 => {
                self.reply(format!("\x1b[?{};{}R", y + 1, x + 1).as_bytes());
            }
            // 窗口操作（XTWINOPS）：只答「文字区有几行几列」。会动窗口的操作一律不做。
            (None, b't') if raw(0) == 18 => {
                self.reply(format!("\x1b[8;{};{}t", self.rows(), self.cols()).as_bytes());
            }
            (None, b'c') if raw(0) == 0 => self.reply(b"\x1b[?62;22c"),
            (Some(b'>'), b'c') if raw(0) == 0 => self.reply(b"\x1b[>0;0;0c"),
            (Some(b'?'), b'h') | (Some(b'?'), b'l') => {
                let on = action == b'h';
                for group in params.groups() {
                    match group[0] {
                        1 => self.app_cursor = on,
                        25 => {
                            self.cursor_visible = on;
                            self.mark(y);
                        }
                        2004 => self.bracketed_paste = on,
                        47 if on => self.enter_alt(false, false),
                        47 => self.leave_alt(false, false),
                        1047 if on => self.enter_alt(true, false),
                        1047 => self.leave_alt(true, false),
                        1049 if on => self.enter_alt(true, true),
                        1049 => self.leave_alt(false, true),
                        1000 | 1002 | 1003 => {
                            let level = match group[0] {
                                1000 => MouseTracking::Normal,
                                1002 => MouseTracking::Button,
                                _ => MouseTracking::Any,
                            };
                            // xterm、Ghostty、kitty：关闭任一级别都关掉鼠标上报。
                            self.mouse = if on { level } else { MouseTracking::Off };
                        }
                        1006 | 1015 => {
                            let enc = if group[0] == 1006 {
                                MouseEncoding::Sgr
                            } else {
                                MouseEncoding::Urxvt
                            };
                            if on {
                                self.mouse_encoding = enc;
                            } else if self.mouse_encoding == enc {
                                self.mouse_encoding = MouseEncoding::Default;
                            }
                        }
                        1004 => self.focus_reporting = on,
                        2026 => {
                            if self.synchronized_output && !on {
                                self.sync_ends += 1;
                            }
                            self.synchronized_output = on;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        if !intermediates.is_empty() {
            return;
        }
        match byte {
            b'7' => {
                self.saved = SavedCursor {
                    x: self.x,
                    y: self.y,
                    pen: self.pen,
                    wrap_pending: self.wrap_pending,
                };
            }
            b'8' => {
                let saved = self.saved;
                self.pen = saved.pen;
                self.move_to(saved.x, saved.y);
                // 待折行状态只在光标仍落在最后一列时才有意义（resize 之后可能不在了）。
                self.wrap_pending = saved.wrap_pending && self.x == self.cols() - 1;
            }
            b'M' => self.reverse_index(),
            b'D' => self.linefeed(),
            b'E' => {
                self.move_to(0, self.y);
                self.linefeed();
            }
            b'c' => {
                self.reset();
                self.mark_all();
            }
            _ => {}
        }
    }

    // DCS 的查询（DECRQSS、XTGETTCAP）在计划 3；APC（终端图片）在 S4c。
    fn dcs_dispatch(&mut self, _: &Params, _: Option<u8>, _: &[u8], _: u8, _: &[u8]) {}

    fn apc_dispatch(&mut self, _: &[u8]) {}

    fn osc_dispatch(&mut self, data: &[u8]) {
        let s = String::from_utf8_lossy(data);
        let Some((code, rest)) = s.split_once(';') else {
            return;
        };
        match code {
            "0" | "2" => {
                // 标题来自不可信输出：控制字符（C0、DEL、C1）一律剥掉。
                let title = rest.chars().filter(|c| !c.is_control()).collect();
                self.push_event(TermEvent::Title(title));
            }
            "7501" => match crate::status::parse_report(rest) {
                Some(crate::status::Report::Probe) => self.reply(crate::status::PROBE_REPLY),
                Some(report) => {
                    if self.status.apply(report) {
                        self.push_event(TermEvent::Status);
                    }
                }
                None => {}
            },
            // OSC 133 ; A：新提示符，丢弃 working / blocked 记录。
            "133" if rest.starts_with('A') => {
                if self.status.drop_transient() {
                    self.push_event(TermEvent::Status);
                }
            }
            "9" => {
                // `9;4;…`（ConEmu 进度）这类第二段是数字的不是通知。
                let first = rest.split(';').next().unwrap_or("");
                if !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) {
                    return;
                }
                let text: String = rest.chars().filter(|c| !c.is_control()).collect();
                self.push_event(TermEvent::Osc9(text));
            }
            // OSC 777 ; notify ; 标题 ; 正文（rxvt / Warp）。
            "777" => {
                let mut parts = rest.splitn(3, ';');
                if parts.next() != Some("notify") {
                    return;
                }
                let clean = |s: Option<&str>| -> String {
                    s.unwrap_or("")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect()
                };
                let title = clean(parts.next());
                let body = clean(parts.next());
                self.push_event(TermEvent::Notify { title, body });
            }
            // OSC 99 ; 元数据 ; 内容（kitty）。只处理单段：`d=0` 表示还有后续，忽略。
            "99" => {
                let Some((meta, payload)) = rest.split_once(';') else {
                    return;
                };
                let keys: Vec<(&str, &str)> = meta
                    .split(':')
                    .filter_map(|kv| kv.split_once('='))
                    .collect();
                if keys.iter().any(|(k, v)| *k == "d" && *v == "0") {
                    return;
                }
                let text: String = payload.chars().filter(|c| !c.is_control()).collect();
                let (title, body) = if keys.iter().any(|(k, v)| *k == "p" && *v == "title") {
                    (text, String::new())
                } else {
                    (String::new(), text)
                };
                self.push_event(TermEvent::Notify { title, body });
            }
            _ => {}
        }
    }
}
