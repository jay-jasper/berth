//! Berth 窗口的界面状态模型（S1b 规格 4.2、5.4）：事件进、效果出，不碰 IO、不依赖平台。

pub mod compose;
pub mod diffview;
mod find;
pub mod handoff;
pub mod highlight;
mod history;
pub mod images;
pub mod links;
pub mod mirror;
pub mod model;
pub mod review;
pub mod selection;
pub mod shell_input;
pub mod wtree;
pub mod wtui;
