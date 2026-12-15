//! 矩形操作（VT400 的 rectangular area operations）：填充、擦除、选择性擦除、复制、改属性。
//!
//! 坐标的规则（`Screen::rect`）：参数是 1 起的 上；左；下；右，下与右缺省是最大值。原点模式下从上、左边距
//! 算起并且出不了边距；否则是屏幕坐标，越过屏幕的部分裁掉，边距不起作用。右下小于左上的矩形什么都不做。
//! 光标不动。

use crate::grid::{Attrs, CellWidth, Pen, Underline};
use crate::parser::Params;
use crate::screen::Screen;

impl Screen {
    /// 从第 `first` 个参数起的四个参数：上；左；下；右。
    fn rect_at(
        &self,
        params: &Params,
        first: usize,
    ) -> (std::ops::Range<u16>, std::ops::Range<u16>) {
        let arg = |i: usize, default: u16| {
            params
                .main(first + i)
                .filter(|&v| v != 0)
                .unwrap_or(default)
        };
        self.rect((arg(0, 1), arg(1, 1), arg(2, u16::MAX), arg(3, u16::MAX)))
    }

    /// DECFRA（`CSI Pc ; Pt ; Pl ; Pb ; Pr $ x`）：用字符 Pc 与当前的画笔填满矩形。
    /// Pc 缺省是空格；不是可打印字符（32–126、160–255 之外）的整条不做。
    pub(crate) fn fill_rect(&mut self, params: &Params) {
        let code = params.main(0).filter(|&v| v != 0).unwrap_or(32);
        if !matches!(code, 32..=126 | 160..=255) {
            return;
        }
        let c = char::from(code as u8);
        let (rows, cols) = self.rect_at(params, 1);
        let pen = self.pen;
        for y in rows {
            for x in cols.clone() {
                self.grid.put(x, y, c, pen, false);
            }
            self.mark(y);
        }
    }

    /// DECERA（`$ z`）/ DECSERA（`$ {`）：把矩形擦成空白。`selective` 是选择性擦除——
    /// 带 DECSCA 保护的格子不动（和 DECSED / DECSEL 同一套规则）；DECERA 什么保护都不管（xterm）。
    pub(crate) fn erase_rect(&mut self, params: &Params, selective: bool) {
        let (rows, cols) = self.rect_at(params, 0);
        // 擦除会取消「待换行」；矩形操作不该动光标的状态。
        let pending = self.wrap_pending;
        for y in rows {
            if selective {
                self.erase_cells(y, cols.start, cols.end, true);
            } else {
                self.grid.erase(y, cols.start, cols.end, self.pen);
                self.mark(y);
            }
        }
        self.wrap_pending = pending;
    }

    /// DECCRA（`CSI Pts ; Pls ; Pbs ; Prs ; Pps ; Ptd ; Pld ; Ppd $ v`）：把源矩形拷到目的位置。
    /// 页号（Pps、Ppd）不看。目的出了屏幕（原点模式下出了边距）的部分裁掉。
    pub(crate) fn copy_rect(&mut self, params: &Params) {
        let (rows, cols) = self.rect_at(params, 0);
        if rows.is_empty() || cols.is_empty() {
            return;
        }
        let arg = |i: usize| params.main(i).filter(|&v| v != 0).unwrap_or(1);
        // 目的的左上角走同一套坐标规则：当成一个 1×1 的矩形来解析。
        let (dst_rows, dst_cols) = self.rect((arg(5), arg(6), arg(5), arg(6)));
        if dst_rows.is_empty() || dst_cols.is_empty() {
            return;
        }
        // 能写到哪里为止：整屏，或者原点模式下的边距。
        let (max_rows, max_cols) = self.rect((1, 1, u16::MAX, u16::MAX));
        let height = rows.end - rows.start;
        self.grid.copy_rect(
            rows,
            cols,
            (dst_cols.start, dst_rows.start),
            (max_cols.end, max_rows.end),
        );
        let last = dst_rows
            .start
            .saturating_add(height - 1)
            .min(max_rows.end - 1);
        self.mark_rows(dst_rows.start, last);
    }

