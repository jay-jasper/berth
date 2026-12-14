//! 扩展字素簇的断点（UAX #29），一次喂一个码点：`step(状态, 码点)` 回答「这个码点前面断不断」。
//!
//! 规则（括号里是 UAX #29 的编号）：
//!
//! | 前一个 | 这一个 | 断？ |
//! |---|---|---|
//! | （开头） | 任意 | 断（GB1） |
//! | CR | LF | 不断（GB3） |
//! | Control / CR / LF | 任意 | 断（GB4） |
//! | 任意 | Control / CR / LF | 断（GB5） |
//! | L | L / V / LV / LVT | 不断（GB6） |
//! | LV / V | V / T | 不断（GB7） |
//! | LVT / T | T | 不断（GB8） |
//! | 任意 | Extend / ZWJ | 不断（GB9） |
//! | 任意 | SpacingMark | 不断（GB9a） |
//! | Prepend | 任意 | 不断（GB9b） |
//! | Linker Extender* | 辅音 | 不断（GB9c，印度系文字的合体辅音；Unicode 18 的写法，不要求前面有辅音） |
//! | Extended_Pictographic Extend* ZWJ | Extended_Pictographic | 不断（GB11，ZWJ 序列） |
//! | 奇数个 Regional_Indicator | Regional_Indicator | 不断（GB12 / GB13，旗帜是一对） |
//! | 其余 | | 断（GB999） |
//!
//! 带「回看」的三条（GB9c、GB11、GB12 / 13）靠状态里的三个小字段记进度，不回头看文字。
//! GB9c 里的 Linker / Extender / 辅音是 Indic_Conjunct_Break 属性的三个值（ZWJ 算 Extender，ZWNJ 不算）。

use super::tables::{
    EXTENDED_PICTOGRAPHIC, GRAPHEME_BREAK, Gcb, INCB_CONSONANT, INCB_EXTEND, INCB_LINKER,
};
use super::width::in_table;

/// 一个码点的断点类别。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Class {
    /// 还没有前一个码点。
    #[default]
    Start,
    Other,
    Cr,
    Lf,
    Control,
    Extend,
    Zwj,
    RegionalIndicator,
    Prepend,
    SpacingMark,
    L,
    V,
    T,
    Lv,
    Lvt,
}

/// GB11 的进度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pictographic {
    #[default]
    None,
    /// 刚过了 `Extended_Pictographic Extend*`。
    Seen,
    /// 刚过了 `Extended_Pictographic Extend* ZWJ`：下一个 Extended_Pictographic 不断。
    Joined,
}

/// 断点状态机的状态：到上一个码点为止记下的东西。`Default` = 一段文字的开头。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphemeState {
    prev: Class,
    /// 紧挨着的前面有奇数个 Regional_Indicator。
    odd_regional: bool,
    pictographic: Pictographic,
    /// GB9c：刚过了 `Linker Extender*`，下一个辅音不断。
    linked: bool,
}

fn class_of(c: char) -> Class {
    let cp = c as u32;
    // 可打印的 ASCII：不查表。
    if (0x20..0x7F).contains(&cp) {
        return Class::Other;
    }
    match cp {
        0x200D => return Class::Zwj,
        // 谚文音节：能被 28 整除的是 LV（没有终声），其余是 LVT。生成器核对过 UCD 确实如此。
        0xAC00..=0xD7A3 => {
            return if (cp - 0xAC00).is_multiple_of(28) {
                Class::Lv
            } else {
                Class::Lvt
            };
        }
        _ => {}
    }
    let found = GRAPHEME_BREAK.binary_search_by(|&(first, last, _)| {
        if cp < first {
            std::cmp::Ordering::Greater
        } else if cp > last {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    });
    match found.map(|i| GRAPHEME_BREAK[i].2) {
        Err(_) => Class::Other,
        Ok(Gcb::Prepend) => Class::Prepend,
        Ok(Gcb::CR) => Class::Cr,
        Ok(Gcb::LF) => Class::Lf,
        Ok(Gcb::Control) => Class::Control,
        Ok(Gcb::Extend) => Class::Extend,
        Ok(Gcb::RegionalIndicator) => Class::RegionalIndicator,
        Ok(Gcb::SpacingMark) => Class::SpacingMark,
        Ok(Gcb::L) => Class::L,
        Ok(Gcb::V) => Class::V,
        Ok(Gcb::T) => Class::T,
    }
}

/// 喂一个码点：返回「它前面断不断」（真 = 它开始一个新的簇）与新的状态。
pub fn step(state: GraphemeState, c: char) -> (bool, GraphemeState) {
    use Class::*;
    let cp = c as u32;
    let class = class_of(c);
    // 这三张表只在 0x300 之后有东西，除了几个 ASCII 的 Extended_Pictographic（©、® 等在 0xA9、0xAE）。
    let (pictographic, consonant, linker, conjunct_extend) = if cp < 0xA9 {
        (false, false, false, false)
    } else {
        (
            in_table(EXTENDED_PICTOGRAPHIC, cp),
            in_table(INCB_CONSONANT, cp),
            in_table(INCB_LINKER, cp),
            in_table(INCB_EXTEND, cp),
        )
    };
    let boundary = match (state.prev, class) {
        (Start, _) => true,
        (Cr, Lf) => false,
        (Control | Cr | Lf, _) => true,
        (_, Control | Cr | Lf) => true,
        (L, L | V | Lv | Lvt) => false,
        (Lv | V, V | T) => false,
        (Lvt | T, T) => false,
        (_, Extend | Zwj) => false,
        (_, SpacingMark) => false,
        (Prepend, _) => false,
        _ if state.linked && consonant => false,
        _ if state.pictographic == Pictographic::Joined && pictographic => false,
        (RegionalIndicator, RegionalIndicator) => !state.odd_regional,
        _ => true,
    };
    let next = GraphemeState {
        prev: class,
        odd_regional: class == RegionalIndicator
            && !(state.prev == RegionalIndicator && state.odd_regional),
        pictographic: if pictographic {
            Pictographic::Seen
        } else {
            match (state.pictographic, class) {
                (Pictographic::Seen, Extend) => Pictographic::Seen,
                (Pictographic::Seen, Zwj) => Pictographic::Joined,
                _ => Pictographic::None,
            }
        },
        linked: linker || (state.linked && conjunct_extend),
    };
    (boundary, next)
}
