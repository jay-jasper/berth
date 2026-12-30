//! 屏幕语义：实现 Perform——C0、ESC、CSI、SGR、OSC。行为以 xterm 为准。
//!
//! # 「待换行」状态
//!
//! 写满最后一列之后光标停在最后一列，`wrap_pending` 置位，下一个字才折行。哪些操作取消它（xterm 的
//! `ResetWrap`）：
//!
//! | 操作 | 待换行 |
//! |---|---|
//! | 光标移动：CUP / HVP / CHA / HPA / VPA、CUU / CUD / CUF / CUB、CNL / CPL、HPR / VPR、CR、BS、CBT | 取消 |
//! | 换行类：LF / VT / FF、IND、NEL、RI | 取消（列不变，不多折一行） |
//! | 擦除：ED、EL、ECH、DECSED、DECSEL | 取消 |
//! | 字符编辑：ICH、DCH；行编辑 IL、DL（光标回行首） | 取消 |
//! | DECSTBM、DECOM 的切换、DECALN（都把光标移到原点） | 取消 |
//! | 关闭自动换行（`?7l`） | 取消 |
//! | DECRC / SCORC | 恢复成保存时的状态（仍在最后一列、开着自动换行时才有效） |
//! | HT / CHT：已经在最后一列时光标不动 | **保留** |
//! | SGR、模式切换（除上面列的）、OSC、查询 | **保留** |
//! | 改尺寸 | 按新的宽度重新看（见 `resize`） |

use crate::charset::Charsets;
use crate::engine::{CursorShape, MouseEncoding, MouseTracking, TermEvent};
use crate::grid::{Attrs, CellWidth, Grid, Pen};
use crate::parser::{Params, Perform};
use crate::tabs::TabStops;
use crate::unicode::grapheme::{self, GraphemeState};
use crate::unicode::tables::EMOJI_VS_BASE;
use crate::unicode::width::in_table;
use crate::width::{is_wide, is_zero_width};

/// Kitty 键盘标志栈的深度上限；超出时丢弃最老的一层。
const KITTY_STACK_MAX: usize = 16;

/// 未被取走的应答最多缓冲这么多字节；放不下的应答整条丢弃。
const MAX_REPLY_BYTES: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SavedCursor {
    pub x: u16,
    pub y: u16,
    pub pen: Pen,
    pub wrap_pending: bool,
    /// 原点模式也在保存的范围里（DECSC）；自动换行不在（xterm）。
    pub origin: bool,
    pub charsets: Charsets,
}

/// 最近一次打开的是哪一种保护：它决定哪一类擦除会跳过带保护属性的格子（xterm）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protection {
    Off,
    /// SPA / EPA：普通的擦除（ED、EL、ECH）跳过。
    Iso,
    /// DECSCA：选择性擦除（DECSED、DECSEL）跳过。
    Dec,
}

impl SavedCursor {
    /// 没保存过时 DECRC 恢复成的样子：左上角、默认画笔。
    pub(crate) const HOME: SavedCursor = SavedCursor {
        x: 0,
        y: 0,
        pen: Pen::DEFAULT,
        wrap_pending: false,
        origin: false,
        charsets: Charsets::DEFAULT,
    };
}