    /// DECCARA（`CSI Pt ; Pl ; Pb ; Pr ; Ps… $ r`）与 DECRARA（`… $ t`，`reverse`）：改范围内每一格的属性。
    ///
    /// 只管四种属性（DEC STD 070）：粗体、下划线、闪烁、反显。DECCARA 的 Ps 是 SGR 的写法——
    /// 0 四个都关，1 / 4 / 5 / 7 开，22 / 24 / 25 / 27 关；DECRARA 的 Ps 是「翻转哪个」——0 四个都翻，
    /// 1 / 4 / 5 / 7 翻一个。别的参数不认，颜色不动。
    ///
    /// 范围由 DECSACE 定：矩形（2），或者「流」（0 / 1）——从左上角那一格顺着读到右下角那一格，
    /// 中间的行取屏幕的整行（原点模式下也是整行，不限在左右边距里；esctest2 的
    /// DECCARA_respectsOriginMode 流模式如此期望）。
    pub(crate) fn change_rect_attrs(&mut self, params: &Params, reverse: bool) {
        const FLAGS: [(u16, u16, u16); 3] = [
            (1, 22, Attrs::BOLD),
            (5, 25, Attrs::BLINK),
            (7, 27, Attrs::INVERSE),
        ];
        // 先把参数折成一个对画笔的操作：每种属性「开 / 关 / 翻 / 不动」。
        #[derive(Clone, Copy, PartialEq)]
        enum Op {
            Keep,
            On,
            Off,
            Flip,
        }
        let mut ops = [Op::Keep; 4]; // 粗体、闪烁、反显、下划线
        let codes: Vec<u16> = params.groups().skip(4).map(|g| g[0]).collect();
        let codes = if codes.is_empty() { vec![0] } else { codes };
        for code in codes {
            let flip = |op: Op| if op == Op::Flip { Op::Keep } else { Op::Flip };
            match (code, reverse) {
                (0, false) => ops = [Op::Off; 4],
                (0, true) => ops = ops.map(flip),
                (4, false) => ops[3] = Op::On,
                (24, false) => ops[3] = Op::Off,
                (4, true) => ops[3] = flip(ops[3]),
                _ => {
                    for (i, (on, off, _)) in FLAGS.iter().enumerate() {
                        if code == *on {
                            ops[i] = if reverse { flip(ops[i]) } else { Op::On };
                        } else if code == *off && !reverse {
                            ops[i] = Op::Off;
                        }
                    }
                }
            }
        }
        let apply = |pen: &mut Pen| {
            for (i, (_, _, flag)) in FLAGS.iter().enumerate() {
                match ops[i] {
                    Op::Keep => {}
                    Op::On => pen.attrs.set(*flag, true),
                    Op::Off => pen.attrs.set(*flag, false),
                    Op::Flip => pen.attrs.set(*flag, !pen.attrs.has(*flag)),
                }
            }
            let underlined = pen.attrs.underline != Underline::None;
            let want = match ops[3] {
                Op::Keep => return,
                Op::On => true,
                Op::Off => false,
                Op::Flip => !underlined,
            };
            if want != underlined {
                pen.attrs.underline = if want {
                    Underline::Single
                } else {
                    Underline::None
                };
            }
        };
        let (rows, cols) = self.rect_at(params, 0);
        if rows.is_empty() || cols.is_empty() {
            return;
        }
        let line = 0..self.grid.cols();
        let (first, last) = (rows.start, rows.end - 1);
        for y in rows {
            let span = if self.rect_extent == 2 {
                cols.clone()
            } else {
                let start = if y == first { cols.start } else { line.start };
                let end = if y == last { cols.end } else { line.end };
                start..end
            };
            // shortcut: DEC STD 070 说流模式不碰「未占用」的格子（从没写过字的），我们的单元格分不出
            // 没写过的格子与空格，都改；S4b 的 8 字节单元格有这个信息时补上。
            // 范围的边切到宽字符时整个字一起改：两半的属性不一样没法画，也没法回放。
            let half =
                |x: u16| x < self.grid.cols() && self.grid.cell(x, y).width == CellWidth::WideTail;
            let start = span.start - u16::from(half(span.start));
            let end = span.end + u16::from(half(span.end));
            for x in start..end {
                self.grid.edit_pen(x, y, apply);
            }
            self.mark(y);
        }
    }
}
