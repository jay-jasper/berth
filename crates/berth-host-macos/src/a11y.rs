//! 读屏看到的文字：画面各行用换行拼成一段，下标按 UTF-16（NSString 的单位）。

/// 拼好的一段文字与各行的起点。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub value: String,
    /// 第 i 行从第几个 UTF-16 单位起；最后多一个，等于总长。
    starts: Vec<usize>,
}

impl Text {
    pub fn new(rows: &[String]) -> Text {
        let mut starts = Vec::with_capacity(rows.len() + 1);
        let mut at = 0;
        for (i, row) in rows.iter().enumerate() {
            starts.push(at);
            at += row.encode_utf16().count() + usize::from(i + 1 < rows.len());
        }
        starts.push(at);
        Text {
            value: rows.join("\n"),
            starts,
        }
    }

    pub fn len(&self) -> usize {
        self.starts.last().copied().unwrap_or(0)
    }

    fn lines(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    /// 下标在哪一行（超出的算最后一行）。
    pub fn line_for_index(&self, index: usize) -> usize {
        let after = self.starts[..self.lines()].partition_point(|&s| s <= index);
        after.saturating_sub(1)
    }

    /// 第 `line` 行的 (起点, 长度)，含行尾的换行；没有这一行时 None。
    pub fn range_for_line(&self, line: usize) -> Option<(usize, usize)> {
        (line < self.lines())
            .then(|| (self.starts[line], self.starts[line + 1] - self.starts[line]))
    }

    /// 光标 (行, 行内的 UTF-16 下标) 在整段里的下标。
    pub fn index_of(&self, (line, col): (u16, u16)) -> usize {
        match self.range_for_line(usize::from(line)) {
            Some((start, len)) => start + usize::from(col).min(len),
            None => self.len(),
        }
    }

    /// 一段 UTF-16 范围里的文字（越界的部分截掉；两头切在代理对中间时，那半个字不要）。
    pub fn slice(&self, start: usize, len: usize) -> String {
        let units: Vec<u16> = self.value.encode_utf16().collect();
        let low = |i: usize| units.get(i).is_some_and(|u| (0xDC00..0xE000).contains(u));
        let mut start = start.min(units.len());
        let mut end = start.saturating_add(len).min(units.len());
        if low(start) {
            start += 1;
        }
        if end > start && low(end) {
            end -= 1;
        }
        String::from_utf16_lossy(&units[start..end.max(start)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(rows: &[&str]) -> Text {
        Text::new(&rows.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn lines_and_ranges() {
        let t = text(&["$ ls", "中文", ""]);
        assert_eq!(t.value, "$ ls\n中文\n");
        assert_eq!(t.len(), 8);
        assert_eq!(t.range_for_line(0), Some((0, 5)));
        assert_eq!(t.range_for_line(1), Some((5, 3)));
        assert_eq!(t.range_for_line(2), Some((8, 0)));
        assert_eq!(t.range_for_line(3), None);
        assert_eq!(t.line_for_index(0), 0);
        assert_eq!(t.line_for_index(4), 0);
        assert_eq!(t.line_for_index(5), 1);
        assert_eq!(t.line_for_index(99), 2);
        assert_eq!(t.index_of((1, 1)), 6);
        assert_eq!(t.index_of((9, 0)), 8);
        assert_eq!(t.slice(5, 2), "中文");
        assert_eq!(t.slice(6, 99), "文\n");
    }

    #[test]
    fn empty_screen() {
        let t = text(&[]);
        assert_eq!(t.len(), 0);
        assert_eq!(t.line_for_index(3), 0);
        assert_eq!(t.range_for_line(0), None);
        assert_eq!(t.slice(0, 5), "");
    }

    #[test]
    fn surrogate_pairs_count_twice() {
        let t = text(&["a😀b", "c"]);
        assert_eq!(t.range_for_line(0), Some((0, 5)));
        assert_eq!(t.slice(1, 2), "😀");
        assert_eq!(t.slice(1, 1), "");
        assert_eq!(t.slice(2, 2), "b");
        assert_eq!(text(&["\u{fffd}"]).slice(0, 1), "\u{fffd}");
    }
}
