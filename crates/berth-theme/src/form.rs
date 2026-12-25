//! 造型（spec §5.3–5.5）：形状、疏密、标题栏、字体、终端与侧栏的细节。五个预设，每项都能单独改，都有上下限。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleBar {
    System,
    Unified,
    Compact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panels {
    Flat,
    Floating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shadow {
    None,
    Small,
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    Compact,
    Standard,
    Comfortable,
}

impl Density {
    /// 侧栏一行的高度（pt）：标准档是平台的（原生风格 spec §1：macOS 28、Windows / GNOME 36），紧凑少 4、宽松多 4。
    pub fn row_height(self, os: crate::Os) -> f32 {
        let base = crate::metrics::for_os(os).sidebar_row;
        match self {
            Density::Compact => base - 4.0,
            Density::Standard => base,
            Density::Comfortable => base + 4.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    Bar,
    Underline,
}

/// 标签栏的样式（终端像 Mac 的 spec A2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabBar {
    /// 铺满一排：标题区下面、内容上面（照终端.app、Safari）。
    Bar,
    /// 放在标题行：和红绿灯同一行（照 Warp、Arc），省一行高度。
    TitleRow,
    /// 不显示：只用侧栏。
    Hidden,
}

/// 标签栏什么时候显示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabShow {
    Always,
    /// 两个以上才显示。
    Multiple,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarSide {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub title_bar: TitleBar,
    pub panels: Panels,
    pub gap: f32,
    pub radius: f32,
    pub shadow: Shadow,
    pub border: f32,
    pub density: Density,
    /// 空 = 系统界面字体。
    pub ui_font: String,
    pub ui_font_size: f32,
    pub line_height: f32,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub inactive_dim: f32,
    pub terminal_padding: f32,
    pub sidebar_side: SidebarSide,
    pub sidebar_width: f32,
    /// branch、port、dir、latest 的子集。
    pub sidebar_rows: Vec<String>,
    pub window_opacity: f32,
    pub motion: bool,
    pub tab_bar: TabBar,
    pub tab_bar_show: TabShow,
}

/// 可调参数的范围（Global Constraints）：(键, 最小, 最大)。
pub const RANGES: &[(&str, f32, f32)] = &[
    ("gap", 0.0, 16.0),
    ("radius", 0.0, 20.0),
    ("border", 0.0, 2.0),
    ("ui_font_size", 11.0, 16.0),
    ("line_height", 1.0, 1.6),
    ("inactive_dim", 0.0, 0.6),
    ("terminal_padding", 0.0, 24.0),
    ("sidebar_width", 160.0, 360.0),
    ("window_opacity", 0.6, 1.0),
];

pub const SIDEBAR_ROWS: [&str; 4] = ["branch", "port", "dir", "latest"];
pub const PRESETS: [&str; 5] = ["flat", "floating", "paper", "sharp", "compact"];

impl Form {
    /// 小、中、大三级圆角：0.5×、1×、1.6×，都不超过 20。
    pub fn radii(&self) -> (f32, f32, f32) {
        let r = self.radius;
        (r * 0.5, r, (r * 1.6).min(20.0))
    }
}

/// 一个预设，套上平台规范的默认（spec §5.9）：界面字号 macOS / Linux 13、Windows 14 且用 Segoe UI；
/// macOS 的分隔线 0.5 pt。用户写了的照用户的（`resolve` 之后套）。
pub fn preset_for(name: &str, os: crate::Os) -> Option<Form> {
    let mut f = preset(name)?;
    // 界面字号：平台的正文字号（原生风格 spec §1）。
    f.ui_font_size = crate::metrics::for_os(os).body;
    match os {
        crate::Os::MacOs => {
            if f.border > 0.0 {
                f.border = 0.5;
            }
        }
        crate::Os::Windows => {
            // Windows 11 的界面字体；没装的机器上系统自己退回 Segoe UI。
            f.ui_font = "Segoe UI Variable".into();
        }
        crate::Os::Linux => {}
    }
    Some(f)
}

/// 一个预设（spec §5.3 的表；其余项用 §5.5 的默认）。
pub fn preset(name: &str) -> Option<Form> {
    let base = Form {
        title_bar: TitleBar::Unified,
        panels: Panels::Flat,
        gap: 0.0,
        radius: 6.0,
        shadow: Shadow::None,
        border: 1.0,
        density: Density::Standard,
        ui_font: String::new(),
        ui_font_size: 13.0,
        line_height: 1.2,
        // 竖线光标（照 Warp、现在的编辑器）。
        cursor_style: CursorStyle::Bar,
        cursor_blink: false,
        inactive_dim: 0.25,
        terminal_padding: 10.0,
        sidebar_side: SidebarSide::Left,
        sidebar_width: 220.0,
        sidebar_rows: vec!["branch".into(), "port".into(), "latest".into()],
        window_opacity: 1.0,
        motion: true,
        tab_bar: TabBar::Bar,
        tab_bar_show: TabShow::Always,
    };
    Some(match name {
        "flat" => base,
        "floating" => Form {
            panels: Panels::Floating,
            gap: 10.0,
            radius: 12.0,
            shadow: Shadow::Medium,
            ..base
        },
        "paper" => Form {
            panels: Panels::Floating,
            gap: 8.0,
            radius: 10.0,
            shadow: Shadow::Small,
            border: 0.0,
            density: Density::Comfortable,
            ..base
        },
        "sharp" => Form {
            radius: 0.0,
            ..base
        },
        "compact" => Form {
            title_bar: TitleBar::Compact,
            radius: 4.0,
            density: Density::Compact,
            ..base
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_match_the_spec_table() {
        let f = preset("floating").unwrap();
        assert_eq!(
            (f.panels, f.gap, f.radius, f.shadow),
            (Panels::Floating, 10.0, 12.0, Shadow::Medium)
        );
        let c = preset("compact").unwrap();
        assert_eq!(
            (c.title_bar, c.density, c.radius),
            (TitleBar::Compact, Density::Compact, 4.0)
        );
        assert_eq!(preset("sharp").unwrap().radius, 0.0);
        assert!(preset("nope").is_none());
        for p in PRESETS {
            assert!(preset(p).is_some(), "{p}");
        }
    }

    #[test]
    fn radii_scale_and_cap() {
        let f = Form {
            radius: 20.0,
            ..preset("flat").unwrap()
        };
        assert_eq!(f.radii(), (10.0, 20.0, 20.0));
        assert_eq!(Density::Comfortable.row_height(crate::Os::Windows), 40.0);
    }

    #[test]
    fn row_heights_follow_the_platform_table() {
        use crate::Os;
        let rows = |os| {
            [Density::Compact, Density::Standard, Density::Comfortable].map(|d| d.row_height(os))
        };
        assert_eq!(rows(Os::MacOs), [24.0, 28.0, 32.0]);
        assert_eq!(rows(Os::Windows), [32.0, 36.0, 40.0]);
        assert_eq!(rows(Os::Linux), [32.0, 36.0, 40.0]);
        let mac = preset_for("flat", Os::MacOs).unwrap();
        let win = preset_for("flat", Os::Windows).unwrap();
        assert_eq!((mac.ui_font_size, mac.border), (13.0, 0.5));
        assert_eq!(
            (win.ui_font_size, win.ui_font.as_str(), win.border),
            (14.0, "Segoe UI Variable", 1.0)
        );
        // 纸面本来没有边框：哪个平台都没有。
        assert_eq!(preset_for("paper", Os::MacOs).unwrap().border, 0.0);
    }
}
