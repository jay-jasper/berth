//! daemon ↔ 客户端协议（S1）：消息类型、帧编解码、兼容性测试的基础设施。
//! 载荷直接在 Rust 类型上 derive prost，不写 `.proto`（ADR-0010）。

pub mod frame;
pub mod frame_msg;
pub mod image;
pub mod io;
pub mod msg;
pub mod samples;
pub mod schema;
pub mod screen;
