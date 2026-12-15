//! 字符集（S4a 规格 6.3）：G0–G3 四个槽，当前用哪个（SI / SO / LS2 / LS3），以及只管下一个字符的
//! 单次切换（SS2 / SS3）。只实现 DEC 特殊图形（画线字符）——ncurses 靠它画框；别的字符集当 ASCII。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Charset {
    #[default]
    Ascii,
    /// DEC Special Graphics（`ESC ( 0`）。
    DecSpecial,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Charsets {
    slots: [Charset; 4],
    /// 当前锁定在哪个槽（GL）。
    active: u8,
    /// 单次切换：下一个字符用这个槽。
    single: Option<u8>,
}

/// DEC 特殊图形 0x5F–0x7E 对应的 Unicode（xterm ctlseqs 的 "DEC Special Character and Line Drawing Set"；
/// VT100 手册表 3-9）。0x5F 是空白。
const DEC_SPECIAL: [char; 32] = [
    ' ', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─',
    '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

impl Charsets {
    /// 四个槽都是 ASCII，锁定在 G0。
    pub const DEFAULT: Charsets = Charsets {
        slots: [Charset::Ascii; 4],
        active: 0,
        single: None,
    };

    /// `ESC ( F`、`ESC ) F`、`ESC * F`、`ESC + F`：把槽 `slot` 指定成终结字节 `F` 表示的字符集。
    pub fn designate(&mut self, slot: usize, final_byte: u8) {
        self.slots[slot] = match final_byte {
            b'0' => Charset::DecSpecial,
            _ => Charset::Ascii,
        };
    }

    /// SI（0）、SO（1）、LS2（2）、LS3（3）。
    pub fn lock(&mut self, slot: u8) {
        self.active = slot;
    }

    /// SS2（2）、SS3（3）。
    pub fn single_shift(&mut self, slot: u8) {
        self.single = Some(slot);
    }

    /// 一个要写下的字符经过字符集之后是什么。只有 ASCII 的可打印字符受影响。
    pub fn map(&mut self, c: char) -> char {
        let slot = self.single.take().unwrap_or(self.active);
        match (self.slots[usize::from(slot)], c) {
            (Charset::DecSpecial, '\u{5F}'..='\u{7E}') => DEC_SPECIAL[c as usize - 0x5F],
            _ => c,
        }
    }

    /// 接下来的 ASCII 字符原样写下。
    pub fn is_ascii(&self) -> bool {
        self.single.is_none() && self.slots[usize::from(self.active)] == Charset::Ascii
    }

    /// 槽里是什么、锁定在哪个槽（attach 恢复用）。
    pub fn state(&self) -> ([Charset; 4], u8) {
        (self.slots, self.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_covers_the_whole_range() {
        let mut c = Charsets::default();
        c.designate(0, b'0');
        assert_eq!(c.map('\u{5E}'), '\u{5E}');
        assert_eq!(c.map('\u{5F}'), ' ');
        assert_eq!(c.map('\u{7E}'), '·');
        assert_eq!(c.map('\u{7F}'), '\u{7F}');
        // 表里没有重复（抄错一格最容易出的错）。
        for (i, a) in DEC_SPECIAL.iter().enumerate() {
            assert!(!DEC_SPECIAL[i + 1..].contains(a), "{a} appears twice");
        }
    }
}
