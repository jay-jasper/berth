//! 画布没有镜像可画时的文字提示（没有 pane、断开重连中）：生成一个居中的文字网格。

use term_core::width::{is_wide, is_zero_width};
use term_core::{CellWidth, Color, RenderCell, RenderGrid};

/// `lines` 整体垂直居中、每行水平居中；默认样式、无光标。宽字符占两格，放不下的部分截掉。
pub fn message_grid(cols: u16, rows: u16, lines: &[&str]) -> RenderGrid {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let blank = || {
        RenderCell::new(
            " ",
            Color::Default,
            Color::Default,
            false,
            false,
            CellWidth::Narrow,
        )
    };
    let mut cells = vec![blank(); usize::from(cols) * usize::from(rows)];
    let top = usize::from(rows).saturating_sub(lines.len()) / 2;
    for (i, line) in lines.iter().enumerate() {
        let y = top + i;
        if y >= usize::from(rows) {
            break;
        }
        // 先截到放得下，再按截后的宽度居中。
        let mut glyphs: Vec<(char, usize)> = Vec::new();
        let mut width = 0;
        for c in line.chars().filter(|c| !is_zero_width(*c)) {
            let w = if is_wide(c) { 2 } else { 1 };
            if width + w > usize::from(cols) {
                break;
            }
            glyphs.push((c, w));
            width += w;
        }
        let mut x = (usize::from(cols) - width) / 2;
        let base = y * usize::from(cols);
        let mut buf = [0u8; 4];
        for (c, w) in glyphs {
            let text = c.encode_utf8(&mut buf);
            if w == 2 {
                cells[base + x] = RenderCell::new(
                    text,
                    Color::Default,
                    Color::Default,
                    false,
                    false,
                    CellWidth::WideHead,
                );
                cells[base + x + 1] = RenderCell::new(
                    "",
                    Color::Default,
                    Color::Default,
                    false,
                    false,
                    CellWidth::WideTail,
                );
            } else {
                cells[base + x] = RenderCell::new(
                    text,
                    Color::Default,
                    Color::Default,
                    false,
                    false,
                    CellWidth::Narrow,
                );
            }
            x += w;
        }
    }
    RenderGrid {
        cols,
        rows,
        cells,
        cursor: None,
    }
}

/// 把 `text` 居中写进网格的最后一行（整行反色，盖住原来的内容）：断线时提示用户，
/// 上面的旧画面保持可见。
pub fn with_notice(grid: &mut RenderGrid, text: &str) {
    let line = message_grid(grid.cols, 1, &[text]);
    let cols = usize::from(grid.cols);
    let base = (usize::from(grid.rows) - 1) * cols;
    for (i, c) in line.cells.iter().enumerate() {
        grid.cells[base + i] = RenderCell::new(
            c.text(),
            Color::Default,
            Color::Default,
            false,
            true,
            c.width(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{message_grid, with_notice};

    #[test]
    fn message_is_centered() {
        let g = message_grid(20, 5, &["hi"]);
        let row: String = (0..20).map(|x| g.cell(x, 2).text()).collect();
        assert_eq!(row.trim(), "hi");
        assert_eq!(row.find('h'), Some(9));
        assert!(g.cursor.is_none());
    }

    #[test]
    fn notice_replaces_the_bottom_row() {
        let mut g = message_grid(20, 3, &["", "", ""]);
        g.cells[0] = term_core::RenderCell::new(
            "x",
            term_core::Color::Default,
            term_core::Color::Default,
            false,
            false,
            term_core::CellWidth::Narrow,
        );
        with_notice(&mut g, "gone");
        let bottom: String = (0..20).map(|x| g.cell(x, 2).text()).collect();
        assert_eq!(bottom.trim(), "gone");
        assert_eq!(g.cell(0, 0).text(), "x"); // 其余行不动
        assert!(
            g.cell(8, 2).inverse(),
            "notice is drawn inverted to stand out"
        );
    }

    #[test]
    fn wide_text_takes_two_cells_and_long_lines_are_cut() {
        let g = message_grid(6, 1, &["没有 pane"]);
        assert_eq!(g.cell(0, 0).width(), term_core::CellWidth::WideHead);
        assert_eq!(g.cell(0, 0).text(), "没");
        assert_eq!((g.cols, g.rows), (6, 1));
    }
}
