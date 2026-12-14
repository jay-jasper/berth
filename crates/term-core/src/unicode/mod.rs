//! Unicode：宽度与字素簇。表由 `tools/gen-unicode` 从锁定版本的 UCD 生成（ADR-0017）。

#[rustfmt::skip]
pub mod tables;
pub mod grapheme;
pub mod width;
