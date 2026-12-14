//! 制表位（S4a 规格 6.3）：每列一位，默认每 8 列一个。主屏、备用屏共用一套（xterm）。

/// 位图按最大宽度留着，屏幕只用前 `cols` 列：窗口变窄再变宽，程序设的制表位还在（xterm 也不随宽度截断）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabStops {
    stops: Vec<bool>,
    cols: u16,
}

/// 默认的制表位：第 1、9、17…… 列（0 起就是 0、8、16……）。
fn default_stop(x: usize) -> bool {
    x.is_multiple_of(8)
}

impl TabStops {
    pub fn new(cols: u16) -> TabStops {
        TabStops {
            stops: (0..usize::from(crate::terminal::MAX_COLS))
                .map(default_stop)
                .collect(),
            cols: cols.min(crate::terminal::MAX_COLS),
        }
    }

    /// 屏幕宽度变了：制表位不动，只是能用到的列变了。
    pub fn resize(&mut self, cols: u16) {
        self.cols = cols.min(crate::terminal::MAX_COLS);
    }

    /// 屏幕上的那一段。
    fn visible(&self) -> &[bool] {
        &self.stops[..usize::from(self.cols)]
    }

    /// HTS：在这一列设一个。
    pub fn set(&mut self, x: u16) {
        if x < self.cols {
            self.stops[usize::from(x)] = true;
        }
    }

    /// TBC 0：清掉这一列的。
    pub fn clear(&mut self, x: u16) {
        if x < self.cols {
            self.stops[usize::from(x)] = false;
        }
    }

    /// TBC 3：全清（屏幕之外的也清）。
    pub fn clear_all(&mut self) {
        self.stops.iter_mut().for_each(|s| *s = false);
    }

    /// x 右边的下一个制表位；没有就是最后一列。
    pub fn next(&self, x: u16) -> u16 {
        let visible = self.visible();
        let last = visible.len().saturating_sub(1);
        let from = (usize::from(x) + 1).min(visible.len());
        visible[from..]
            .iter()
            .position(|&s| s)
            .map_or(last, |i| from + i) as u16
    }

    /// x 左边的上一个制表位；没有就是第一列。
    pub fn prev(&self, x: u16) -> u16 {
        let visible = self.visible();
        let upto = usize::from(x).min(visible.len());
        visible[..upto].iter().rposition(|&s| s).unwrap_or(0) as u16
    }

    /// 是不是还是默认的那一套（attach 只在不是的时候才恢复）。屏幕之外的也算：变宽之后它们会露出来。
    pub fn is_default(&self) -> bool {
        self.stops
            .iter()
            .enumerate()
            .all(|(x, &s)| s == default_stop(x))
    }

    /// 屏幕上设了制表位的列。
    #[cfg(test)]
    pub fn columns(&self) -> impl Iterator<Item = u16> + '_ {
        self.visible()
            .iter()
            .enumerate()
            .filter(|(_, s)| **s)
            .map(|(x, _)| x as u16)
    }

    /// 屏幕上与默认不同的列：(列, 那里现在有没有制表位)。
    pub fn changed(&self) -> impl Iterator<Item = (u16, bool)> + '_ {
        self.visible()
            .iter()
            .enumerate()
            .filter(|(x, s)| **s != default_stop(*x))
            .map(|(x, s)| (x as u16, *s))
    }

    /// 这一列默认有没有制表位。
    pub fn is_default_stop(x: u16) -> bool {
        default_stop(usize::from(x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_and_prev_at_the_edges() {
        let t = TabStops::new(20);
        assert_eq!(
            (t.next(0), t.next(7), t.next(8), t.next(16), t.next(19)),
            (8, 8, 16, 19, 19)
        );
        assert_eq!(
            (t.prev(0), t.prev(1), t.prev(8), t.prev(9), t.prev(19)),
            (0, 0, 0, 8, 16)
        );
        // 一列宽、越界的列都不出错。
        let one = TabStops::new(1);
        assert_eq!(
            (one.next(0), one.prev(0), one.next(9), one.prev(9)),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn stops_outlive_a_narrower_screen() {
        let mut t = TabStops::new(20);
        t.clear_all();
        t.set(3);
        t.set(15);
        assert!(!t.is_default());
        t.resize(10);
        assert_eq!(t.columns().collect::<Vec<_>>(), [3]);
        assert_eq!((t.next(3), t.prev(9)), (9, 3));
        // 屏幕之外的列设不了、清不了。
        t.set(15);
        t.clear(15);
        t.resize(20);
        assert_eq!(t.columns().collect::<Vec<_>>(), [3, 15]);
    }
}
