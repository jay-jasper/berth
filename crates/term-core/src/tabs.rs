//! 制表位（S4a 规格 6.3）：每列一位，默认每 8 列一个。主屏、备用屏共用一套（xterm）。

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabStops {
    stops: Vec<bool>,
}

/// 默认的制表位：第 1、9、17…… 列（0 起就是 0、8、16……）。
fn default_stop(x: usize) -> bool {
    x.is_multiple_of(8)
}

impl TabStops {
    pub fn new(cols: u16) -> TabStops {
        TabStops {
            stops: (0..cols as usize).map(default_stop).collect(),
        }
    }

    /// 变窄：切掉的列连同上面的制表位一起没了；变宽：新出现的列按默认的来（xterm）。
    pub fn resize(&mut self, cols: u16) {
        let old = self.stops.len();
        self.stops.truncate(cols as usize);
        self.stops.extend((old..cols as usize).map(default_stop));
    }

    /// HTS：在这一列设一个。
    pub fn set(&mut self, x: u16) {
        if let Some(stop) = self.stops.get_mut(x as usize) {
            *stop = true;
        }
    }

    /// TBC 0：清掉这一列的。
    pub fn clear(&mut self, x: u16) {
        if let Some(stop) = self.stops.get_mut(x as usize) {
            *stop = false;
        }
    }

    /// TBC 3：全清。
    pub fn clear_all(&mut self) {
        self.stops.iter_mut().for_each(|s| *s = false);
    }

    /// x 右边的下一个制表位；没有就是最后一列。
    pub fn next(&self, x: u16) -> u16 {
        let last = self.stops.len().saturating_sub(1);
        let from = (x as usize + 1).min(self.stops.len());
        self.stops[from..]
            .iter()
            .position(|&s| s)
            .map_or(last, |i| from + i) as u16
    }

    /// x 左边的上一个制表位；没有就是第一列。
    pub fn prev(&self, x: u16) -> u16 {
        let upto = (x as usize).min(self.stops.len());
        self.stops[..upto].iter().rposition(|&s| s).unwrap_or(0) as u16
    }

    /// 是不是还是默认的那一套（attach 只在不是的时候才恢复）。
    pub fn is_default(&self) -> bool {
        self.stops
            .iter()
            .enumerate()
            .all(|(x, &s)| s == default_stop(x))
    }

    /// 设了制表位的列。
    pub fn columns(&self) -> impl Iterator<Item = u16> + '_ {
        self.stops
            .iter()
            .enumerate()
            .filter(|(_, s)| **s)
            .map(|(x, _)| x as u16)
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
    fn resize_gives_new_columns_default_stops() {
        let mut t = TabStops::new(20);
        t.clear_all();
        t.set(3);
        assert!(!t.is_default());
        t.resize(30);
        assert_eq!(t.columns().collect::<Vec<_>>(), [3, 24]);
        t.resize(2);
        assert_eq!(t.columns().count(), 0);
        t.resize(10);
        assert_eq!(t.columns().collect::<Vec<_>>(), [8]);
    }
}
