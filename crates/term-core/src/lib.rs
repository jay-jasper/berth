//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

// grid 是 crate 内部模块，Task 4 接入 Screen 之前只有单元测试用到它；到时去掉这个 allow。
#[allow(dead_code)]
mod grid;
pub mod keys;
pub mod parser;
pub mod width;

pub use grid::{CellWidth, Color};
