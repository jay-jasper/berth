//! 造型与布局（主题 spec §5.3–5.5、界面重做 spec §5.2）：形状、疏密、标题栏、字体、终端、侧栏、标签、右栏、输入框、
//! 命令块。内置的「风格」文件（`style.rs`）在玻璃的默认值上改；每项都能单独改，都有上下限。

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

/// 标签放哪（界面重做 spec §5.2 `tabs.place`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsPlace {
    /// 标题栏里，和红绿灯同一条中线。
    Title,
    /// 独立一条（标题区下面）。
    Bar,
    /// 竖排在侧栏顶部。
    Sidebar,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsShape {
    /// 平贴：选中的一层淡底色 + 一道强调色条。
    Flush,
    /// 胶囊：选中的填强调色。
    Pill,
    /// 只有下划线。
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

/// 侧栏任务行的样子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowStyle {
    /// 左边 3pt 彩条。
    Stripe,
    /// 选中整行填色。
    Filled,
    Plain,
    /// 选中的一行是一颗白色胶囊（水滴）。
    Pill,
}

/// 控件尺寸：照平台（Native），或者收紧到 mac 上做得好的软件那个密度（Tight：按钮 24、行 26、输入框 28）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controls {
    Native,
    Tight,
    /// 最密：按钮 22、行 22、输入框 24（紧凑风格）。
    Compact,
}

/// 层次怎么表现：平的，还是像叠起来的纸片（两层投影、下面垫纸边）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Flat,
    Paper,
}

/// 弹窗卡片的材质。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogLook {
    Solid,
    /// 半透明加背景模糊、顶边高光。
    Glass,
}

/// 弹窗进场的动画。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogMotion {
    /// 轻轻放大淡入。
    Pop,
    /// 像水滴落下：先扁一点小一点，弹簧回到原形。
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailPanel {
    Changes,
    Files,
    Ports,
    Sessions,
}

impl RailPanel {
    pub const ALL: [RailPanel; 4] = [
        RailPanel::Changes,
        RailPanel::Files,
        RailPanel::Ports,
        RailPanel::Sessions,
    ];
    pub fn key(self) -> &'static str {
        match self {
            RailPanel::Changes => "changes",
            RailPanel::Files => "files",
            RailPanel::Ports => "ports",
            RailPanel::Sessions => "sessions",
        }
    }
}

/// 右栏的图标放哪。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailIcons {
    Title,
    Edge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerStyle {
    /// 贴边：和终端区连成一片，上面一条分割线（照 Warp；默认）。
    Warp,
    /// 浮起卡片：圆角、细边、阴影。
    Card,
    /// 描边：圆角细边，不投影。
    Outline,
    /// 投影：圆角、只有阴影没有边。
    Shadow,
    /// 无框：浮着，不画边也不投影。
    Bare,
}

