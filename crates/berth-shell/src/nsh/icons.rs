//! 界面图标（Lucide，ISC）：画布描路径（`icon_paths.rs` 由 scripts/gen-icons.py 生成），颜色取主题令牌。

use nsh_core::canvas::{LineCap, LineJoin};
use nsh_core::prelude::*;

use super::appearance::tok;
use super::icon_paths::ICONS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Plus,
    More,
    Settings,
    Branch,
    Inbox,
    Check,
    X,
    Rest,
    SplitRight,
    SplitDown,
    Diff,
    Compose,
    Terminal,
    Folder,
    Warning,
    Spinner,
    Circle,
    Join,
    Search,
    ChevronDown,
    Berth,
    Chuanghua,
    ChevronRight,
    Trash,
    Retry,
    Open,
    Eye,
    Bookmark,
    Keyboard,
    Server,
    Palette,
    Menu,
    PanelLeft,
    PanelRight,
    GitCompare,
}

pub const ALL: [Icon; 35] = [
    Icon::Plus,
    Icon::More,
    Icon::Settings,
    Icon::Branch,
    Icon::Inbox,
    Icon::Check,
    Icon::X,
    Icon::Rest,
    Icon::SplitRight,
    Icon::SplitDown,
    Icon::Diff,
    Icon::Compose,
    Icon::Terminal,
    Icon::Folder,
    Icon::Warning,
    Icon::Spinner,
    Icon::Circle,
    Icon::Join,
    Icon::Search,
    Icon::ChevronDown,
    Icon::Berth,
    Icon::Chuanghua,
    Icon::ChevronRight,
    Icon::Trash,
    Icon::Retry,
    Icon::Open,
    Icon::Eye,
    Icon::Bookmark,
    Icon::Keyboard,
    Icon::Server,
    Icon::Palette,
    Icon::Menu,
    Icon::PanelLeft,
    Icon::PanelRight,
    Icon::GitCompare,
];

impl Icon {
    /// icons/ 里的文件名。
    pub fn file(self) -> &'static str {
        match self {
            Icon::Plus => "plus",
            Icon::More => "ellipsis",
            Icon::Settings => "settings",
            Icon::Branch => "git-branch",
            Icon::Inbox => "inbox",
            Icon::Check => "check",
            Icon::X => "x",
            Icon::Rest => "moon",
            Icon::SplitRight => "columns-2",
            Icon::SplitDown => "rows-2",
            Icon::Diff => "diff",
            Icon::Compose => "pencil",
            Icon::Terminal => "terminal",
            Icon::Folder => "folder",
            Icon::Warning => "triangle",
            Icon::Spinner => "loader-circle",
            Icon::Circle => "circle",
            Icon::Join => "panel-right",
            Icon::Search => "search",
            Icon::ChevronDown => "chevron-down",
            Icon::Berth => "berth",
            Icon::Chuanghua => "chuanghua",
            Icon::ChevronRight => "chevron-right",
            Icon::Trash => "trash",
            Icon::Retry => "refresh-cw",
            Icon::Open => "external-link",
            Icon::Eye => "eye",
            Icon::Bookmark => "bookmark",
            Icon::Keyboard => "keyboard",
            Icon::Server => "server",
            Icon::Palette => "palette",
            Icon::Menu => "menu",
            Icon::PanelLeft => "panel-left",
            Icon::PanelRight => "panel-right",
            Icon::GitCompare => "git-compare",
        }
    }

    fn paths(self) -> &'static [&'static str] {
        let f = self.file();
        ICONS.iter().find(|(n, _)| *n == f).map_or(&[], |(_, d)| d)
    }
}

/// 一个 `size` pt 见方的图标，描边用令牌 `color` 的颜色。
pub fn icon(i: Icon, size: f32, color: &str) -> AnyElement {
    let scale = size / 24.0;
    // 图标是 24 见方画的：描边换算成画出来的粗细（平台的数值）。
    let stroke = super::appearance::metrics().icon_stroke / scale;
    let mut p = Painter::new()
        .scale(scale, scale)
        .stroke_color(tok(color))
        .line_width(stroke.clamp(1.0, 3.0))
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round);
    for d in i.paths() {
        p = p.stroke_svg(d);
    }
    canvas(p.finish())
        .w(px(size))
        .h(px(size))
        .flex_none()
        .into_element()
}

/// 鼠标停住时的提示：平台的延迟（macOS 约 1 秒），浮层照主题的颜色。
pub fn tip(s: impl Into<String>) -> impl nsh_core::element::IntoTooltip {
    use super::appearance::hex;
    let class = format!(
        "px-2 py-1 rounded-md bg-[{}] text-[{}] border border-[{}] shadow-md",
        hex("bg.overlay"),
        hex("fg.primary"),
        hex("stroke.subtle")
    );
    nsh_base::tooltip()
        .delay(super::appearance::metrics().tooltip_ms)
        .app_class(class)
        .child(text(s.into()))
}

/// 图标按钮：22 pt 见方的点击区，悬停有底色，鼠标停住显示 `tip`。
pub fn icon_button(i: Icon, tip_text: &str, on_press: impl Fn() + 'static) -> AnyElement {
    let radius = super::appearance::metrics().button_radius;
    // 跟着风格的按钮高（紧凑 24 → 22，照系统时也是 22 上下）。
    let side = (super::appearance::metrics().button_height - 2.0).clamp(20.0, 24.0);
    view()
        .w(px(side))
        .h(px(side))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .hover(|s| s.bg(tok("hover")))
        .child(icon(i, 14.0, "fg.secondary"))
        .tooltip(tip(tip_text))
        // 读屏念的就是提示的字（图标本身没有字）。
        .label(tip_text.to_string())
        .on_press(move |_: &()| on_press())
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_paths() {
        for i in ALL {
            assert!(!i.paths().is_empty(), "{i:?}");
            for d in i.paths() {
                assert!(
                    !nsh_core::canvas::parse_svg_path(d).is_empty(),
                    "{i:?}: {d}"
                );
            }
        }
    }

    #[test]
    fn every_svg_file_is_used() {
        for (file, _) in ICONS {
            assert!(ALL.iter().any(|i| i.file() == *file), "{file}");
        }
    }
}
