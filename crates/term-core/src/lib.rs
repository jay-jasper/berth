//! Berth 终端内核：输入字节，输出网格状态与事件；不做 IO，不依赖任何 crate（docs/01）。

mod base64;
mod cell;
mod charset;
pub mod commands;
pub mod engine;
pub mod find;
pub mod graphics;
mod grid;
pub mod history;
pub mod keys;
pub mod links;
mod modes;
pub mod mouse;
mod osc;
pub mod palette;
pub mod parser;
mod rect;
mod reflow;
mod reports;
mod screen;
pub mod selection;
mod sgr;
pub mod status;
mod tabs;
pub mod terminal;
pub mod unicode;
pub mod width;

pub use engine::{
    CellStyle, ClipboardSelection, CursorShape, MarkKind, Modes, MouseEncoding, MouseTracking,
    RenderCell, RenderGrid, ScreenDelta, TermEngine, TermEvent,
};
pub use grid::{CellWidth, Color, Underline};
pub use terminal::{MAX_COLS, MAX_ROWS, Terminal};
pub mod attach;