/// 输入框的尺寸：字号、行高、内边距、工具栏一起变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerSize {
    Compact,
    Regular,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlocksStyle {
    /// 左边条。
    Edge,
    /// 每块一张卡片。
    Card,
    /// 只有块间分隔线。
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlocksMeta {
    Hover,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Separators {
    Hairline,
    /// 2pt 粗线。
    Rule,
    /// 只靠留白。
    None,
}

/// 窗口背景从哪来（`window.background`）；晕染、图片的参数在 `Form` 的 `wash_*`、`image_*` 里。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    /// 用配色里的背景。
    Theme,
    Solid,
    Gradient,
    /// 程序生成的水墨晕染。
    Wash,
    Image,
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
    // —— 界面重做 spec §5.2 ——
    /// 侧栏、标题栏透出桌面（按配色染色）。
    pub material: bool,
    /// 侧栏、内容区、终端底色的不透明度：小于 1 时背景层透上来。
    pub surface_opacity: f32,
    pub background: Background,
    /// 晕染用的颜色：配色里的名字（accent、accent2…）或 #rrggbb。
    pub wash_colors: Vec<String>,
    pub wash_strength: f32,
    pub image: String,
    pub image_opacity: f32,
    pub image_blur: f32,
    /// 标题字体；空 = 同 `ui_font`；`serif-cjk` = 系统宋体。
    pub heading_font: String,
    pub separators: Separators,
    pub tabs_place: TabsPlace,
    pub tabs_shape: TabsShape,
    pub tabs_accent: Edge,
    pub row_style: RowStyle,
    pub row_lines: u8,
    pub rail_enabled: bool,
    pub rail_panels: Vec<RailPanel>,
    pub rail_icons: RailIcons,
    pub rail_width: f32,
    pub composer_style: ComposerStyle,
    pub composer_size: ComposerSize,
    /// dir、branch、changes 的子集，按显示顺序。
    pub composer_chips: Vec<String>,
    pub composer_hints: bool,
    /// 输入框底部工具栏放哪几样（`COMPOSER_TOOLS` 的子集；位置固定：切换、文件、命令在左，执行在右）。
    pub composer_tools: Vec<String>,
    pub blocks_style: BlocksStyle,
    pub blocks_meta: BlocksMeta,
    pub agent_mark: bool,
    /// 侧栏底部的「泊」印章。
    pub seal: bool,
    pub controls: Controls,
    /// 按钮、输入框、行都是胶囊形。
    pub pills: bool,
    pub dialog_look: DialogLook,
    pub dialog_motion: DialogMotion,
    pub depth: Depth,
    /// 内容区空白处的装饰：空 = 没有；`chuanghua` = 一朵很淡的窗花。
    pub decor: String,
    /// 主按钮用强调色到第二强调色的渐变。
    pub gradient_buttons: bool,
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
    ("window.surface_opacity", 0.5, 1.0),
    ("window.wash_strength", 0.0, 1.0),
    ("window.image_opacity", 0.0, 1.0),
    ("window.blur", 0.0, 40.0),
    ("sidebar.row_lines", 1.0, 5.0),
    ("rail.width", 220.0, 520.0),
];

pub const SIDEBAR_ROWS: [&str; 5] = ["branch", "port", "dir", "latest", "agent"];
/// 输入框上面能有的胶囊：目录、分支、改动数（后台问 daemon，5 秒内用上次的）。
pub const COMPOSER_CHIPS: [&str; 3] = ["dir", "branch", "changes"];
/// 输入框底部工具栏能放的：终端 / Agent 切换、@ 文件、/ 命令、执行按钮。
pub const COMPOSER_TOOLS: [&str; 4] = ["mode", "file", "commands", "send"];
/// 旧的五个造型预设名（现在是同名的风格文件）。
pub const PRESETS: [&str; 5] = ["flat", "floating", "paper", "sharp", "compact"];

impl Form {
    /// 小、中、大三级圆角：0.5×、1×、1.6×，都不超过 20。
    pub fn radii(&self) -> (f32, f32, f32) {
        let r = self.radius;
        (r * 0.5, r, (r * 1.6).min(20.0))
    }
}

/// 一个风格（内置名或旧预设名），套上平台规范的默认（主题 spec §5.9）：界面字号 macOS / Linux 13、Windows 14
/// 且用 Segoe UI；macOS 的分隔线 0.5 pt。风格自己写了字号、字体的照风格。
pub fn preset_for(name: &str, os: crate::Os) -> Option<Form> {
    let s = crate::style::find_style(name, None)?;
    let mut f = glass();
    for (k, v) in &s.values {
        let _ = crate::resolve::apply_key(&mut f, k, v);
    }
    platform(&mut f, os, &s.values);
    Some(f)
}

/// 平台的最后调整；`set` 是风格写了的键（写了的不动）。
pub fn platform(f: &mut Form, os: crate::Os, set: &[(String, toml::Value)]) {
    let has = |k: &str| set.iter().any(|(n, _)| n == k);
    if !has("shape.ui_font_size") {
        // 界面字号：平台的正文字号（原生风格 spec §1）。
        f.ui_font_size = crate::metrics::for_os(os).body;
    }
    match os {
        crate::Os::MacOs => {
            if f.border > 0.0 && f.border <= 1.0 {
                f.border = 0.5;
            }
        }
        crate::Os::Windows => {
            if !has("shape.ui_font") {
                // Windows 11 的界面字体；没装的机器上系统自己退回 Segoe UI。
                f.ui_font = "Segoe UI Variable".into();
            }
        }
        crate::Os::Linux => {}
    }
}

/// 一个风格不套平台调整（测试、预览用）。
pub fn preset(name: &str) -> Option<Form> {
    let s = crate::style::find_style(name, None)?;
    let mut f = glass();
    for (k, v) in &s.values {
        let _ = crate::resolve::apply_key(&mut f, k, v);
    }
    Some(f)
}

/// 打包的个性标题字体（SIL OFL，crates/berth-shell/fonts）。
pub const DISPLAY_FONT: &str = "Caprasimo";

/// 标题用哪个字体（界面重做 spec §5.3）：`heading_font` 空 = 同界面字体；`display` = 打包的个性字体；
/// `serif-cjk` = 系统宋体（macOS Songti SC、Windows SimSun、Linux Noto Serif CJK SC，系统找不到时字体库自己退回衬线）。
pub fn heading_family(f: &Form, os: crate::Os) -> String {
    match f.heading_font.as_str() {
        "" => f.ui_font.clone(),
        "display" => DISPLAY_FONT.into(),
        "serif-cjk" => match os {
            crate::Os::MacOs => "Songti SC",
            crate::Os::Windows => "SimSun",
            crate::Os::Linux => "Noto Serif CJK SC",
        }
        .into(),
        other => other.into(),
    }
}

/// 玻璃风格（默认）的全部值：风格文件没写的键都取这里。
pub fn glass() -> Form {
    Form {
        title_bar: TitleBar::Unified,
        panels: Panels::Flat,
        gap: 0.0,
        radius: 8.0,
        shadow: Shadow::Small,
        border: 1.0,
        density: Density::Standard,
        ui_font: String::new(),
        ui_font_size: 13.0,
        line_height: 1.2,
        // 竖线光标（照 Warp、现在的编辑器）。
        cursor_style: CursorStyle::Bar,
        cursor_blink: true,
        inactive_dim: 0.15,
        terminal_padding: 10.0,
        sidebar_side: SidebarSide::Left,
        sidebar_width: 230.0,
        sidebar_rows: ["branch", "dir", "latest", "agent", "port"]
            .map(String::from)
            .to_vec(),
        window_opacity: 1.0,
        motion: true,
        tab_bar: TabBar::TitleRow,
        tab_bar_show: TabShow::Always,
        material: true,
        surface_opacity: 1.0,
        background: Background::Theme,
        wash_colors: vec!["accent".into(), "accent2".into()],
        wash_strength: 0.6,
        image: String::new(),
        image_opacity: 1.0,
        image_blur: 0.0,
        heading_font: String::new(),
        separators: Separators::Hairline,
        tabs_place: TabsPlace::Title,
        tabs_shape: TabsShape::Flush,
        tabs_accent: Edge::Top,
        row_style: RowStyle::Stripe,
        row_lines: 3,
        rail_enabled: true,
        rail_panels: RailPanel::ALL.to_vec(),
        rail_icons: RailIcons::Title,
        rail_width: 280.0,
        composer_style: ComposerStyle::Warp,
        composer_size: ComposerSize::Compact,
        composer_chips: COMPOSER_CHIPS.map(String::from).to_vec(),
        composer_hints: true,
        composer_tools: COMPOSER_TOOLS.map(String::from).to_vec(),
        blocks_style: BlocksStyle::Edge,
        blocks_meta: BlocksMeta::Hover,
        agent_mark: true,
        seal: false,
        controls: Controls::Native,
        pills: false,
        dialog_look: DialogLook::Solid,
        dialog_motion: DialogMotion::Pop,
        depth: Depth::Flat,
        decor: String::new(),
        gradient_buttons: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `glass()` 是用户风格文件的底（文件只存和它不同的键）：改它会改掉别人存下的风格，所以冻结着。
    /// 新布局（窗口布局改版）写在内置风格文件里，见 `style.rs` 的 `builtin_styles_use_sidebar_rows`。
    #[test]
    fn glass_base_is_frozen() {
        let f = glass();
        assert_eq!(f.tabs_place, TabsPlace::Title);
        assert_eq!(f.tab_bar_show, TabShow::Always);
        assert_eq!(f.row_style, RowStyle::Stripe);
        assert_eq!(f.row_lines, 3);
    }

    /// 标题字体：空 = 界面字体；display = 打包的 Caprasimo；serif-cjk = 系统宋体（按平台）。
    #[test]
    fn heading_family_falls_back() {
        let mut f = glass();
        assert_eq!(heading_family(&f, crate::Os::MacOs), "");
        f.ui_font = "Inter".into();
        assert_eq!(heading_family(&f, crate::Os::MacOs), "Inter");
        f.heading_font = "display".into();
        assert_eq!(heading_family(&f, crate::Os::Linux), "Caprasimo");
        f.heading_font = "serif-cjk".into();
        assert_eq!(heading_family(&f, crate::Os::MacOs), "Songti SC");
        assert_eq!(heading_family(&f, crate::Os::Windows), "SimSun");
        assert_eq!(heading_family(&f, crate::Os::Linux), "Noto Serif CJK SC");
        f.heading_font = "Georgia".into();
        assert_eq!(heading_family(&f, crate::Os::MacOs), "Georgia");
    }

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
