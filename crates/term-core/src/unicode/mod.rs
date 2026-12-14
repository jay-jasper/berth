//! Unicode：宽度与字素簇。表由 `tools/gen-unicode` 从锁定版本的 UCD 生成（ADR-0017）。

#[rustfmt::skip]
#[allow(dead_code)] // 计划 5 的后面几个任务用到其余的表
pub mod tables;
pub mod width;
