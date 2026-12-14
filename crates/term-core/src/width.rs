//! 字符占几格。表从锁定版本的 UCD 生成（`crate::unicode`，ADR-0017）；这里是别的 crate 一直在用的入口。

pub use crate::unicode::width::{char_width, is_wide, is_zero_width};
