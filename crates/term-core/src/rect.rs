//! 矩形操作（VT400 的 rectangular area operations）：填充、擦除、选择性擦除、复制。
//!
//! 坐标的规则（`Screen::rect`）：参数是 1 起的 上；左；下；右，下与右缺省是最大值。原点模式下从上、左边距
//! 算起并且出不了边距；否则是屏幕坐标，越过屏幕的部分裁掉，边距不起作用。右下小于左上的矩形什么都不做。
//! 光标不动。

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
    /// 带 DECSCA 保护的格子不动（和 DECSED / DECSEL 同一套规则）。
    pub(crate) fn erase_rect(&mut self, params: &Params, selective: bool) {
        let (rows, cols) = self.rect_at(params, 0);
        // 擦除会取消「待换行」；矩形操作不该动光标的状态。
        let pending = self.wrap_pending;
        for y in rows {
            self.erase_cells(y, cols.start, cols.end, selective);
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
}
