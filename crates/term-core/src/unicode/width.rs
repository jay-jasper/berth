//! 默认（wcwidth 兼容）规则下一个码点占几格：每个码点各算各的，不看前后（ADR-0017）。
//! 规则在生成器里（`tools/gen-unicode` 的 `zero_width` / `wide`），这里只查表。

use std::cmp::Ordering;

use super::tables::{WIDE, ZERO_WIDTH};

/// `cp` 落在这张有序区间表里吗？
pub(super) fn in_table(table: &[(u32, u32)], cp: u32) -> bool {
    table
        .binary_search_by(|&(first, last)| {
            if cp < first {
                Ordering::Greater
            } else if cp > last {
                Ordering::Less
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}

/// 两张表里最小的码点：比它小的都是一格，不用查表（ASCII 与拉丁文的快路径）。
const FIRST_TABLED: u32 = 0x300;

/// 这个码点占几格：0（并进前一格）、1 或 2。控制字符不该到这里；到了按一格算。
pub fn char_width(c: char) -> u8 {
    let cp = c as u32;
    if cp < FIRST_TABLED {
        1
    } else if in_table(ZERO_WIDTH, cp) {
        0
    } else if in_table(WIDE, cp) {
        2
    } else {
        1
    }
}

/// 占两格的字符。零宽优先：`is_zero_width(c)` 为真时本函数为假。
pub fn is_wide(c: char) -> bool {
    char_width(c) == 2
}

/// 不占格的字符：组合符号、变体选择符、ZWJ 等格式控制符、谚文的中声与终声。
pub fn is_zero_width(c: char) -> bool {
    char_width(c) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_below_the_fast_path_boundary_is_tabled() {
        // 快路径的前提：两张表都从 U+0300 或更后面开始。换 Unicode 版本后表变了，这里会先报出来。
        assert!(ZERO_WIDTH[0].0 >= FIRST_TABLED, "{:X}", ZERO_WIDTH[0].0);
        assert!(WIDE[0].0 >= FIRST_TABLED, "{:X}", WIDE[0].0);
    }

    #[test]
    fn tables_are_sorted_disjoint_and_do_not_overlap_each_other() {
        for table in [ZERO_WIDTH, WIDE] {
            for pair in table.windows(2) {
                assert!(
                    pair[0].0 <= pair[0].1 && pair[0].1 + 1 < pair[1].0,
                    "{pair:X?}"
                );
            }
        }
        for &(first, last) in ZERO_WIDTH {
            assert!(!in_table(WIDE, first) && !in_table(WIDE, last), "{first:X}");
        }
    }
}
