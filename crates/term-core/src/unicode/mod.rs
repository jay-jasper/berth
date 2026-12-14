//! Unicode：宽度与字素簇。表由 `tools/gen-unicode` 从锁定版本的 UCD 生成（ADR-0017）。

#[rustfmt::skip]
#[allow(dead_code)] // EMOJI_VS_BASE 在模式 2027 的写字路径里用（计划 5 的 Task 4）
pub mod tables;
pub mod grapheme;
pub mod width;