#[derive(Clone)]
pub(crate) struct Screen {
    /// 当前显示的网格（主屏或备用屏）。
    pub grid: Grid,
    /// 另一套网格：在备用屏时这里是主屏，反之是备用屏。
    other: Grid,
    /// 当前在备用屏。
    pub alt: bool,
    pub x: u16,
    pub y: u16,
    pub cursor_visible: bool,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    /// DECSACE 的参数原样记着（DECRQSS 要报回去）：2 = DECCARA / DECRARA 的范围是矩形，0 / 1 = 流。
    pub(crate) rect_extent: u8,
    /// 反向折行（`?45`）与它的扩展版（`?1045`）。见 `back`。
    pub reverse_wrap: bool,
    pub reverse_wrap_ext: bool,
    /// 左右边距模式（DECLRMM，`?69`）。关着时 `left` / `right` 恒为整行。
    pub lr_mode: bool,
    /// 左、右边距（闭区间，0 起）。
    left: u16,
    right: u16,
    /// 模式 2027：按字素簇算宽度（两个屏共用：它是终端的属性）。
    pub graphemes: bool,
    /// 模式 2027 下刚写下的那个簇。只在「紧接着写字」时有效：任何别的操作都让它作废。
    cluster: Option<ClusterAt>,
    pub mouse: MouseTracking,
    pub mouse_encoding: MouseEncoding,
    pub focus_reporting: bool,
    /// `?1007`：备用屏里滚轮变成方向键。默认开。
    pub alternate_scroll: bool,
    /// 插入模式（IRM）：打印的字把后面的往右推。
    pub insert: bool,
    /// LNM：换行同时回到行首。
    pub newline: bool,
    /// 原点模式（DECOM）：光标定位相对滚动区域，并且出不去。
    pub origin: bool,
    /// 自动换行（DECAWM）；默认开（xterm）。
    pub autowrap: bool,
    /// 小键盘的应用模式（DECKPAM / DECNKM）。
    pub app_keypad: bool,
    /// 退格键发 BS 而不是 DEL（DECBKM）。
    pub backarrow_bs: bool,
    /// 整屏反显（DECSCNM）。
    pub reverse_video: bool,
    /// 光标闪烁（`?12`，或 DECSCUSR 选了闪烁的样式）。
    pub cursor_blink: bool,
    /// 光标的形状（DECSCUSR）。
    pub cursor_shape: CursorShape,
    /// DECSCUSR 1–6 设过（0 与 RIS 清掉）。
    pub cursor_explicit: bool,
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
    pub(crate) wrap_pending: bool,
    pub(crate) pen: Pen,
    /// DECSC 保存的光标：主屏、备用屏各一份（xterm）。这是当前屏的，`other_saved` 是另一屏的。
    saved: SavedCursor,
    other_saved: SavedCursor,
    /// 上一个写下的字（REP 重复它）。
    last_char: Option<char>,
    /// XTSAVE 记下的 DEC 模式值：(编号, 当时是否置位)。
    pub(crate) saved_modes: Vec<(u16, bool)>,
    /// 上一次鼠标事件落在哪一格（同一格里的移动只报一次）。关掉鼠标上报时清掉。
    pub(crate) mouse_cell: Option<(u16, u16)>,
    /// XTSAVE 记下的鼠标级别：三个鼠标模式（1000 / 1002 / 1003）共用这一个值（xterm）。
    pub(crate) saved_mouse: Option<MouseTracking>,
    /// 滚动历史：主屏滚出顶部的行。
    pub(crate) history: crate::history::History,
    pub(crate) commands: crate::commands::Commands,
    /// 终端图片（Kitty 图形协议）的账本。
    pub(crate) graphics: crate::graphics::Graphics,
    /// 超链接表（OSC 8）：两个屏共用。
    pub(crate) links: crate::links::LinkTable,
    /// 颜色表（OSC 4 / 10–12 改的，以及宿主给的默认色）。
    pub(crate) palette: crate::palette::Palette,
    /// 窗口标题（OSC 0 / 2 设的），以及 XTWINOPS 22 / 23 的标题栈。不是屏幕的状态：全复位不清标题。
    pub(crate) title: String,
    pub(crate) title_stack: Vec<String>,
    /// 一个单元格有多少像素（宽, 高），宿主告诉的；(0, 0) = 不知道。不是程序的状态，全复位不清。
    pub(crate) cell_px: (u16, u16),
    /// 制表位：主屏、备用屏共用。
    pub(crate) tabs: TabStops,
    charsets: Charsets,
    protection: Protection,
    scroll_top: u16,
    scroll_bottom: u16,
    /// 正在等输入的提示符从哪一行开始（绝对行号），只记说过「我会重画」（`133;A;redraw=1`）的 shell。
    /// 改宽度时清掉它，让 shell 画一个干净的（S6b 规格 5.3）。
    pub(crate) redraw_prompt: Option<u64>,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        Screen {
            grid: Grid::new(cols, rows),
            other: Grid::new(cols, rows),
            alt: false,
            x: 0,
            y: 0,
            cursor_visible: true,
            app_cursor: false,
            bracketed_paste: false,
            rect_extent: 0,
            reverse_wrap: false,
            reverse_wrap_ext: false,
            lr_mode: false,
            left: 0,
            right: cols - 1,
            graphemes: false,
            cluster: None,
            mouse: MouseTracking::Off,
            mouse_encoding: MouseEncoding::Default,
            focus_reporting: false,
            alternate_scroll: true,
            insert: false,
            newline: false,
            origin: false,
            autowrap: true,
            app_keypad: false,
            backarrow_bs: false,
            reverse_video: false,
            cursor_blink: false,
            cursor_shape: CursorShape::Block,
            cursor_explicit: false,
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
            saved: SavedCursor::HOME,
            other_saved: SavedCursor::HOME,
            last_char: None,
            saved_modes: Vec::new(),
            saved_mouse: None,
            mouse_cell: None,
            history: crate::history::History::new(crate::history::DEFAULT_SCROLLBACK_BYTES),
            commands: Default::default(),
            graphics: crate::graphics::Graphics::default(),
            links: crate::links::LinkTable::default(),
            palette: crate::palette::Palette::default(),
            title: String::new(),
            title_stack: Vec::new(),
            cell_px: (0, 0),
            tabs: TabStops::new(cols),
            charsets: Charsets::DEFAULT,
            protection: Protection::Off,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            redraw_prompt: None,
        }
    }

    fn cols(&self) -> u16 {
        self.grid.cols()
    }

    fn rows(&self) -> u16 {
        self.grid.rows()
    }

    pub(crate) fn mark(&mut self, y: u16) {
        if let Some(d) = self.dirty.get_mut(y as usize) {
            *d = true;
        }
    }

    pub(crate) fn mark_rows(&mut self, top: u16, bottom: u16) {
        for y in top..=bottom {
            self.mark(y);
        }
    }

    /// 光标所在的行（光标的样子变了）。
    pub(crate) fn mark_cursor(&mut self) {
        self.mark(self.y);
    }

    pub(crate) fn mark_all(&mut self) {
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
    /// `save`：这是「滚出屏幕」（换行、SU），滚走的行进滚动历史——只有主屏、并且区域从第一行开始时
    ///（xterm 也是看上边距）。删除行（DL）不算。
    fn scroll_up(&mut self, top: u16, n: u16, save: bool) {
        let bottom = self.scroll_bottom;
        if !self.full_width() {
            // 左右边距不是整行：只滚那一块，滚出去的不进历史（它不是完整的行）。
            let (x0, x1) = (self.left, self.right + 1);
            self.grid
                .scroll_rect((top, bottom), (x0, x1), n, true, self.pen);
            self.mark_rows(top, bottom);
            if save {
                self.scroll_images(-i32::from(n));
            }
            return;
        }
        if save && !self.alt && top == 0 {
            for y in 0..n.min(bottom + 1) {
                self.history.push(self.grid.row(y), self.grid.row_meta(y));
            }
        }
        self.grid.scroll_up(top, bottom, n, self.pen);
        if save {
            self.scroll_images(-i32::from(n));
        }
        self.mark_rows(top, bottom);
    }

    /// 把 [top, scroll_bottom] 下滚 n 行（RI、SD、IL 共用）。
    fn scroll_down(&mut self, top: u16, n: u16) {
        let bottom = self.scroll_bottom;
        if !self.full_width() {
            let (x0, x1) = (self.left, self.right + 1);
            self.grid
                .scroll_rect((top, bottom), (x0, x1), n, false, self.pen);
            self.mark_rows(top, bottom);
            return;
        }
        self.grid.scroll_down(top, bottom, n, self.pen);
        self.mark_rows(top, bottom);
    }

    /// 图片跟着滚动区域滚（`by` 为负 = 上滚）。行进了历史的跟着进历史；别的只动边距里面的。
    /// 插入、删除行（IL / DL）不带图片（kitty 同）。
    fn scroll_images(&mut self, by: i32) {
        if self.graphics.is_empty() {
            return;
        }
        let rows = self.rows();
        let (top, bottom) = (self.scroll_top, self.scroll_bottom);
        let whole = self.full_width() && top == 0 && bottom == rows - 1;
        // 超过区域高度的滚动只算一个区域的高度（`Grid::scroll_up` 同）。
        let height = i32::from(bottom - top) + 1;
        let by = by.clamp(-height, height);
        if by < 0 && self.full_width() && top == 0 && (whole || !self.alt) {
            let history = if self.alt { 0 } else { self.history.len() };
            let bottom = if whole { i32::MAX } else { i32::from(bottom) };
            self.graphics.scrolled_into_history(
                self.alt,
                by.unsigned_abs() as u16,
                bottom,
                history,
            );
        } else if whole {
            let history = if self.alt { 0 } else { self.history.len() };
            self.graphics.shifted(self.alt, by, false, history, rows);
        } else {
            let cols = (self.left, self.right);
            self.graphics
                .region_scrolled(self.alt, (top, bottom), cols, by);
        }
    }

    /// 一条图片命令。放了图、要动光标时：右移它占的列数、下移行数减一；过了最后一列就到下一行行首；
    /// 过了下边距就上滚（照 kitty）。
    fn graphics_command(&mut self, data: &[u8]) {
        let ctx = crate::graphics::Context {
            alt: self.alt,
            x: self.x,
            y: self.y,
            cell: self.cell_px,
        };
        let before = self.graphics.count_in_history();
        let outcome = self.graphics.command(data, ctx);
        // 历史里的图被删了（淘汰、重传同一个编号也算）：手上留着那几行的窗口要重新取。
        if self.graphics.count_in_history() != before {
            self.history.changed();
        }
        if self.graphics.take_dirty() {
            self.mark_all();
        }
        if let Some((cols, rows)) = outcome.advance {
            let mut x = u32::from(self.x) + cols;
            let mut y = u32::from(self.y) + rows - 1;
            if x >= u32::from(self.cols()) {
                x = 0;
                y += 1;
            }
            // 光标本来在滚动区域下面时不滚，夹在最后一行。
            let bottom = u32::from(self.scroll_bottom);
            if y > bottom && u32::from(self.y) <= bottom {
                let mut over = y - bottom;
                while over > 0 {
                    let n = over.min(u32::from(self.rows()));
                    self.scroll_up(self.scroll_top, n as u16, true);
                    over -= n;
                }
                y = bottom;
            }
            self.move_to(x as u16, y.min(u32::from(self.rows() - 1)) as u16);
        }
        if let Some(reply) = outcome.reply {
            self.reply(reply.as_bytes());
        }
    }

    fn linefeed(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_bottom {
            // 在左右边距之外：到了下边距不滚也不动（xterm）。
            if self.in_lr() {
                self.scroll_up(self.scroll_top, 1, true);
            }
        } else if self.y < self.rows() - 1 {
            self.move_to(self.x, self.y + 1);
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.y == self.scroll_top {
            if self.in_lr() {
                self.scroll_down(self.scroll_top, 1);
                self.scroll_images(1);
            }
        } else if self.y > 0 {
            self.move_to(self.x, self.y - 1);
        }
    }

    /// 光标在上下边距之内，并且在左右边距之内（没开左右边距时后一条恒真）。
    fn in_scroll_region(&self) -> bool {
        (self.scroll_top..=self.scroll_bottom).contains(&self.y) && self.in_lr()
    }

    /// 光标在左右边距之内。
    fn in_lr(&self) -> bool {
        (self.left..=self.right).contains(&self.x)
    }

    /// 左右边距就是整行（没开左右边距模式，或者开了但没收窄）。
    fn full_width(&self) -> bool {
        self.left == 0 && self.right == self.cols() - 1
    }

    /// 光标往右走能到的最后一列：从右边距以内出发的停在右边距，已经在它右边的到屏幕边（xterm）。
    pub(crate) fn right_limit(&self) -> u16 {
        if self.x <= self.right {
            self.right
        } else {
            self.cols() - 1
        }
    }

    /// 光标往左走能到的第一列：从左边距以内出发的停在左边距，已经在它左边的到屏幕边。
    fn left_limit(&self) -> u16 {
        if self.x >= self.left { self.left } else { 0 }
    }

    /// 退格与 CUB：左移 n 格，停在左边距上（光标本来就在它左边时停在第一列）。
    ///
    /// 开着反向折行（并且开着自动换行）时，到了行首接着往上一行的右边距走：
    /// - `?45`：只有上一行是折行折出来的（它和这一行本是一行）才上去；
    /// - `?1045`：不管是不是折出来的都上去，到了上边距绕到下边距（屏幕第一行绕到最后一行）。
    ///
    /// 这两种模式下「待换行」算一步：光标已经停在行尾之外，退一格只是取消这个状态。
    fn back(&mut self, n: u16) {
        let wrapping = self.autowrap && (self.reverse_wrap || self.reverse_wrap_ext);
        if !wrapping {
            let x = self.x.saturating_sub(n).max(self.left_limit());
            self.move_to(x, self.y);
            return;
        }
        // 绕着屏幕转圈没有意义：步数封顶在一屏的格子数。
        let cap = u32::from(self.cols()) * u32::from(self.rows());
        for _ in 0..u32::from(n).min(cap) {
            if self.wrap_pending {
                self.wrap_pending = false;
                continue;
            }
            if self.x > self.left_limit() {
                self.x -= 1;
                continue;
            }
            let above = if self.reverse_wrap_ext {
                if self.y == self.scroll_top {
                    Some(self.scroll_bottom)
                } else if self.y == 0 {
                    Some(self.rows() - 1)
                } else {
                    Some(self.y - 1)
                }
            } else {
                (self.y > 0 && self.grid.row_meta(self.y - 1).wrapped).then(|| self.y - 1)
            };
            let Some(y) = above else { break };
            self.mark(self.y);
            self.y = y;
            self.x = self.right;
        }
        self.wrap_pending = false;
        self.mark(self.y);
    }

    /// 回车：回到第一列；原点模式下回到左边距。xterm 默认如此（`cursor.c` 的 CarriageReturn，
    /// `marginOpts` 为 0 时）：不在原点模式时光标本来就能走到边距外面，回车也不受左边距约束。
    /// 折行不走这里——折行总是回到左边距（见 `wrap_line`）。
    fn carriage_return(&mut self) {
        let x = if self.origin { self.left } else { 0 };
        self.move_to(x, self.y);
    }

    /// CHA / HPA 的列定位：原点模式下从左边距算起、出不了右边距，否则是屏幕上的绝对列。
    fn goto_col(&mut self, col: u16) {
        let x = if self.origin {
            self.left.saturating_add(col).min(self.right)
        } else {
            col
        };
        self.move_to(x, self.y);
    }

    /// 开关左右边距模式（`?69`）。关掉时边距回到整行。
    pub(crate) fn set_lr_mode(&mut self, on: bool) {
        self.lr_mode = on;
        if !on {
            self.left = 0;
            self.right = self.cols() - 1;
        }
    }

    /// DECSLRM（`CSI Pl ; Pr s`，开着左右边距模式时）：设左右边距，光标回到原点。至少两列宽。
    fn set_lr_margins(&mut self, left: u16, right: u16) {
        let cols = self.cols();
        let left = left.max(1) - 1;
        let right = if right == 0 { cols } else { right.min(cols) } - 1;
        if left < right {
            self.left = left;
            self.right = right;
            self.home();
        }
    }

    /// 上下边距之内的每一行，从第 `x` 列到右边距这一段左挪（`left`）或右挪 n 列，
    /// 空出来的用当前画笔擦掉。DECIC / DECDC / DECFI / DECBI / SL / SR 共用。
    fn shift_columns(&mut self, x: u16, n: u16, left: bool) {
        let end = self.right + 1;
        for y in self.scroll_top..=self.scroll_bottom {
            if left {
                self.grid.delete_chars_until(x, y, n, end, self.pen);
            } else {
                self.grid.insert_blanks_until(x, y, n, end, self.pen);
            }
        }
        self.mark_rows(self.scroll_top, self.scroll_bottom);
        self.wrap_pending = false;
    }

    /// IL：在光标行插入 n 个空行；光标回到左边距（DEC STD 070，xterm 同）。
    fn insert_lines(&mut self, n: u16) {
        if self.in_scroll_region() {
            self.scroll_down(self.y, n);
            self.move_to(self.left, self.y);
        }
    }

    /// DL：删除光标行起的 n 行；光标回到左边距。
    fn delete_lines(&mut self, n: u16) {
        if self.in_scroll_region() {
            self.scroll_up(self.y, n, false);
            self.move_to(self.left, self.y);
        }
    }

    /// 改尺寸：不重排。变窄截断、变宽补空；主屏变矮时保住光标所在的行（顶上的行让出来），
    /// 备用屏只夹紧光标（全屏程序会自己重画）；滚动区域回到整屏。尺寸没变时什么都不动。
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cluster = None;
        let (old_cols, old_rows) = (self.cols(), self.rows());
        if (cols, rows) == (old_cols, old_rows) {
            return;
        }
        // 左右边距回到整行（模式留着；程序收到 SIGWINCH 会重新设）。
        self.left = 0;
        self.right = cols - 1;
        // 宽度变了：主屏与历史重排（S6b），行数也一起定下来。备用屏不重排：程序自己会重画。
        let reflowed = cols != old_cols;
        if reflowed {
            self.reflow_main(cols, rows);
            if self.alt {
                self.graphics.shifted(true, 0, false, 0, rows);
            }
        // 主屏的行数变化：变矮让出顶上的行（进滚动历史），变高从历史取回。
        // 主屏的「光标行」：在主屏时就是光标；在备用屏时是 `?1049h` 存下的那个位置。
        } else if self.alt {
            let shift = fit_rows(&mut self.other, &mut self.history, self.other_saved.y, rows);
            self.graphics
                .shifted(false, shift, true, self.history.len(), rows);
            self.graphics.shifted(true, 0, false, 0, rows);
            self.other_saved.y = shifted(self.other_saved.y, shift);
        } else {
            let shift = fit_rows(&mut self.grid, &mut self.history, self.y, rows);
            self.graphics
                .shifted(false, shift, true, self.history.len(), rows);
            self.y = shifted(self.y, shift);
            // 保存的光标指着的那一行也跟着动（让出去的行里的，夹在屏幕顶）。
            self.saved.y = shifted(self.saved.y, shift);
        }
        self.grid.resize(cols, rows);
        self.other.resize(cols, rows);
        self.tabs.resize(cols);
        self.y = self.y.min(rows - 1);
        // 保存的位置也夹进屏幕：下次改尺寸时要拿它当主屏的光标行（`fit_rows`）。
        self.saved.y = self.saved.y.min(rows - 1);
        self.other_saved.y = self.other_saved.y.min(rows - 1);
        // 「待换行」按新的宽度重新看：变宽了，光标落在刚写的那个字后面（接着写不会盖住它）；
        // 宽度没变，状态照旧；变窄了，光标夹在新的最后一列上，不再待换行。
        if reflowed && !self.alt {
            // 主屏的光标已经跟着内容走了（`reflow_main`）。
        } else if self.wrap_pending && cols > old_cols {
            self.x += 1;
            self.wrap_pending = false;
        } else if cols != old_cols {
            self.x = self.x.min(cols - 1);
            self.wrap_pending = false;
        }
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.dirty = vec![true; rows as usize];
    }

    /// 主屏与历史按新的宽度重排（S6b）；光标、保存的光标、命令起止、主屏的图片跟着内容走。
    fn reflow_main(&mut self, cols: u16, rows: u16) {
        let range = self.history.range();
        let end = range.end as i64;
        let abs = |row: i32, col: u16| ((end + i64::from(row)).max(0) as u64, col);
        // 在备用屏时，主屏的光标是进备用屏时存下的那个（`?1049h`）。
        // 「待换行」的光标算在那个字后面：重排之后接着写不会盖住它。
        let after = |x: u16, pending: bool| x + u16::from(pending);
        // 等输入的提示符（shell 会重画）：它从哪一行开始、光标在它下面第几行（按旧宽度）。
        let prompt = match self.alt {
            true => None,
            false => self.redraw_prompt.filter(|p| {
                let at = range.end + u64::from(self.y);
                *p >= range.end && *p <= at
            }),
        };
        // 用不上的（在备用屏、已经滚进历史）：重排后行号就不对了，丢掉；shell 下次画提示符会再说。
        self.redraw_prompt = prompt;
        let (cursor, saved) = match self.alt {
            true => {
                let s = self.other_saved;
                ((after(s.x, s.wrap_pending), s.y), None)
            }
            false => ((after(self.x, self.wrap_pending), self.y), Some(self.saved)),
        };
        let mut points: Vec<crate::reflow::Point> = Vec::new();
        points.extend(prompt.map(|p| (p, 0)));
        if let Some(s) = saved {
            points.push(abs(i32::from(s.y), after(s.x, s.wrap_pending)));
        }
        let commands: Vec<_> = self.commands.points_mut().map(|p| *p).collect();
        points.extend(&commands);
        let images = self.graphics.anchors(false);
        points.extend(images.iter().map(|(row, col)| abs(*row, *col)));
        let main = if self.alt { &self.other } else { &self.grid };
        let r = crate::reflow::reflow(&self.history, main, cursor, &points, cols, rows);
        self.history = r.history;
        let new_end = self.history.range().end as i64;
        let main = if self.alt {
            &mut self.other
        } else {
            &mut self.grid
        };
        main.resize(cols, rows);
        for (y, (cells, meta)) in r.screen.iter().enumerate() {
            main.set_row(y as u16, cells, *meta);
        }
        let mut moved = r.points.into_iter();
        // 提示符的新行；光标原先在它下面几行（shell 按旧宽度算，会往上移这么多行再重画）。
        // `and_then`：没有提示符时不能多拿一个点。
        let redraw = prompt.and_then(|p| {
            let ((row, _), _) = moved.next()?;
            Some((row, (end as u64 + u64::from(self.y)).saturating_sub(p)))
        });
        let (x, y, pending) = r.cursor;
        match self.alt {
            true => {
                let s = &mut self.other_saved;
                (s.x, s.y, s.wrap_pending) = (x, y, pending);
            }
            false => {
                (self.x, self.y, self.wrap_pending) = (x, y, pending);
                if let Some((p, pending)) = moved.next() {
                    let y = (p.0 as i64 - new_end).clamp(0, i64::from(rows) - 1);
                    let s = &mut self.saved;
                    (s.x, s.y, s.wrap_pending) = (p.1.min(cols - 1), y as u16, pending);
                }
            }
        }
        for (old, (new, _)) in self.commands.points_mut().zip(moved.by_ref()) {
            *old = new;
        }
        let placed: std::collections::HashMap<(i32, u16), (i32, u16)> = images
            .into_iter()
            .zip(moved)
            .map(|(was, ((row, col), _))| (was, ((row as i64 - new_end) as i32, col)))
            .collect();
        let history = self.history.len();
        self.graphics.remap(
            |row, col| placed.get(&(row, col)).copied().unwrap_or((row, col)),
            history,
            rows,
        );
        if let Some((row, down)) = redraw {
            self.clear_prompt(row, down, rows);
        }
    }

    /// 清掉从提示符起到屏幕底的内容，光标放在提示符下面 `down` 行：shell 往上移 `down` 行，正好回到
    /// 提示符开头，再从那里重画。放不下就先把屏幕往上滚。
    fn clear_prompt(&mut self, row: u64, down: u64, rows: u16) {
        let end = self.history.range().end;
        let Some(top) = row.checked_sub(end).filter(|y| *y < u64::from(rows)) else {
            self.redraw_prompt = None;
            return;
        };
        let (mut top, down) = (top as u16, down.min(u64::from(rows - 1)) as u16);
        let over = (top + down).saturating_sub(rows - 1).min(top);
        if over > 0 {
            let bottom = std::mem::replace(&mut self.scroll_bottom, rows - 1);
            self.scroll_up(0, over, true);
            self.scroll_bottom = bottom;
            top -= over;
        }
        (self.x, self.y, self.wrap_pending) = (0, top, false);
        self.erase_display(0, false);
        self.y = (top + down).min(rows - 1);
        self.redraw_prompt = Some(self.history.range().end + u64::from(top));
    }

    fn cursor_state(&self) -> SavedCursor {
        SavedCursor {
            x: self.x,
            y: self.y,
            pen: self.pen,
            wrap_pending: self.wrap_pending,
            origin: self.origin,
            charsets: self.charsets,
        }
    }

    /// DECSC（`ESC 7`、`?1048h`）。
    pub(crate) fn save_cursor(&mut self) {
        self.saved = self.cursor_state();
    }

    /// DECRC（`ESC 8`、`?1048l`）。
    pub(crate) fn restore_saved_cursor(&mut self) {
        self.restore_cursor(self.saved);
    }

    /// DECOM：定位相对滚动区域（见 `goto`）；切换时光标回到原点。
    pub(crate) fn set_origin(&mut self, on: bool) {
        self.origin = on;
        self.home();
    }

    /// DECAWM。关闭时取消「待换行」（DEC STD 070：复位自动换行同时复位最后一列标志）。
    pub(crate) fn set_autowrap(&mut self, on: bool) {
        self.autowrap = on;
        if !on {
            self.wrap_pending = false;
        }
    }

    fn restore_cursor(&mut self, saved: SavedCursor) {
        self.pen = saved.pen;
        self.origin = saved.origin;
        self.charsets = saved.charsets;
        self.move_to(saved.x, saved.y);
        // 待折行状态只在光标仍落在写字的最后一列（屏幕边或右边距）、并且还开着自动换行时才有意义。
        self.wrap_pending = saved.wrap_pending && self.autowrap && self.x == self.right_limit();
    }

    /// 原点：原点模式下是滚动区域的左上角，否则是屏幕的左上角。
    fn home(&mut self) {
        let (left, top) = if self.origin {
            (self.left, self.scroll_top)
        } else {
            (0, 0)
        };
        self.move_to(left, top);
    }

    /// CUP / HVP / VPA 的定位：`row` 是 0 起的行参数。原点模式下它从上边距算起，并且出不了区域。
    fn goto(&mut self, x: u16, row: u16) {
        if self.origin {
            let y = self.scroll_top.saturating_add(row).min(self.scroll_bottom);
            let x = self.left.saturating_add(x).min(self.right);
            self.move_to(x, y);
        } else {
            self.move_to(x, row);
        }
    }

    /// CUU / CPL：起步行不在上边距之上时停在上边距，否则停在屏幕顶（xterm）。
    fn up(&mut self, n: u16) {
        let floor = if self.y >= self.scroll_top {
            self.scroll_top
        } else {
            0
        };
        self.move_to(self.x, self.y.saturating_sub(n).max(floor));
    }

    /// CUD / CNL / VPR：起步行不在下边距之下时停在下边距，否则停在屏幕底。
    fn down(&mut self, n: u16) {
        let ceiling = if self.y <= self.scroll_bottom {
            self.scroll_bottom
        } else {
            self.rows() - 1
        };
        self.move_to(self.x, self.y.saturating_add(n).min(ceiling));
    }

    /// 光标位置报告里的行（1 起）：原点模式下按区域内的坐标报。
    pub(crate) fn reported_row(&self) -> u16 {
        let top = if self.origin { self.scroll_top } else { 0 };
        self.y.saturating_sub(top) + 1
    }

    /// 光标位置报告里的列（1 起）：原点模式下从左边距算起。
    pub(crate) fn reported_col(&self) -> u16 {
        let left = if self.origin { self.left } else { 0 };
        self.x.saturating_sub(left) + 1
    }

    /// 软复位（DECSTR，`CSI ! p`）：模式、边距、画笔、保存的光标回到默认；屏幕上的字和光标的位置不动。
    /// 鼠标、括号粘贴、焦点、备用屏、键盘协议不归它管（xterm）。自动换行回到默认（开）；LNM 不动。
    fn soft_reset(&mut self) {
        // terminal-unicode-core：软复位与全复位都关掉按字素簇算宽度。
        self.graphemes = false;
        // DEC STD 070：软复位关掉左右边距模式，边距回到整行；属性修改的范围回到流。
        self.set_lr_mode(false);
        self.rect_extent = 0;
        // 反向折行也回到默认（xterm 的软复位把折行类的标志放回初始值）。
        self.reverse_wrap = false;
        self.reverse_wrap_ext = false;
        self.cursor_visible = true;
        self.insert = false;
        self.origin = false;
        self.autowrap = true;
        self.app_cursor = false;
        self.app_keypad = false;
        self.cursor_shape = CursorShape::Block;
        self.cursor_blink = false;
        self.cursor_explicit = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows() - 1;
        self.pen = Pen::DEFAULT;
        self.charsets = Charsets::DEFAULT;
        // 保护的种类也复位：之后的擦除不再绕开屏幕上已有的保护格（xterm）——
        // 不然软复位之后清屏清不干净。
        self.protection = Protection::Off;
        self.saved = SavedCursor::HOME;
        self.mark_cursor();
    }

    /// 擦掉第 y 行的 [x0, x1)。`selective` 是选择性擦除（DECSED / DECSEL）。
    /// 哪一类擦除会跳过带保护属性的格子，看最近打开的是哪一种保护（xterm）：
    /// SPA 的保护区挡住普通擦除，DECSCA 的保护挡住选择性擦除。
    pub(crate) fn erase_cells(&mut self, y: u16, x0: u16, x1: u16, selective: bool) {
        let guarded = match self.protection {
            Protection::Off => false,
            Protection::Iso => !selective,
            Protection::Dec => selective,
        };
        if guarded {
            self.grid.erase_unprotected(y, x0, x1, self.pen);
        } else {
            self.grid.erase(y, x0, x1, self.pen);
        }
        self.mark(y);
        // 擦到了行尾：它不再是「折到下一行的行」（xterm 同）。
        if x1 >= self.cols() {
            self.grid.row_meta_mut(y).wrapped = false;
        }
        // 擦除取消「待换行」（见文件头的表）。
        self.wrap_pending = false;
    }

    /// OSC 8：打开一个超链接（之后写的字都属于它），地址是空的就是关闭。
    /// 表满时扫一遍屏幕回收没人用的；还是没地方就不记（文字照常写，只是不带链接）。
    pub(crate) fn set_link(&mut self, id: &str, uri: &str) {
        if uri.is_empty() {
            self.pen.link = 0;
            return;
        }
        if let Some(n) = self.links.lookup(id, uri) {
            self.pen.link = n;
            return;
        }
        if self.links.wants_sweep() {
            let mut used = vec![false; crate::links::MAX_LINKS + 1];
            let mut mark = |link: u16| used[usize::from(link)] = true;
            for grid in [&self.grid, &self.other] {
                for y in 0..grid.rows() {
                    grid.row(y).links().for_each(&mut mark);
                }
            }
            self.history.links().for_each(&mut mark);
            mark(self.pen.link);
            mark(self.saved.pen.link);
            mark(self.other_saved.pen.link);
            self.links.retain(&used);
        }
        self.pen.link = self.links.insert(id, uri);
    }

    /// 把画笔的保护属性打开或关上（DECSCA、SPA / EPA）。
    fn protect(&mut self, kind: Protection, on: bool) {
        self.pen.attrs.set(Attrs::PROTECTED, on);
        if on {
            self.protection = kind;
        }
    }

    /// CHT / HT：往右跳 n 个制表位。
    fn tab_forward(&mut self, n: u16) {
        let mut x = self.x;
        // 制表停在右边距上（光标已经在它右边时到屏幕边）。
        let limit = self.right_limit();
        for _ in 0..n.min(self.cols()) {
            x = self.tabs.next(x).min(limit);
        }
        // 已经在最后一列：光标不动，「待换行」也留着（xterm）。
        if x != self.x {
            self.move_to(x, self.y);
        }
    }

    /// CBT：往左跳 n 个制表位。
    fn tab_backward(&mut self, n: u16) {
        // 反向制表不看左边距（xterm；esctest2 的 CBT_IgnoresRegion）。
        let mut x = self.x;
        for _ in 0..n.min(self.cols()) {
            x = self.tabs.prev(x);
        }
        self.move_to(x, self.y);
    }

    /// DECALN（`ESC # 8`）：整屏填 `E`，边距复位，光标回到左上角。
    fn alignment_pattern(&mut self) {
        self.scroll_top = 0;
        self.scroll_bottom = self.rows() - 1;
        self.left = 0;
        self.right = self.cols() - 1;
        for y in 0..self.rows() {
            for x in 0..self.cols() {
                self.grid.put(x, y, 'E', Pen::DEFAULT, false);
            }
        }
        self.mark_all();
        self.move_to(0, 0);
    }

    /// REP：把上一个写下的字再写 n 次（折行、滚动都和连着写一样）。
    fn repeat(&mut self, n: u16) {
        let Some(c) = self.last_char else {
            return;
        };
        // 写满一遍之后再重复，每写满一行就滚一行、画面不再变化：封顶在写满一遍，外加零头（最后一行写到
        // 哪一列要对）。收窄了左右边距时只算边距里的格子——每折一行就滚一次，按整屏算会滚几千次——
        // 外加从边距右边出发时的一行。
        let width = u32::from(self.right - self.left + 1);
        let mut cap = width * u32::from(self.rows());
        if !self.full_width() {
            cap += u32::from(self.cols());
        }
        // 一行写几个字。
        let per_line = (width / if is_wide(c) { 2 } else { 1 }).max(1);
        let mut n = u32::from(n);
        if n > cap {
            n = cap + (n - cap) % per_line;
        }
        for _ in 0..n {
            // 每一个都是单独的字：重复出来的不和前一个拼成簇（两个区域指示符不该变成一面旗）。
            self.cluster = None;
            self.write_char(c);
        }
        // 也不让后面的码点并进重复出来的最后一个（REP 之后的 VS16 不该把它变宽）。
        self.cluster = None;
    }

    /// 切到备用屏。`?47`：不清屏；`?1047`：清屏；`?1049`：先保存光标（就是 DECSC，存在主屏的那个位置上——
    /// xterm 里 `?1049` 没有另外一份）再清屏。已经在备用屏时不再切换，但保存光标与清屏照做。
    pub(crate) fn enter_alt(&mut self, clear: bool, save_cursor: bool) {
        if save_cursor {
            self.save_cursor();
        }
        if clear {
            self.graphics.clear_store(true);
        }
        if !self.alt {
            std::mem::swap(&mut self.grid, &mut self.other);
            std::mem::swap(&mut self.saved, &mut self.other_saved);
            self.alt = true;
        }
        if clear {
            self.grid = Grid::new(self.cols(), self.rows());
        }
        self.mark_all();
    }

    /// 回到主屏（已在主屏时什么也不做）。`?1047`：先清备用屏；`?1049`：回去之后恢复光标（DECRC）。
    pub(crate) fn leave_alt(&mut self, clear: bool, restore_cursor: bool) {
        if !self.alt {
            return;
        }
        // `?1047` / `?1049` 离开备用屏：下次进来总是先清屏，它的图片不用留着占配额。
        if clear || restore_cursor {
            self.graphics.clear_store(true);
        }
        if clear {
            self.grid = Grid::new(self.cols(), self.rows());
        }
        std::mem::swap(&mut self.grid, &mut self.other);
        std::mem::swap(&mut self.saved, &mut self.other_saved);
        self.alt = false;
        if restore_cursor {
            self.restore_saved_cursor();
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

    pub fn main_grid_mut(&mut self) -> &mut Grid {
        if self.alt {
            &mut self.other
        } else {
            &mut self.grid
        }
    }

    /// 主屏、备用屏 Kitty 标志栈的栈顶。
    pub fn kitty_tops(&self) -> (u32, u32) {
        (
            self.kitty_main.last().copied().unwrap_or(0),
            self.kitty_alt.last().copied().unwrap_or(0),
        )
    }

    /// DECSC 保存的光标：(主屏的, 备用屏的)。在备用屏时，主屏的那份同时是 `?1049l` 要回到的位置。
    pub fn saved_cursors(&self) -> (SavedCursor, SavedCursor) {
        if self.alt {
            (self.other_saved, self.saved)
        } else {
            (self.saved, self.other_saved)
        }
    }

    /// 四个字符集槽里是什么、锁定在哪个槽。
    pub fn charsets(&self) -> ([crate::charset::Charset; 4], u8) {
        self.charsets.state()
    }

    pub fn pen(&self) -> Pen {
        self.pen
    }

    /// 左右边距（0 起，闭区间）；没开左右边距模式时是 None。
    pub fn lr_margins(&self) -> Option<(u16, u16)> {
        self.lr_mode.then_some((self.left, self.right))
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
            cell_px: self.cell_px,
            // 全复位清空历史，上限照旧。
            // 图片都清掉，宿主留着。
            graphics: {
                let mut graphics = std::mem::take(&mut self.graphics);
                graphics.clear_all();
                graphics
            },
            history: {
                // 用 `clear` 而不是换一个新的：行号与 `epoch` 要接着数。
                let mut history =
                    std::mem::replace(&mut self.history, crate::history::History::new(0));
                history.clear();
                history
            },
            commands: {
                let mut commands = std::mem::take(&mut self.commands);
                commands.clear();
                commands
            },
            title: std::mem::take(&mut self.title),
            palette: {
                // 程序改过的颜色都还原；宿主给的默认色留着。
                let mut palette = std::mem::take(&mut self.palette);
                palette.reset();
                palette
            },
            ..Screen::new(cols, rows)
        };
        if had_status {
            self.push_event(TermEvent::Status);
        }
    }

    pub(crate) fn reply(&mut self, bytes: &[u8]) {
        if self.replies.len() + bytes.len() <= MAX_REPLY_BYTES {
            self.replies.extend_from_slice(bytes);
        }
    }

    /// 把序列里的矩形（1 起的闭区间：上、左、下、右）变成屏幕上的行、列范围（0 起，半开）。
    /// 原点模式下行号从上边距算起，并且出不了区域（xterm）；超出屏幕的边夹到屏幕上。
    /// 夹完没有格子时两个范围是空的。
    pub(crate) fn rect(
        &self,
        (top, left, bottom, right): (u16, u16, u16, u16),
    ) -> (std::ops::Range<u16>, std::ops::Range<u16>) {
        let (first, last) = if self.origin {
            (self.scroll_top, self.scroll_bottom + 1)
        } else {
            (0, self.rows())
        };
        // 越界的坐标一个个夹回范围里（xterm 的 xtermParseRect）：左上角越界时落在最后一格上，
        // 不是变成空矩形。只有夹完之后右下仍然小于左上才什么都不做。
        let y0 = top.saturating_sub(1).saturating_add(first).min(last - 1);
        let y1 = bottom.saturating_add(first).min(last);
        // 原点模式下列也从左边距算起、出不了右边距。
        let (x_first, x_last) = if self.origin {
            (self.left, self.right + 1)
        } else {
            (0, self.cols())
        };
        let x0 = left
            .saturating_sub(1)
            .saturating_add(x_first)
            .min(x_last - 1);
        let x1 = right.saturating_add(x_first).min(x_last);
        if y0 >= y1 || x0 >= x1 {
            return (0..0, 0..0);
        }
        (y0..y1, x0..x1)
    }

    /// DECRQCRA 的应答 `DCS Pid ! ~ XXXX ST`：矩形里每一格的码点之和（16 位）。
    ///
    /// 算法是 xterm 334 起、`checksumExtension` 取 23 时的那一种（esctest2 按它判，见 `tools/esctest`）：
    /// 不取负、不把属性算进去、空白不省略、码点不截成 8 位、组合字符也加。空格与没写过的格都是 0x20；
    /// 宽字符算在头一格，后半格不算。
    fn report_checksum(&mut self, id: u16, rect: (u16, u16, u16, u16)) {
        let (ys, xs) = self.rect(rect);
        let mut sum: u32 = 0;
        for y in ys {
            for x in xs.clone() {
                let cell = self.grid.cell(x, y);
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

    /// XTREPORTSGR 的应答：矩形里所有格子共有的图形属性，写成一条 SGR。
    fn report_rendition(&mut self, rect: (u16, u16, u16, u16)) {
        let (ys, xs) = self.rect(rect);
        let grid = &self.grid;
        let pens = ys.flat_map(|y| xs.clone().map(move |x| grid.cell(x, y).pen));
        let params = crate::sgr::params_of(&crate::sgr::common(pens), crate::sgr::Dialect::Report);
        self.reply(format!("\x1b[{params}m").as_bytes());
    }

    /// DECSCUSR（`CSI Ps SP q`）：1 / 2 方块、3 / 4 下划线、5 / 6 竖线，单数闪、双数不闪；0 回到默认。
    fn set_cursor_style(&mut self, style: u16) {
        let (shape, blink) = match style {
            0 | 2 => (CursorShape::Block, false),
            1 => (CursorShape::Block, true),
            3 => (CursorShape::Underline, true),
            4 => (CursorShape::Underline, false),
            5 => (CursorShape::Bar, true),
            6 => (CursorShape::Bar, false),
            _ => return,
        };
        self.cursor_shape = shape;
        self.cursor_blink = blink;
        self.cursor_explicit = style != 0;
        self.mark_cursor();
    }

    /// 待取走的事件里至多一个 Bell、一个 Title（后到的标题替换先到的）。
    pub(crate) fn push_event(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Bell if self.events.contains(&TermEvent::Bell) => return,
            TermEvent::Bell => {}
            TermEvent::Title(_) => self.events.retain(|e| !matches!(e, TermEvent::Title(_))),
            // 目录也只留最后一个。
            TermEvent::Cwd { .. } => self.events.retain(|e| !matches!(e, TermEvent::Cwd { .. })),
            TermEvent::Status if self.events.contains(&TermEvent::Status) => return,
            TermEvent::Status
            | TermEvent::Osc9(_)
            | TermEvent::Notify { .. }
            | TermEvent::Clipboard { .. }
            | TermEvent::Mark { .. } => {}
        }
        self.events.push(ev);
    }

    /// ED / DECSED。参数 3（连滚动历史一起擦）不碰屏幕。
    fn erase_display(&mut self, mode: u16, selective: bool) {
        let (x, y, cols, rows) = (self.x, self.y, self.cols(), self.rows());
        match mode {
            0 => {
                self.erase_cells(y, x, cols, selective);
                for r in y + 1..rows {
                    self.erase_cells(r, 0, cols, selective);
                }
                self.forget_prompts(if x == 0 { y } else { y + 1 });
            }
            1 => {
                for r in 0..y {
                    self.erase_cells(r, 0, cols, selective);
                }
                self.erase_cells(y, 0, x + 1, selective);
            }
            2 => {
                for r in 0..rows {
                    self.erase_cells(r, 0, cols, selective);
                }
                // 别的擦除不碰图片（规范）；清屏要清，`clear` 才管用。
                if !selective {
                    self.graphics.clear_screen(self.alt);
                }
                self.forget_prompts(0);
            }
            // 清滚动历史；屏幕不动。
            3 => {
                self.history.clear();
                self.graphics.clear_history(false);
            }
            _ => {}
        }
    }

    /// 第 `from` 行起整行擦掉了：那里的提示符没了。shell 画提示符之前自己也会擦屏（zsh 发 `ESC[J`，
    /// Ctrl+L 清屏重画），所以还开着的提示符要是哪一行都不在了，就记到光标所在的行。
    fn forget_prompts(&mut self, from: u16) {
        if self.alt {
            return;
        }
        for y in from..self.rows() {
            let meta = self.grid.row_meta_mut(y);
            meta.command = 0;
            meta.marks = Default::default();
        }
        if let Some(id) = self.commands.at_prompt()
            && !(0..self.rows()).any(|y| self.grid.row_meta(y).command == id)
        {
            self.grid.row_meta_mut(self.y).command = id;
        }
    }

    /// EL / DECSEL。
    fn erase_line(&mut self, mode: u16, selective: bool) {
        let (x, y, cols) = (self.x, self.y, self.cols());
        match mode {
            0 => self.erase_cells(y, x, cols, selective),
            1 => self.erase_cells(y, 0, x + 1, selective),
            2 => self.erase_cells(y, 0, cols, selective),
            _ => {}
        }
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

    /// 在光标处写下一个字（已经过了字符集）。
    ///
    /// 默认（模式 2027 关）按码点：零宽码点并入前一格、光标不动；其余每个码点各占自己的宽度
    /// （ZWJ 之后的 emoji 也另占格子：与程序用 wcwidth 算出来的一致，ADR-0017）。
    /// 模式 2027 开着时按字素簇：不断开的码点并进刚写下的那一格，必要时把它从窄改成宽。
    fn write_char(&mut self, c: char) {
        if self.graphemes {
            let before = self.cluster.map_or(GraphemeState::default(), |cl| cl.state);
            let (boundary, state) = grapheme::step(before, c);
            if let Some(cl) = self.cluster.filter(|_| !boundary) {
                self.extend_cluster(cl, c, state);
                return;
            }
            // 一个新的簇。零宽的码点开不了头（落单的组合符号、簇作废之后才到的 ZWJ）：
            // 按默认规则并进光标前面那一格。
            if is_zero_width(c) {
                self.cluster = None;
                self.attach(c);
                return;
            }
            let wide = is_wide(c);
            self.cluster = self.place(c, wide).map(|(x, y)| ClusterAt {
                x,
                y,
                state,
                base: c,
                wide,
            });
            return;
        }
        if is_zero_width(c) {
            self.attach(c);
            return;
        }
        self.place(c, is_wide(c));
    }

    /// 把一个不断开的码点并进刚写下的簇；簇因此该变宽时把那一格改成宽的。
    ///
    /// 变宽的三种情形：VS16 接在能按 emoji 呈现的基字符后面；并进来的码点自己是宽的（肤色修饰符
    /// 接在按文本呈现的 emoji 后面、Prepend 后面跟一个汉字）；第二个区域指示符凑成一面旗。
    /// VS15 不改宽度（terminal-unicode-core）。
    fn extend_cluster(&mut self, mut cl: ClusterAt, c: char, state: GraphemeState) {
        if self.grid.append(cl.x, cl.y, c) {
            self.mark(cl.y);
        }
        cl.state = state;
        let regional = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
        let widens = (c == '\u{FE0F}' && in_table(EMOJI_VS_BASE, cl.base as u32))
            || is_wide(c)
            || (regional(c) && regional(cl.base));
        if !cl.wide && widens {
            cl = self.widen_cluster(cl);
        }
        self.cluster = Some(cl);
    }

    /// 把簇所在的窄格改成宽的。这时光标一定紧跟在它后面（簇只在紧接着写字时有效）。
    fn widen_cluster(&mut self, mut cl: ClusterAt) -> ClusterAt {
        let (x, y) = (cl.x, cl.y);
        // 这个簇能用到的最后一列：在右边距以内的是右边距，否则是屏幕边（和写字一样）。
        let last = if x <= self.right {
            self.right
        } else {
            self.cols() - 1
        };
        if x < last {
            // 多占右边一格：插入模式下把后面的内容推开，否则盖掉（和直接写一个宽字符一样）。
            if self.insert {
                self.grid
                    .insert_blanks_until(x + 1, y, 1, last + 1, self.pen);
            }
            self.grid.widen(x, y);
            self.mark(y);
            if x + 2 > last {
                self.x = last;
                self.wrap_pending = self.autowrap;
            } else {
                self.x = x + 2;
            }
            cl.wide = true;
        } else if self.autowrap && self.cols() >= 2 {
            // 在最后一列、放不下：整个簇搬到下一行行首（和写一个放不下的宽字符一样）。
            let cell = self.grid.cell(x, y);
            self.grid.erase(y, x, x + 1, self.pen);
            self.mark(y);
            self.wrap_around_wide();
            let (x, y) = (self.x, self.y);
            let last = self.right_limit();
            let mut chars = cell.text.as_str().chars();
            if let Some(base) = chars.next() {
                if self.insert {
                    self.grid.insert_blanks_until(x, y, 2, last + 1, self.pen);
                }
                self.grid.put(x, y, base, cell.pen, true);
                for extra in chars {
                    self.grid.append(x, y, extra);
                }
            }
            self.mark(y);
            if x + 2 > last {
                self.x = last;
                self.wrap_pending = true;
            } else {
                self.x = x + 2;
            }
            cl = ClusterAt {
                x,
                y,
                wide: true,
                ..cl
            };
        }
        // 没开自动换行、或只有一列：放不下就保持窄（规范说这种情形未定义）。
        cl
    }

    /// 最后一格放不下宽字符：空着它折到下一行。
    fn wrap_around_wide(&mut self) {
        self.wrap(true);
    }

    /// 折行：到下一行（到了下边距就滚），回到左边距。整行宽时记下「这一行和下一行本是一行」。
    fn wrap_line(&mut self) {
        self.wrap(false);
    }

    fn wrap(&mut self, hole: bool) {
        if self.full_width() {
            let full = self.cols() - u16::from(hole);
            let meta = self.grid.row_meta_mut(self.y);
            (meta.wrapped, meta.full) = (true, full);
        }
        // 先换行再回左边距：滚不滚要按折行之前光标在不在左右边距里算（xterm）。
        self.linefeed();
        self.move_to(self.left, self.y);
    }

    /// 把一个占 1 格或 2 格的字放在光标处并前进：折行、插入模式、宽字符都在这里。
    /// 返回它落在哪一格；放不下（一列宽的屏幕上的宽字符）时什么都不做。
    fn place(&mut self, c: char, wide: bool) -> Option<(u16, u16)> {
        if wide && self.cols() < 2 {
            return None;
        }
        if self.wrap_pending {
            self.wrap_line();
        }
        self.last_char = Some(c);
        if wide && self.x == self.right_limit() {
            if self.autowrap {
                let (x, y, pen) = (self.x, self.y, self.pen);
                self.grid.erase(y, x, x + 1, pen);
                self.mark(y);
                self.wrap_around_wide();
            } else {
                // 不折行：宽字符写在最后两格上。
                self.x -= 1;
            }
        }
        let (x, y) = (self.x, self.y);
        // 写到哪一列为止：在右边距以内的到右边距，已经在它右边的到屏幕边。
        let last = self.right_limit();
        let advance = if wide { 2 } else { 1 };
        if self.insert {
            self.grid
                .insert_blanks_until(x, y, advance, last + 1, self.pen);
        }
        self.grid.put(x, y, c, self.pen, wide);
        self.mark(y);
        if x + advance > last {
            self.x = last;
            // 关了自动换行：停在最后一列，下一个字覆盖它。
            self.wrap_pending = self.autowrap;
        } else {
            self.x = x + advance;
        }
        Some((x, y))
    }
}

/// 模式 2027 下刚写下的字素簇：落在哪一格、断点状态机走到哪、基字符是什么、现在是不是宽的。
#[derive(Clone, Copy, Debug)]
struct ClusterAt {
    x: u16,
    y: u16,
    state: GraphemeState,
    base: char,
    wide: bool,
}

/// 主屏的行数要变成 `rows` 时，行在屏幕与滚动历史之间的进出。返回内容上下移动了几行
///（负数 = 上移，顶上的行进了历史；正数 = 下移，从历史取回了几行）。之后调用方再把网格改成新尺寸。
fn fit_rows(
    grid: &mut Grid,
    history: &mut crate::history::History,
    cursor_y: u16,
    rows: u16,
) -> i32 {
    let (cols, old_rows) = (grid.cols(), grid.rows());
    if cursor_y >= rows {
        // 变矮到光标所在的行以上：保住光标行，顶上的行让出来。
        let n = cursor_y - rows + 1;
        for y in 0..n {
            history.push(grid.row(y), grid.row_meta(y));
        }
        grid.scroll_up(0, old_rows - 1, n, Pen::DEFAULT);
        return -i32::from(n);
    }
    if rows > old_rows {
        // 变高：历史里最近的行回到屏幕顶上（xterm 的做法），不够就在底下补空行。
        let n = usize::from(rows - old_rows).min(history.len()) as u16;
        if n > 0 {
            grid.resize(cols, rows);
            grid.scroll_down(0, rows - 1, n, Pen::DEFAULT);
            for y in (0..n).rev() {
                if let Some((cells, meta)) = history.pop(cols) {
                    grid.set_row(y, &cells, meta);
                }
            }
            return i32::from(n);
        }
    }
    0
}

/// 行号跟着内容移动 `shift` 行（不出屏幕顶）。
fn shifted(y: u16, shift: i32) -> u16 {
    u16::try_from(i32::from(y) + shift).unwrap_or(0)
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        let c = self.charsets.map(c);
        self.write_char(c);
    }

    /// 一段一段写到行尾，折行走原来的逻辑。只有一个字符的走 `print`：逐字节喂进来就是对照用的慢路径。
    fn print_ascii(&mut self, mut text: &[u8]) {
        if text.len() == 1 || self.insert || self.graphemes || !self.charsets.is_ascii() {
            for &b in text {
                self.print(char::from(b));
            }
            return;
        }
        self.last_char = text.last().map(|b| char::from(*b));
        while !text.is_empty() {
            if self.wrap_pending {
                self.wrap_line();
            }
            let (x, y, last) = (self.x, self.y, self.right_limit());
            let room = usize::from(last - x) + 1;
            let (now, later) = text.split_at(room.min(text.len()));
            self.grid.put_ascii(x, y, now, self.pen);
            self.mark(y);
            if now.len() == room {
                self.x = last;
                // 关了自动换行：停在最后一列，后面的字一个个覆盖它。
                self.wrap_pending = self.autowrap;
            } else {
                self.x = x + now.len() as u16;
            }
            text = later;
        }
    }

    fn execute(&mut self, byte: u8) {
        self.cluster = None;
        match byte {
            0x07 => self.push_event(TermEvent::Bell),
            0x08 => self.back(1),
            0x09 => self.tab_forward(1),
            // SO / SI：锁定到 G1 / G0。
            0x0E => self.charsets.lock(1),
            0x0F => self.charsets.lock(0),
            0x0A..=0x0C => {
                self.linefeed();
                // LNM：换行同时回到行首。
                if self.newline {
                    self.carriage_return();
                }
            }
            0x0D => self.carriage_return(),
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
        self.cluster = None;
        let arg = |i: usize, default: u16| params.main(i).filter(|&v| v != 0).unwrap_or(default);
        let raw = |i: usize| params.main(i).unwrap_or(0);
        if !intermediates.is_empty() {
            // DECRQCRA：`CSI Pid ; Pp ; Pt ; Pl ; Pb ; Pr * y`（页号 Pp 不看；矩形缺省是整屏）。
            if (private, intermediates, action) == (None, &b"*"[..], b'y') {
                let rect = (arg(2, 1), arg(3, 1), arg(4, u16::MAX), arg(5, u16::MAX));
                self.report_checksum(raw(0), rect);
            }
            match (private, intermediates, action) {
                // DECSTR。
                (None, b"!", b'p') => self.soft_reset(),
                // DECSCL（设一致性级别）：级别我们不模拟，但它附带的软复位要做——
                // 程序（和 esctest2 的 reset()）靠它回到已知状态。
                (None, b"\"", b'p') => self.soft_reset(),
                (None, b" ", b'q') => self.set_cursor_style(raw(0)),
                // XTREPORTSGR：`CSI Pt ; Pl ; Pb ; Pr # |`（矩形缺省是整屏）。
                (None, b"#", b'|') => {
                    self.report_rendition((
                        arg(0, 1),
                        arg(1, 1),
                        arg(2, u16::MAX),
                        arg(3, u16::MAX),
                    ));
                }
                // DECSCA：1 打开保护属性，0 / 2 关上。
                (None, b"\"", b'q') => self.protect(Protection::Dec, raw(0) == 1),
                // DECIC / DECDC：在光标所在的列插入 / 删除 n 列（上下边距之内的每一行，到右边距为止）。
                // 光标在边距之外时不做。
                (None, b"'", b'}') if self.in_scroll_region() => {
                    self.shift_columns(self.x, arg(0, 1), false);
                }
                (None, b"'", b'~') if self.in_scroll_region() => {
                    self.shift_columns(self.x, arg(0, 1), true);
                }
                // 矩形操作（`rect.rs`）：填充、擦除、选择性擦除、复制。
                (None, b"$", b'x') => self.fill_rect(params),
                (None, b"$", b'z') => self.erase_rect(params, false),
                (None, b"$", b'{') => self.erase_rect(params, true),
                (None, b"$", b'v') => self.copy_rect(params),
                // DECCARA / DECRARA：改 / 翻转矩形里的属性；DECSACE 定范围是流（0、1）还是矩形（2）。
                (None, b"$", b'r') => self.change_rect_attrs(params, false),
                (None, b"$", b't') => self.change_rect_attrs(params, true),
                (None, b"*", b'x') if raw(0) <= 2 => self.rect_extent = raw(0) as u8,
                // SL / SR：边距围出的矩形整个左 / 右挪 n 列。
                // 光标在边距之外时不做（xterm 的 xtermColScroll）。
                (None, b" ", b'@') if self.in_scroll_region() => {
                    self.shift_columns(self.left, arg(0, 1), true);
                }
                (None, b" ", b'A') if self.in_scroll_region() => {
                    self.shift_columns(self.left, arg(0, 1), false);
                }
                _ => {}
            }
            // DECRQM：`CSI Ps $ p`（ANSI）、`CSI ? Ps $ p`（DEC）→ `CSI [?] Ps ; Pm $ y`。
            if matches!(private, None | Some(b'?')) && (intermediates, action) == (&b"$"[..], b'p')
            {
                let dec = private.is_some();
                let state = self.mode_state(dec, raw(0)) as u8;
                let mark = if dec { "?" } else { "" };
                self.reply(format!("\x1b[{mark}{};{state}$y", raw(0)).as_bytes());
            }
            return;
        }
        let (x, y) = (self.x, self.y);
        match (private, action) {
            (None, b'A') => self.up(arg(0, 1)),
            (None, b'B') | (None, b'e') => self.down(arg(0, 1)),
            (None, b'C') | (None, b'a') => {
                self.move_to(x.saturating_add(arg(0, 1)).min(self.right_limit()), y);
            }
            (None, b'D') => self.back(arg(0, 1)),
            // CNL / CPL：下移 / 上移之后回到行首。
            (None, b'E') => {
                self.down(arg(0, 1));
                self.carriage_return();
            }
            (None, b'F') => {
                self.up(arg(0, 1));
                self.carriage_return();
            }
            (None, b'G') | (None, b'`') => self.goto_col(arg(0, 1) - 1),
            (None, b'd') => self.goto(x, arg(0, 1) - 1),
            (None, b'H') | (None, b'f') => self.goto(arg(1, 1) - 1, arg(0, 1) - 1),
            (None, b'b') => self.repeat(arg(0, 1)),
            // SCOSC / SCORC：和 DECSC / DECRC 是同一个保存位置。
            // （`CSI u` 带私有标记的几种是 Kitty 键盘协议，在下面。）
            // 开着左右边距模式时 `CSI s` 是 DECSLRM（设左右边距）；关着时不带参数的才是保存光标。
            (None, b's') if self.lr_mode => self.set_lr_margins(raw(0), raw(1)),
            (None, b's') if params.is_empty() => self.save_cursor(),
            (None, b'u') if params.is_empty() => self.restore_saved_cursor(),
            (None, b'J') => self.erase_display(raw(0), false),
            (None, b'K') => self.erase_line(raw(0), false),
            // DECSED / DECSEL：选择性擦除。
            (Some(b'?'), b'J') => self.erase_display(raw(0), true),
            (Some(b'?'), b'K') => self.erase_line(raw(0), true),
            (None, b'X') => self.erase_cells(y, x, x.saturating_add(arg(0, 1)), false),
            (None, b'I') => self.tab_forward(arg(0, 1)),
            (None, b'Z') => self.tab_backward(arg(0, 1)),
            // TBC：0 清光标处的制表位，3 全清。
            (None, b'g') => match raw(0) {
                0 => self.tabs.clear(x),
                3 => self.tabs.clear_all(),
                _ => {}
            },
            // ICH / DCH：只在左右边距之内做，只挪到右边距为止。
            (None, b'@') => {
                if self.in_lr() {
                    let end = self.right + 1;
                    self.grid
                        .insert_blanks_until(x, y, arg(0, 1), end, self.pen);
                    self.mark(y);
                }
                self.wrap_pending = false;
            }
            (None, b'P') => {
                if self.in_lr() {
                    let end = self.right + 1;
                    self.grid.delete_chars_until(x, y, arg(0, 1), end, self.pen);
                    self.mark(y);
                }
                self.wrap_pending = false;
            }
            (None, b'L') => self.insert_lines(arg(0, 1)),
            (None, b'M') => self.delete_lines(arg(0, 1)),
            (None, b'S') => self.scroll_up(self.scroll_top, arg(0, 1), true),
            (None, b'T') => {
                self.scroll_down(self.scroll_top, arg(0, 1));
                self.scroll_images(i32::from(arg(0, 1)));
            }
            (None, b'r') => {
                let rows = self.rows();
                let top = arg(0, 1) - 1;
                let bottom = arg(1, rows).min(rows) - 1;
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.home();
                }
            }
            (None, b'm') => crate::sgr::apply(&mut self.pen, params),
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
            (None, b'n') => self.report_status(raw(0)),
            (Some(b'?'), b'n') => self.report_dec_status(raw(0), raw(1)),
            (None, b't') => self.report_window(raw(0), raw(1)),
            (None, b'c') if raw(0) == 0 => self.report_primary_attributes(),
            (Some(b'>'), b'c') if raw(0) == 0 => self.report_secondary_attributes(),
            (Some(b'='), b'c') if raw(0) == 0 => self.report_tertiary_attributes(),
            (Some(b'>'), b'q') if raw(0) == 0 => self.report_version(),
            // XTSAVE / XTRESTORE：记下、恢复几个 DEC 模式的值（不带 `?` 的 `CSI s` / `CSI r` 是别的东西）。
            (Some(b'?'), b's' | b'r') => {
                for group in params.groups() {
                    if action == b's' {
                        self.save_mode(group[0]);
                    } else {
                        self.restore_mode(group[0]);
                    }
                }
            }
            // SM / RM（ANSI 模式）与 DECSET / DECRST（DEC 私有模式）：都查模式表。
            (None | Some(b'?'), b'h' | b'l') => {
                for group in params.groups() {
                    self.set_mode(private.is_some(), group[0], action == b'h');
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8) {
        self.cluster = None;
        if !intermediates.is_empty() {
            match (intermediates, byte) {
                (b"#", b'8') => self.alignment_pattern(),
                // 指定 G0–G3 的字符集。
                (b"(", f) => self.charsets.designate(0, f),
                (b")", f) => self.charsets.designate(1, f),
                (b"*", f) => self.charsets.designate(2, f),
                (b"+", f) => self.charsets.designate(3, f),
                _ => {}
            }
            return;
        }
        match byte {
            b'7' => self.save_cursor(),
            b'8' => self.restore_saved_cursor(),
            // DECBI / DECFI：光标左 / 右移一格；已经在左 / 右边距上（并且在上下边距之内）时，
            // 边距围出的矩形整个右 / 左挪一列。在边距之外的屏幕边上不动。
            b'6' => {
                if self.x == self.left && self.in_scroll_region() {
                    self.shift_columns(self.left, 1, false);
                } else if self.x > 0 {
                    self.move_to(self.x - 1, self.y);
                }
            }
            b'9' => {
                if self.x == self.right && self.in_scroll_region() {
                    self.shift_columns(self.left, 1, true);
                } else if self.x < self.cols() - 1 {
                    self.move_to(self.x + 1, self.y);
                }
            }
            // DECID：和 DA1 一样。
            b'Z' => self.report_primary_attributes(),
            // HTS：在光标这一列设制表位。
            b'H' => self.tabs.set(self.x),
            // LS2 / LS3：锁定到 G2 / G3；SS2 / SS3：只管下一个字符。
            b'n' => self.charsets.lock(2),
            b'o' => self.charsets.lock(3),
            b'N' => self.charsets.single_shift(2),
            b'O' => self.charsets.single_shift(3),
            // SPA / EPA：保护区的开始与结束。
            b'V' => self.protect(Protection::Iso, true),
            b'W' => self.protect(Protection::Iso, false),
            // DECKPAM / DECKPNM：和 `?66` 是同一个开关。
            b'=' => self.app_keypad = true,
            b'>' => self.app_keypad = false,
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

    fn dcs_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
        data: &[u8],
    ) {
        self.cluster = None;
        self.dcs_request(params, private, intermediates, action, data);
    }

    fn apc_dispatch(&mut self, data: &[u8]) {
        self.cluster = None;
        if let Some(data) = data.strip_prefix(b"G") {
            self.graphics_command(data);
        }
    }

    fn graphics_dropped(&mut self, data: &[u8], too_big: bool) {
        if let Some(reply) = self.graphics.dropped(data, too_big) {
            self.reply(reply.as_bytes());
        }
    }

    fn osc_dispatch(&mut self, data: &[u8], bell: bool) {
        self.cluster = None;
        self.osc(data, bell);
    }
}
