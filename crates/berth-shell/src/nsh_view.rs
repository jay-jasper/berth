//! 外壳视图里与 nsh 无关、可在任何平台测试的部分。

use crate::layout::Layout;

/// 侧栏占位的默认宽度（点）。
pub const DEFAULT_SIDEBAR_PT: f32 = 200.0;

/// 侧栏宽度：还没有布局时也显示（GPU 初始化失败时状态文字写在侧栏里），之后按布局。
pub fn sidebar_width(layout: Option<&Layout>) -> Option<f32> {
    match layout {
        None => Some(DEFAULT_SIDEBAR_PT),
        Some(l) => l.sidebar_pt,
    }
}
