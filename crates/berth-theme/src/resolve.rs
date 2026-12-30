//! 配置里的 `[appearance]` → 用哪个主题、什么造型（spec §5.6）。数值夹在范围里，出问题的写进警告。

use crate::form::Form;
use crate::{ThemeFile, Tokens};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Windows,
    Linux,
}

impl Os {
    /// 窗口能不能半透明：macOS（透明窗口 + 不透明度为假的 Metal 层）；别的平台在实机上验证过再开（docs/06）。
    pub fn supports_window_opacity(self) -> bool {
        self == Os::MacOs
    }

    pub fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppearanceConfig {
    pub theme: Option<String>,
    /// 风格（界面重做 spec §5.2）；没写时看 `form`（旧名）。
    pub style: Option<String>,
    /// 旧的造型预设名：现在当作风格名。
    pub form: Option<String>,
    pub icon_follows_theme: bool,
    /// `[appearance]` 里其余的键（造型参数），原样交给 `resolve` 校验。
    pub overrides: Vec<(String, toml::Value)>,
    /// 系统现在的强调色与深浅（界面读到后填上）：「系统」主题用它（原生风格 spec §2）。
    pub system: Option<SystemLook>,
}

/// 系统的外观：用户在系统设置里选的强调色（有的平台没有）、深色还是浅色。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SystemLook {
    pub accent: Option<crate::Rgba>,
    pub dark: bool,
}

/// 「系统」主题的名字（中文名、英文名）。
pub const SYSTEM_THEME: (&str, &str) = ("系统", "System");

/// 「系统」主题：深色用墨、浅色用纸面的配色做底，强调色换成系统的，背景纯色（不要渐变、光晕）。
pub fn system_theme(sys: SystemLook) -> ThemeFile {
    let base = if sys.dark { "墨" } else { "纸面" };
    let mut t = crate::find_builtin(base).expect("built-in base theme");
    t.name = SYSTEM_THEME.0.into();
    t.name_en = Some(SYSTEM_THEME.1.into());
    t.pairs_with_icon = None;
    t.appearance = Some(if sys.dark {
        crate::Appearance::Dark
    } else {
        crate::Appearance::Light
    });
    if let Some(a) = sys.accent {
        t.seeds.accent = a;
        t.seeds.accent2 = None;
    }
    // 系统那种中性的底色（不是纸面的米色）：和透出来的系统毛玻璃挨着颜色接近。
    let (bg, fg) = match sys.dark {
        true => (0x1e1e1e, 0xe6e6e6),
        false => (0xf6f6f6, 0x1d1d1f),
    };
    t.seeds.background = crate::Rgba::rgb(bg);
    t.seeds.text = crate::Rgba::rgb(fg);
    t.terminal.background = Some(crate::Rgba::rgb(bg));
    t.terminal.foreground = Some(crate::Rgba::rgb(fg));
    // 终端的 16 色照终端.app 的「基本」配色。
    t.terminal.palette = [
        0x000000, 0x990000, 0x00a600, 0x999900, 0x0000b2, 0xb200b2, 0x00a6b2, 0xbfbfbf, 0x666666,
        0xe50000, 0x00d900, 0xe5e500, 0x0000ff, 0xe500e5, 0x00e5e5, 0xe5e5e5,
    ]
    .map(crate::Rgba::rgb)
    .to_vec();
    t.backdrop = crate::Backdrop::Solid;
    t
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub theme: ThemeFile,
    pub tokens: Tokens,
    pub form: Form,
    /// 实际用的风格名。
    pub style: String,
    /// 这个风格推荐的配色。
    pub pairs_with: Option<String>,
}

/// themes 目录里的主题：(文件名不带扩展名, 主题)，按文件名排序。读不了的跳过。
pub fn user_themes(dir: Option<&Path>) -> Vec<(String, ThemeFile)> {
    let Some(Ok(entries)) = dir.map(std::fs::read_dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, ThemeFile)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .filter_map(|e| {
            let stem = e.path().file_stem()?.to_string_lossy().into_owned();
            // 跟着链接看真正的文件：只读普通文件、不超过 256 KiB（链到大文件、/dev/zero、FIFO 的都跳过）。
            let meta = std::fs::metadata(e.path()).ok()?;
            if !meta.is_file() || meta.len() > 256 * 1024 {
                return None;
            }
            let mut text = String::new();
            std::io::Read::read_to_string(
                &mut std::io::Read::take(std::fs::File::open(e.path()).ok()?, 256 * 1024),
                &mut text,
            )
            .ok()?;
            Some((stem, ThemeFile::parse(&text).ok()?.0))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// 配色家族，设置页按这个顺序分组（界面重做 spec §5.4）。
pub fn families() -> [&'static str; 5] {
    ["Berth 原创", "Berth 风格", "中国风", "经典", "导入的"]
}

/// 全部主题：(名字, 英文名, 是不是内置, 家族)。内置在前（色板顺序），导入的按文件名。
pub fn list_themes(dir: Option<&Path>) -> Vec<(String, Option<String>, bool, String)> {
    let family = |t: &ThemeFile| t.family.clone().unwrap_or_else(|| "导入的".into());
    std::iter::once((
        SYSTEM_THEME.0.to_string(),
        Some(SYSTEM_THEME.1.to_string()),
        true,
        "Berth 原创".to_string(),
    ))
    .chain(
        crate::builtins()
            .into_iter()
            .map(|t| (t.name.clone(), t.name_en.clone(), true, family(&t))),
    )
    .chain(
        user_themes(dir)
            .into_iter()
            .map(|(_, t)| (t.name.clone(), t.name_en.clone(), false, family(&t))),
    )
    .collect()
}

fn find_theme(name: &str, dir: Option<&Path>) -> Option<ThemeFile> {
    let user = user_themes(dir);
    let matches = |t: &ThemeFile| {
        t.name == name
            || t.name_en
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(name))
    };
    user.iter()
        .find(|(_, t)| matches(t))
        .or_else(|| user.iter().find(|(stem, _)| stem == name))
        .map(|(_, t)| t.clone())
        .or_else(|| crate::find_builtin(name))
}

fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(60).collect()
}

/// 风格文件的 `节.键` → 原来就有的平铺键名（旧配置照旧能用）。
const DOTTED: &[(&str, &str)] = &[
    ("window.title_bar", "title_bar"),
    ("window.panels", "panels"),
    ("window.gap", "gap"),
    ("window.opacity", "window_opacity"),
    ("shape.radius", "radius"),
    ("shape.density", "density"),
    ("shape.shadow", "shadow"),
    ("shape.border", "border"),
    ("shape.ui_font", "ui_font"),
    ("shape.ui_font_size", "ui_font_size"),
    ("shape.motion", "motion"),
    ("tabs.show", "tab_bar_show"),
    ("sidebar.side", "sidebar_position"),
    ("sidebar.width", "sidebar_width"),
    ("sidebar.rows", "sidebar_rows"),
    ("terminal.padding", "terminal_padding"),
    ("terminal.line_height", "line_height"),
    ("terminal.cursor", "cursor_style"),
    ("terminal.cursor_blink", "cursor_blink"),
    ("terminal.inactive_dim", "inactive_dim"),
];

/// 一个键在风格里叫什么（`节.键`）：旧的平铺键名换成新名；`tab_bar` 换成 `tabs.place`。
/// 设置页「换风格清掉覆盖」用它判断哪些键属于风格。
pub fn style_key(key: &str) -> Option<&'static str> {
    if key == "tab_bar" {
        return Some("tabs.place");
    }
    DOTTED
        .iter()
        .find(|(d, flat)| *d == key || *flat == key)
        .map(|(d, _)| *d)
        .or_else(|| STYLE_ONLY.iter().find(|k| **k == key).copied())
}

/// 只有新名字的键。
const STYLE_ONLY: &[&str] = &[
    "window.material",
    "window.surface_opacity",
    "window.background",
    "window.wash_colors",
    "window.wash_strength",
    "window.image",
    "window.image_opacity",
    "window.blur",
    "shape.heading_font",
    "shape.separators",
    "shape.seal",
    "shape.controls",
    "shape.pills",
    "shape.depth",
    "shape.decor",
    "shape.gradient_buttons",
    "dialog.look",
    "dialog.motion",
    "tabs.place",
    "tabs.shape",
    "tabs.accent_edge",
    "sidebar.row_style",
    "sidebar.row_lines",
    "rail.enabled",
    "rail.panels",
    "rail.icons",
    "rail.width",
    "composer.style",
    "composer.size",
    "composer.chips",
    "composer.hints",
    "composer.tools",
    "blocks.style",
    "blocks.meta",
    "blocks.agent_mark",
];

/// 一项造型 / 布局参数（旧的平铺键名或风格的 `节.键`）；返回 Err(原因) 时这一项不改。
pub fn apply_key(form: &mut Form, key: &str, v: &toml::Value) -> Result<(), String> {
    let key = DOTTED
        .iter()
        .find(|(d, _)| *d == key)
        .map(|(_, flat)| *flat)
        .unwrap_or(key);
    apply(form, key, v)
}

fn apply(form: &mut Form, key: &str, v: &toml::Value) -> Result<(), String> {
    use crate::form::*;
    let num = || {
        v.as_float()
            .or_else(|| v.as_integer().map(|i| i as f64))
            .map(|f| f as f32)
            .ok_or("a number".to_string())
    };
    let word = || v.as_str().map(str::to_string).ok_or("a string".to_string());
    let flag = || v.as_bool().ok_or("true or false".to_string());
    // 列表：认得的照用；写错的另外说（Err 时认得的已经用上了）。
    let list = |opts: &[&str]| -> Result<(Vec<String>, Option<String>), String> {
        let items = v.as_array().ok_or("a list")?;
        let mut out = Vec::new();
        let mut bad = Vec::new();
        for i in items {
            match i.as_str() {
                Some(r) if opts.contains(&r) => out.push(r.to_string()),
                other => bad.push(shown(other.unwrap_or("?"))),
            }
        }
        let why =
            (!bad.is_empty()).then(|| format!("unknown {} ({})", bad.join(", "), opts.join(", ")));
        Ok((out, why))
    };
    let pick = |opts: &[&str]| -> Result<String, String> {
        let w = word()?;
        if opts.contains(&w.as_str()) {
            Ok(w)
        } else {
            Err(opts.join(" / "))
        }
    };
    match key {
        "title_bar" => {
            form.title_bar = match pick(&["system", "unified", "compact"])?.as_str() {
                "system" => TitleBar::System,
                "unified" => TitleBar::Unified,
                _ => TitleBar::Compact,
            }
        }
        "panels" => {
            form.panels = if pick(&["flat", "floating"])? == "flat" {
                Panels::Flat
            } else {
                Panels::Floating
            }
        }
        "shadow" => {
            form.shadow = match pick(&["none", "small", "medium", "large"])?.as_str() {
                "none" => Shadow::None,
                "small" => Shadow::Small,
                "medium" => Shadow::Medium,
                _ => Shadow::Large,
            }
        }
        "density" => {
            // roomy 是风格文件里的叫法，和 comfortable 一样。
            form.density = match pick(&["compact", "standard", "comfortable", "roomy"])?.as_str() {
                "compact" => Density::Compact,
                "standard" => Density::Standard,
                _ => Density::Comfortable,
            }
        }
        "tab_bar" => {
            form.tabs_place = match pick(&["bar", "title_row", "hidden"])?.as_str() {
                "bar" => TabsPlace::Bar,
                "title_row" => TabsPlace::Title,
                _ => TabsPlace::Hidden,
            };
            form.tab_bar = tab_bar_of(form.tabs_place);
        }
        "tabs.place" => {
            form.tabs_place = match pick(&["title", "bar", "sidebar", "hidden"])?.as_str() {
                "title" => TabsPlace::Title,
                "bar" => TabsPlace::Bar,
                "sidebar" => TabsPlace::Sidebar,
                _ => TabsPlace::Hidden,
            };
            form.tab_bar = tab_bar_of(form.tabs_place);
        }
        "tabs.shape" => {
            form.tabs_shape = match pick(&["flush", "pill", "underline"])?.as_str() {
                "flush" => TabsShape::Flush,
                "pill" => TabsShape::Pill,
                _ => TabsShape::Underline,
            }
        }
        "tabs.accent_edge" => {
            form.tabs_accent = match pick(&["top", "bottom"])?.as_str() {
                "top" => Edge::Top,
                _ => Edge::Bottom,
            }
        }
        "window.material" => form.material = flag()?,
        "window.background" => {
            form.background = match pick(&["theme", "solid", "gradient", "wash", "image"])?.as_str()
            {
                "theme" => Background::Theme,
                "solid" => Background::Solid,
                "gradient" => Background::Gradient,
                "wash" => Background::Wash,
                _ => Background::Image,
            }
        }
        "window.wash_colors" => {
            let items = v.as_array().ok_or("a list")?;
            let names: Vec<String> = items
                .iter()
                .filter_map(|i| i.as_str().map(|s| shown(s.trim())))
                .filter(|s| !s.is_empty())
                .take(4)
                .collect();
            if names.is_empty() {
                return Err("a list of colour names or #rrggbb".into());
            }
            form.wash_colors = names;
        }
        "window.image" => form.image = word()?.trim().chars().take(1000).collect(),
        "shape.heading_font" => form.heading_font = word()?.trim().chars().take(100).collect(),
        "shape.separators" => {
            form.separators = match pick(&["hairline", "rule", "none"])?.as_str() {
                "hairline" => Separators::Hairline,
                "rule" => Separators::Rule,
                _ => Separators::None,
            }
        }
        "shape.seal" => form.seal = flag()?,
        "shape.controls" => {
            form.controls = match pick(&["native", "tight", "compact"])?.as_str() {
                "tight" => Controls::Tight,
                "compact" => Controls::Compact,
                _ => Controls::Native,
            }
        }
        "shape.pills" => form.pills = flag()?,
        "shape.depth" => {
            form.depth = match pick(&["flat", "paper"])?.as_str() {
                "paper" => Depth::Paper,
                _ => Depth::Flat,
            }
        }
        "shape.decor" => {
            form.decor = match pick(&["", "none", "chuanghua"])?.as_str() {
                "chuanghua" => "chuanghua".into(),
                _ => String::new(),
            }
        }
        "shape.gradient_buttons" => form.gradient_buttons = flag()?,
        "dialog.look" => {
            form.dialog_look = match pick(&["solid", "glass"])?.as_str() {
                "glass" => DialogLook::Glass,
                _ => DialogLook::Solid,
            }
        }
        "dialog.motion" => {
            form.dialog_motion = match pick(&["pop", "drop"])?.as_str() {
                "drop" => DialogMotion::Drop,
                _ => DialogMotion::Pop,
            }
        }
        "sidebar.row_style" => {
            form.row_style = match pick(&["stripe", "filled", "plain", "pill"])?.as_str() {
                "stripe" => RowStyle::Stripe,
                "filled" => RowStyle::Filled,
                "pill" => RowStyle::Pill,
                _ => RowStyle::Plain,
            }
        }
        "rail.enabled" => form.rail_enabled = flag()?,
        "rail.panels" => {
            let keys = RailPanel::ALL.map(|p| p.key());
            let (names, why) = list(&keys)?;
            form.rail_panels = names
                .iter()
                .filter_map(|n| RailPanel::ALL.into_iter().find(|p| p.key() == n))
                .collect();
            if let Some(why) = why {
                return Err(why);
            }
        }
        "rail.icons" => {
            form.rail_icons = match pick(&["title", "edge"])?.as_str() {
                "title" => RailIcons::Title,
                _ => RailIcons::Edge,
            }
        }
        "composer.style" => {
            form.composer_style =
                match pick(&["warp", "card", "outline", "shadow", "bare"])?.as_str() {
                    "warp" => ComposerStyle::Warp,
                    "card" => ComposerStyle::Card,
                    "outline" => ComposerStyle::Outline,
                    "shadow" => ComposerStyle::Shadow,
                    _ => ComposerStyle::Bare,
                }
        }
        "composer.size" => {
            form.composer_size = match pick(&["compact", "regular", "large"])?.as_str() {
                "compact" => ComposerSize::Compact,
                "regular" => ComposerSize::Regular,
                _ => ComposerSize::Large,
            }
        }
        "composer.chips" => {
            let (names, why) = list(&COMPOSER_CHIPS)?;
            form.composer_chips = names;
            if let Some(why) = why {
                return Err(why);
            }
        }
        "composer.hints" => form.composer_hints = flag()?,
        "composer.tools" => {
            let (names, why) = list(&COMPOSER_TOOLS)?;
            form.composer_tools = names;
            if let Some(why) = why {
                return Err(why);
            }
        }
        "blocks.style" => {
            form.blocks_style = match pick(&["edge", "card", "line"])?.as_str() {
                "edge" => BlocksStyle::Edge,
                "card" => BlocksStyle::Card,
                _ => BlocksStyle::Line,
            }
        }
        "blocks.meta" => {
            form.blocks_meta = match pick(&["hover", "always"])?.as_str() {
                "hover" => BlocksMeta::Hover,
                _ => BlocksMeta::Always,
            }
        }
        "blocks.agent_mark" => form.agent_mark = flag()?,
        "tab_bar_show" => {
            form.tab_bar_show = match pick(&["always", "multiple"])?.as_str() {
                "always" => crate::form::TabShow::Always,
                _ => crate::form::TabShow::Multiple,
            }
        }
        "cursor_style" => {
            form.cursor_style = match pick(&["block", "bar", "underline"])?.as_str() {
                "block" => CursorStyle::Block,
                "bar" => CursorStyle::Bar,
                _ => CursorStyle::Underline,
            }
        }
        "sidebar_position" => {
            form.sidebar_side = if pick(&["left", "right"])? == "left" {
                SidebarSide::Left
            } else {
                SidebarSide::Right
            }
        }
        "ui_font" => form.ui_font = word()?.trim().chars().take(100).collect(),
        "cursor_blink" => form.cursor_blink = flag()?,
        "motion" => form.motion = flag()?,
        "sidebar_rows" => {
            let items = v.as_array().ok_or("a list")?;
            let mut rows = Vec::new();
            let mut bad = Vec::new();
            for i in items {
                match i.as_str() {
                    Some(r) if SIDEBAR_ROWS.contains(&r) => rows.push(r.to_string()),
                    other => bad.push(shown(other.unwrap_or("?"))),
                }
            }
            form.sidebar_rows = rows;
            if !bad.is_empty() {
                return Err(format!(
                    "unknown {} ({})",
                    bad.join(", "),
                    SIDEBAR_ROWS.join(", ")
                ));
            }
        }
        k => {
            let Some((_, lo, hi)) = RANGES.iter().find(|(n, _, _)| *n == k) else {
                return Err(String::new());
            };
            let n = num()?;
            if !n.is_finite() {
                return Err("a finite number".into());
            }
            let clamped = n.clamp(*lo, *hi);
            match k {
                "gap" => form.gap = clamped,
                "radius" => form.radius = clamped,
                "border" => form.border = clamped,
                "ui_font_size" => form.ui_font_size = clamped,
                "line_height" => form.line_height = clamped,
                "inactive_dim" => form.inactive_dim = clamped,
                "terminal_padding" => form.terminal_padding = clamped,
                "sidebar_width" => form.sidebar_width = clamped,
                "window.surface_opacity" => form.surface_opacity = clamped,
                "window.wash_strength" => form.wash_strength = clamped,
                "window.image_opacity" => form.image_opacity = clamped,
                "window.blur" => form.image_blur = clamped,
                "sidebar.row_lines" => form.row_lines = clamped.round() as u8,
                "rail.width" => form.rail_width = clamped,
                _ => form.window_opacity = clamped,
            }
            if clamped != n {
                return Err(format!("{n} is out of range {lo}–{hi}; using {clamped}"));
            }
        }
    }
    Ok(())
}

fn tab_bar_of(p: crate::form::TabsPlace) -> crate::form::TabBar {
    use crate::form::{TabBar, TabsPlace};
    match p {
        TabsPlace::Title => TabBar::TitleRow,
        TabsPlace::Bar => TabBar::Bar,
        TabsPlace::Sidebar | TabsPlace::Hidden => TabBar::Hidden,
    }
}

/// 一个 `Form` 的全部风格键（`节.键`，按节排好）：存为 / 导出、设置页比较「和风格不同」用。
/// 每个值都能原样交给 `apply_key`。
pub fn form_values(f: &Form) -> Vec<(String, toml::Value)> {
    use crate::form::*;
    use toml::Value as V;
    let s = |x: &str| V::String(x.to_string());
    let n = |x: f32| V::Float(f64::from((x * 100.0).round() / 100.0));
    let strs = |xs: &[String]| V::Array(xs.iter().map(|x| s(x)).collect());
    let out: Vec<(&str, V)> = vec![
        (
            "window.title_bar",
            s(match f.title_bar {
                TitleBar::System => "system",
                TitleBar::Unified => "unified",
                TitleBar::Compact => "compact",
            }),
        ),
        (
            "window.panels",
            s(match f.panels {
                Panels::Flat => "flat",
                Panels::Floating => "floating",
            }),
        ),
        ("window.gap", n(f.gap)),
        ("window.opacity", n(f.window_opacity)),
        ("window.material", V::Boolean(f.material)),
        ("window.surface_opacity", n(f.surface_opacity)),
        (
            "window.background",
            s(match f.background {
                Background::Theme => "theme",
                Background::Solid => "solid",
                Background::Gradient => "gradient",
                Background::Wash => "wash",
                Background::Image => "image",
            }),
        ),
        ("window.wash_colors", strs(&f.wash_colors)),
        ("window.wash_strength", n(f.wash_strength)),
        ("window.image", s(&f.image)),
        ("window.image_opacity", n(f.image_opacity)),
        ("window.blur", n(f.image_blur)),
        ("shape.radius", n(f.radius)),
        (
            "shape.density",
            s(match f.density {
                Density::Compact => "compact",
                Density::Standard => "standard",
                Density::Comfortable => "comfortable",
            }),
        ),
        (
            "shape.shadow",
            s(match f.shadow {
                Shadow::None => "none",
                Shadow::Small => "small",
                Shadow::Medium => "medium",
                Shadow::Large => "large",
            }),
        ),
        ("shape.border", n(f.border)),
        (
            "shape.separators",
            s(match f.separators {
                Separators::Hairline => "hairline",
                Separators::Rule => "rule",
                Separators::None => "none",
            }),
        ),
        ("shape.ui_font", s(&f.ui_font)),
        ("shape.heading_font", s(&f.heading_font)),
        ("shape.ui_font_size", n(f.ui_font_size)),
        ("shape.motion", V::Boolean(f.motion)),
        ("shape.seal", V::Boolean(f.seal)),
        (
            "shape.controls",
            s(match f.controls {
                Controls::Native => "native",
                Controls::Tight => "tight",
                Controls::Compact => "compact",
            }),
        ),
        ("shape.pills", V::Boolean(f.pills)),
        (
            "shape.depth",
            s(match f.depth {
                Depth::Flat => "flat",
                Depth::Paper => "paper",
            }),
        ),
        (
            "shape.decor",
            s(if f.decor.is_empty() { "none" } else { &f.decor }),
        ),
        ("shape.gradient_buttons", V::Boolean(f.gradient_buttons)),
        (
            "dialog.look",
            s(match f.dialog_look {
                DialogLook::Solid => "solid",
                DialogLook::Glass => "glass",
            }),
        ),
        (
            "dialog.motion",
            s(match f.dialog_motion {
                DialogMotion::Pop => "pop",
                DialogMotion::Drop => "drop",
            }),
        ),
        (
            "tabs.place",
            s(match f.tabs_place {
                TabsPlace::Title => "title",
                TabsPlace::Bar => "bar",
                TabsPlace::Sidebar => "sidebar",
                TabsPlace::Hidden => "hidden",
            }),
        ),
        (
            "tabs.show",
            s(match f.tab_bar_show {
                TabShow::Always => "always",
                TabShow::Multiple => "multiple",
            }),
        ),
        (
            "tabs.shape",
            s(match f.tabs_shape {
                TabsShape::Flush => "flush",
                TabsShape::Pill => "pill",
                TabsShape::Underline => "underline",
            }),
        ),
        (
            "tabs.accent_edge",
            s(match f.tabs_accent {
                Edge::Top => "top",
                Edge::Bottom => "bottom",
            }),
        ),
        (
            "sidebar.side",
            s(match f.sidebar_side {
                SidebarSide::Left => "left",
                SidebarSide::Right => "right",
            }),
        ),
        ("sidebar.width", n(f.sidebar_width)),
        ("sidebar.rows", strs(&f.sidebar_rows)),
        (
            "sidebar.row_style",
            s(match f.row_style {
                RowStyle::Stripe => "stripe",
                RowStyle::Filled => "filled",
                RowStyle::Plain => "plain",
                RowStyle::Pill => "pill",
            }),
        ),
        ("sidebar.row_lines", V::Integer(i64::from(f.row_lines))),
        ("rail.enabled", V::Boolean(f.rail_enabled)),
        (
            "rail.panels",
            V::Array(f.rail_panels.iter().map(|p| s(p.key())).collect()),
        ),
        (
            "rail.icons",
            s(match f.rail_icons {
                RailIcons::Title => "title",
                RailIcons::Edge => "edge",
            }),
        ),
        ("rail.width", n(f.rail_width)),
        (
            "composer.style",
            s(match f.composer_style {
                ComposerStyle::Warp => "warp",
                ComposerStyle::Card => "card",
                ComposerStyle::Outline => "outline",
                ComposerStyle::Shadow => "shadow",
                ComposerStyle::Bare => "bare",
            }),
        ),
        (
            "composer.size",
            s(match f.composer_size {
                ComposerSize::Compact => "compact",
                ComposerSize::Regular => "regular",
                ComposerSize::Large => "large",
            }),
        ),
        ("composer.chips", strs(&f.composer_chips)),
        ("composer.hints", V::Boolean(f.composer_hints)),
        ("composer.tools", strs(&f.composer_tools)),
        (
            "blocks.style",
            s(match f.blocks_style {
                BlocksStyle::Edge => "edge",
                BlocksStyle::Card => "card",
                BlocksStyle::Line => "line",
            }),
        ),
        (
            "blocks.meta",
            s(match f.blocks_meta {
                BlocksMeta::Hover => "hover",
                BlocksMeta::Always => "always",
            }),
        ),
        ("blocks.agent_mark", V::Boolean(f.agent_mark)),
        ("terminal.padding", n(f.terminal_padding)),
        ("terminal.line_height", n(f.line_height)),
        (
            "terminal.cursor",
            s(match f.cursor_style {
                CursorStyle::Block => "block",
                CursorStyle::Bar => "bar",
                CursorStyle::Underline => "underline",
            }),
        ),
        ("terminal.cursor_blink", V::Boolean(f.cursor_blink)),
        ("terminal.inactive_dim", n(f.inactive_dim)),
    ];
    out.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// 没写 `form` 时这个主题配哪个造型预设。
pub fn default_form(theme: &str) -> &'static str {
    match theme {
        "晚霞" => "floating",
        "纸面" => "paper",
        _ => "flat",
    }
}

/// 什么都没选（没写主题，风格也是默认的水滴，风格也没带配色）：浅色用水滴配色，系统深色时只换形状、
/// 颜色跟系统走。这种配置和「系统」主题一样要跟着系统的深浅重算。
pub fn default_look(cfg: &AppearanceConfig, dir: Option<&Path>) -> bool {
    let picked = cfg.style.as_deref().or(cfg.form.as_deref());
    let style = picked.and_then(|n| crate::style::find_style(n, dir));
    cfg.theme.is_none()
        && style.as_ref().is_none_or(|s| s.theme.is_none())
        && match picked {
            None => true,
            Some(_) => style.is_some_and(|s| s.name == crate::style::DEFAULT_STYLE),
        }
}

pub fn resolve(cfg: &AppearanceConfig, dir: Option<&Path>, os: Os) -> (Resolved, Vec<String>) {
    let mut w = Vec::new();
    // 风格「连配色一起存」时带的配色：没写 theme 时用它。
    let style_theme = cfg
        .style
        .as_deref()
        .or(cfg.form.as_deref())
        .and_then(|n| crate::style::find_style(n, dir))
        .and_then(|s| s.theme);
    // 选风格带上它的配对配色（第 2 段 spec）：浅色风格在系统深色时也保持浅色（用户是特意选的）。
    let style_pair = cfg
        .style
        .as_deref()
        .or(cfg.form.as_deref())
        .and_then(|n| crate::style::find_style(n, dir))
        .and_then(|s| s.pairs_with);
    let fallback = match (default_look(cfg, dir), cfg.system.is_some_and(|s| s.dark)) {
        (true, true) => crate::LIQUID_DARK_THEME,
        (true, false) => crate::LIQUID_THEME,
        (false, _) => crate::DEFAULT_THEME,
    };
    let name = cfg
        .theme
        .as_deref()
        .or(style_theme.as_deref())
        .or(style_pair.as_deref().filter(|_| !default_look(cfg, dir)))
        .unwrap_or(fallback);
    let system = name == SYSTEM_THEME.0 || name.eq_ignore_ascii_case(SYSTEM_THEME.1);
    let found = match system {
        // 还没读到系统的外观：先按浅色、主题自己的强调色。
        true => Some(system_theme(cfg.system.unwrap_or_default())),
        false => find_theme(name, dir),
    };
    let theme = found.unwrap_or_else(|| {
        w.push(format!(
            "appearance.theme: no theme named {}; using {}",
            shown(name),
            crate::DEFAULT_THEME
        ));
        crate::find_builtin(crate::DEFAULT_THEME).expect("default theme is built in")
    });
    // 风格：写了 style 用它，否则旧的 form，再否则主题配的旧预设（晚霞、纸面），最后玻璃。
    let wanted =
        cfg.style
            .as_deref()
            .or(cfg.form.as_deref())
            .unwrap_or(match default_form(&theme.name) {
                "flat" => crate::style::DEFAULT_STYLE,
                other => other,
            });
    let style = crate::style::find_style(wanted, dir).unwrap_or_else(|| {
        // 有读不懂的风格文件：说出是哪个、哪里错（文件名和要的名字一样的排前面）。
        let mut broken = crate::style::broken_styles(dir);
        broken.sort_by_key(|(f, _)| !f.trim_end_matches(".toml").eq(wanted));
        let why: Vec<String> = broken
            .iter()
            .take(3)
            .map(|(f, e)| format!("styles/{f}: {e}"))
            .collect();
        w.push(match why.is_empty() {
            true => format!(
                "appearance.style: no style named {}; using {}",
                shown(wanted),
                crate::style::DEFAULT_STYLE
            ),
            false => format!(
                "appearance.style: no style named {}; using {} ({})",
                shown(wanted),
                crate::style::DEFAULT_STYLE,
                why.join("; ")
            ),
        });
        crate::style::find_style(crate::style::DEFAULT_STYLE, None).expect("default style")
    });
    let mut form = crate::form::glass();
    for (k, v) in &style.values {
        if let Err(why) = apply_key(&mut form, k, v) {
            w.push(match why.as_str() {
                "" => format!("style {}: unknown key {}", style.name, shown(k)),
                why => format!("style {}: {}: {why}", style.name, shown(k)),
            });
        }
    }
    crate::form::platform(&mut form, os, &style.values);
    for (k, v) in &cfg.overrides {
        if let Err(why) = apply_key(&mut form, k, v) {
            w.push(match why.as_str() {
                "" => format!("appearance: unknown key {}", shown(k)),
                why => format!("appearance.{}: {why}", shown(k)),
            });
        }
    }
    if !os.supports_window_opacity() && form.window_opacity < 1.0 {
        form.window_opacity = 1.0;
        w.push("appearance.window_opacity: not supported on this platform yet; ignored".into());
    }
    // 浮起时终端要离卡片的圆角足够远：画布是原生子视图，切不了圆角，不能伸到圆角外面。
    if form.panels == crate::form::Panels::Floating {
        form.terminal_padding = form.terminal_padding.max((0.3 * form.radius).ceil());
    }
    let (tokens, tw) = crate::derive(&theme);
    // 内置主题的对比度调整不打扰用户（经典配色照官方的值）；导入的、自己写的才说。
    // 「系统」主题是内置的「纸面 / 墨」换了名字和强调色，也算内置。
    let builtin_like =
        theme.name == SYSTEM_THEME.0 || crate::find_builtin(&theme.name).as_ref() == Some(&theme);
    if !builtin_like {
        w.extend(tw.into_iter().map(|t| format!("theme {}: {t}", theme.name)));
    }
    (
        Resolved {
            theme,
            tokens,
            form,
            style: style.name,
            pairs_with: style.pairs_with,
        },
        w,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_brings_paired_theme() {
        let cfg = AppearanceConfig {
            style: Some("锐利".into()),
            ..Default::default()
        };
        let r = resolve(&cfg, None, Os::MacOs).0;
        let pair = crate::style::find_style("锐利", None)
            .unwrap()
            .pairs_with
            .unwrap();
        assert_eq!(r.theme.name, pair);
    }

    #[test]
    fn light_style_stays_light_in_dark() {
        let cfg = AppearanceConfig {
            style: Some("水墨".into()),
            system: Some(SystemLook {
                dark: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let r = resolve(&cfg, None, Os::MacOs).0;
        let pair = crate::style::find_style("水墨", None).unwrap().pairs_with;
        assert_eq!(Some(r.theme.name.clone()), pair);
    }

    #[test]
    fn liquid_is_the_default() {
        use crate::form::*;
        let (r, w) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(
            (r.form.row_style, r.form.dialog_look, r.theme.name.as_str()),
            (RowStyle::Pill, DialogLook::Glass, "水滴")
        );
    }

    #[test]
    fn default_theme_follows_system_dark() {
        let cfg = AppearanceConfig {
            system: Some(SystemLook {
                dark: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let r = resolve(&cfg, None, Os::MacOs).0;
        assert_eq!((r.form.pills, r.theme.name.as_str()), (true, "深色水滴"));
    }

    #[test]
    fn chosen_theme_keeps_liquid_shape() {
        let cfg = AppearanceConfig {
            theme: Some("墨".into()),
            ..Default::default()
        };
        let r = resolve(&cfg, None, Os::MacOs).0;
        assert_eq!((r.form.pills, r.theme.name.as_str()), (true, "墨"));
    }

    #[test]
    fn new_style_keys_parse() {
        use crate::form::*;
        let mut f = glass();
        for (k, v) in [
            ("shape.controls", "tight"),
            ("dialog.look", "glass"),
            ("dialog.motion", "drop"),
            ("sidebar.row_style", "pill"),
        ] {
            apply_key(&mut f, k, &toml::Value::String(v.into())).unwrap();
        }
        apply_key(&mut f, "shape.pills", &toml::Value::Boolean(true)).unwrap();
        apply_key(&mut f, "shape.depth", &toml::Value::String("paper".into())).unwrap();
        apply_key(
            &mut f,
            "shape.decor",
            &toml::Value::String("chuanghua".into()),
        )
        .unwrap();
        apply_key(
            &mut f,
            "shape.gradient_buttons",
            &toml::Value::Boolean(true),
        )
        .unwrap();
        assert_eq!(
            (f.depth, f.decor.as_str(), f.gradient_buttons),
            (Depth::Paper, "chuanghua", true)
        );
        apply_key(
            &mut f,
            "shape.controls",
            &toml::Value::String("compact".into()),
        )
        .unwrap();
        assert_eq!(f.controls, Controls::Compact);
        apply_key(
            &mut f,
            "shape.controls",
            &toml::Value::String("tight".into()),
        )
        .unwrap();
        assert_eq!(
            (
                f.controls,
                f.pills,
                f.dialog_look,
                f.dialog_motion,
                f.row_style
            ),
            (
                Controls::Tight,
                true,
                DialogLook::Glass,
                DialogMotion::Drop,
                RowStyle::Pill
            )
        );
    }

    #[test]
    fn old_styles_unchanged_by_new_keys() {
        use crate::form::*;
        // 用户自己的风格文件没写新键：新键取 glass() 的默认值，和改版前一样。
        let dir = std::env::temp_dir().join(format!("berth-old-style-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("styles")).unwrap();
        std::fs::write(
            dir.join("styles/mine.toml"),
            "name = \"我的\"\n[shape]\nradius = 3\n",
        )
        .unwrap();
        let cfg = AppearanceConfig {
            style: Some("我的".into()),
            ..Default::default()
        };
        let (r, w) = resolve(&cfg, Some(&dir.join("themes")), Os::MacOs);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(w.is_empty(), "{w:?}");
        let f = r.form;
        assert_eq!(f.radius, 3.0);
        assert_eq!(
            (f.controls, f.pills, f.dialog_look, f.dialog_motion),
            (
                Controls::Native,
                false,
                DialogLook::Solid,
                DialogMotion::Pop
            )
        );
        assert!(f.depth == Depth::Flat && f.decor.is_empty() && !f.gradient_buttons);
    }
    use crate::form::{Panels, TitleBar};

    fn cfg(
        theme: Option<&str>,
        form: Option<&str>,
        kv: &[(&str, toml::Value)],
    ) -> AppearanceConfig {
        AppearanceConfig {
            theme: theme.map(str::to_string),
            style: None,
            form: form.map(str::to_string),
            icon_follows_theme: false,
            overrides: kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            system: None,
        }
    }

    /// 「系统」主题跟着系统的强调色与深浅变；别的主题不看系统。
    #[test]
    fn the_system_theme_follows_the_system() {
        let with = |name: &str, sys: SystemLook| {
            let mut c = cfg(Some(name), None, &[]);
            c.system = Some(sys);
            resolve(&c, None, Os::MacOs).0
        };
        let red = crate::Rgba::rgb(0xff3b30);
        let blue = crate::Rgba::rgb(0x0a84ff);
        let dark_red = with(
            "系统",
            SystemLook {
                accent: Some(red),
                dark: true,
            },
        );
        let light_blue = with(
            "System",
            SystemLook {
                accent: Some(blue),
                dark: false,
            },
        );
        assert_eq!(dark_red.tokens.appearance, crate::Appearance::Dark);
        assert_eq!(light_blue.tokens.appearance, crate::Appearance::Light);
        assert_eq!(dark_red.theme.seeds.accent, red);
        assert_eq!(light_blue.theme.seeds.accent, blue);
        assert_ne!(dark_red.tokens.ui["accent"], light_blue.tokens.ui["accent"]);
        // 没有系统强调色（Linux 没有门户）：用底色主题自己的，不出错。
        let plain = with(
            "系统",
            SystemLook {
                accent: None,
                dark: false,
            },
        );
        assert_eq!(
            plain.theme.seeds.accent,
            crate::find_builtin("纸面").unwrap().seeds.accent
        );
        // 别的主题不看系统。
        let dusk = with(
            "暮色",
            SystemLook {
                accent: Some(red),
                dark: false,
            },
        );
        assert_ne!(dusk.theme.seeds.accent, red);
        assert_eq!(list_themes(None)[0].0, "系统");
    }

    #[test]
    fn defaults_are_liquid_and_flat() {
        let (r, w) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(r.theme.name, "水滴");
        assert_eq!(
            (r.form.panels, r.form.title_bar),
            (Panels::Flat, TitleBar::Unified)
        );
    }

    #[test]
    fn clamps_and_warns() {
        let (r, w) = resolve(
            &cfg(
                None,
                None,
                &[("radius", 50.into()), ("line_height", 0.5.into())],
            ),
            None,
            Os::MacOs,
        );
        assert_eq!((r.form.radius, r.form.line_height), (20.0, 1.0));
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn unknown_theme_falls_back() {
        let (r, w) = resolve(&cfg(Some("没有这个"), None, &[]), None, Os::MacOs);
        assert_eq!(r.theme.name, "暮色");
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn duplicate_names_take_first_file() {
        let dir = std::env::temp_dir().join(format!("berth-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t = |accent: &str| {
            format!(
                "name = \"X\"\n[seeds]\nbackground = \"#101010\"\ntext = \"#eeeeee\"\naccent = \"{accent}\"\n"
            )
        };
        std::fs::write(dir.join("a.toml"), t("#ff0000")).unwrap();
        std::fs::write(dir.join("b.toml"), t("#00ff00")).unwrap();
        std::fs::write(dir.join("broken.toml"), "nope").unwrap();
        let (r, _) = resolve(&cfg(Some("X"), None, &[]), Some(&dir), Os::MacOs);
        assert_eq!(r.theme.seeds.accent, crate::Rgba::rgb(0xff0000));
        // 也能用文件名找。
        let (r, _) = resolve(&cfg(Some("b"), None, &[]), Some(&dir), Os::MacOs);
        assert_eq!(r.theme.seeds.accent, crate::Rgba::rgb(0x00ff00));
        let names: Vec<String> = list_themes(Some(&dir)).into_iter().map(|t| t.0).collect();
        assert!(
            names.len() >= 18 + 2 && names[0] == "系统" && names[1] == "暮色",
            "{names:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn afterglow_defaults_to_floating_and_paper_to_paper() {
        let (r, _) = resolve(&cfg(Some("Afterglow"), None, &[]), None, Os::MacOs);
        assert_eq!(r.form.panels, Panels::Floating);
        let (r, _) = resolve(&cfg(Some("纸面"), None, &[]), None, Os::MacOs);
        assert_eq!(r.form, crate::form::preset_for("paper", Os::MacOs).unwrap());
    }

    #[test]
    fn tab_bar_style_and_show_are_settable() {
        use crate::form::{TabBar, TabShow};
        let (r, _) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
        assert_eq!(
            (r.form.tab_bar, r.form.tab_bar_show),
            // 窗口布局改版：默认标签在侧栏（标题栏里不画），两个以上才显示。
            (TabBar::Hidden, TabShow::Multiple)
        );
        let (r, w) = resolve(
            &cfg(
                None,
                None,
                &[
                    ("tab_bar", "title_row".into()),
                    ("tab_bar_show", "multiple".into()),
                ],
            ),
            None,
            Os::MacOs,
        );
        assert_eq!(
            (r.form.tab_bar, r.form.tab_bar_show),
            (TabBar::TitleRow, TabShow::Multiple)
        );
        assert!(w.is_empty(), "{w:?}");
        let (_, w) = resolve(
            &cfg(None, None, &[("tab_bar", "sideways".into())]),
            None,
            Os::MacOs,
        );
        assert_eq!(w.len(), 1);
    }

    /// 输入框：默认贴着终端区、一条分割线、紧凑；样式有五种，尺寸三档。
    #[test]
    fn composer_look_is_settable() {
        use crate::form::{ComposerSize, ComposerStyle};
        let (r, _) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
        assert_eq!(r.form.composer_style, ComposerStyle::Warp);
        assert_eq!(r.form.composer_size, ComposerSize::Compact);
        for (name, want) in [
            ("warp", ComposerStyle::Warp),
            ("card", ComposerStyle::Card),
            ("outline", ComposerStyle::Outline),
            ("shadow", ComposerStyle::Shadow),
            ("bare", ComposerStyle::Bare),
        ] {
            let (r, w) = resolve(
                &cfg(None, None, &[("composer.style", name.into())]),
                None,
                Os::MacOs,
            );
            assert_eq!(r.form.composer_style, want);
            assert!(w.is_empty(), "{w:?}");
        }
        let (r, w) = resolve(
            &cfg(None, None, &[("composer.size", "large".into())]),
            None,
            Os::MacOs,
        );
        assert_eq!(r.form.composer_size, ComposerSize::Large);
        assert!(w.is_empty(), "{w:?}");
    }

    /// 输入框底部工具栏放哪几样：默认全放；能只留几样；写错的名字警告。
    #[test]
    fn composer_tools_are_settable() {
        let (r, _) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
        assert_eq!(r.form.composer_tools, ["mode", "file", "commands", "send"]);
        let list = |v: &[&str]| {
            toml::Value::Array(
                v.iter()
                    .map(|s| toml::Value::String(s.to_string()))
                    .collect(),
            )
        };
        let (r, w) = resolve(
            &cfg(None, None, &[("composer.tools", list(&["send", "file"]))]),
            None,
            Os::MacOs,
        );
        assert_eq!(r.form.composer_tools, ["send", "file"]);
        assert!(w.is_empty(), "{w:?}");
        let (_, w) = resolve(
            &cfg(None, None, &[("composer.tools", list(&["rocket"]))]),
            None,
            Os::MacOs,
        );
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn every_platform_hides_the_system_title_bar() {
        // 三个平台都隐藏系统标题栏、内容顶到上面（原生风格 spec §4、§5：Windows 11、GNOME 的 header bar）；用户可以改回系统的。
        for os in [Os::MacOs, Os::Windows, Os::Linux] {
            let (r, _) = resolve(&AppearanceConfig::default(), None, os);
            assert_eq!(r.form.title_bar, TitleBar::Unified, "{os:?}");
        }
        let (r, _) = resolve(
            &cfg(None, None, &[("title_bar", "system".into())]),
            None,
            Os::Linux,
        );
        assert_eq!(r.form.title_bar, TitleBar::System);
        let (r, _) = resolve(
            &cfg(None, None, &[("title_bar", "unified".into())]),
            None,
            Os::Linux,
        );
        assert_eq!(r.form.title_bar, TitleBar::Unified);
    }

    #[test]
    fn explicit_override_beats_preset() {
        let (r, w) = resolve(
            &cfg(
                Some("晚霞"),
                Some("sharp"),
                &[
                    ("gap", 4.into()),
                    (
                        "sidebar_rows",
                        toml::Value::Array(vec!["port".into(), "x".into()]),
                    ),
                ],
            ),
            None,
            Os::MacOs,
        );
        assert_eq!((r.form.radius, r.form.gap), (0.0, 4.0));
        assert_eq!(r.form.sidebar_rows, ["port"]);
        assert_eq!(w.len(), 1, "{w:?}");
    }

    #[test]
    fn floating_padding_covers_the_corner() {
        let (r, _) = resolve(
            &cfg(
                Some("晚霞"),
                None,
                &[("terminal_padding", 0.into()), ("radius", 20.into())],
            ),
            None,
            Os::MacOs,
        );
        assert!(
            r.form.terminal_padding >= 0.3 * 20.0,
            "{}",
            r.form.terminal_padding
        );
        let (r, _) = resolve(
            &cfg(None, Some("flat"), &[("terminal_padding", 0.into())]),
            None,
            Os::MacOs,
        );
        assert_eq!(r.form.terminal_padding, 0.0);
    }

    #[test]
    fn opacity_is_ignored_where_unsupported() {
        let (r, w) = resolve(
            &cfg(None, None, &[("window_opacity", 0.8.into())]),
            None,
            Os::Linux,
        );
        assert!(!Os::Linux.supports_window_opacity());
        assert_eq!(r.form.window_opacity, 1.0);
        assert_eq!(w.len(), 1, "{w:?}");
    }

    #[test]
    fn opacity_supported_on_macos() {
        assert!(Os::MacOs.supports_window_opacity());
        let (r, w) = resolve(
            &cfg(None, None, &[("window_opacity", 0.8.into())]),
            None,
            Os::MacOs,
        );
        assert_eq!((r.form.window_opacity, w.len()), (0.8, 0), "{w:?}");
    }

    #[test]
    fn nan_is_rejected() {
        let (r, w) = resolve(
            &cfg(None, None, &[("radius", f64::NAN.into())]),
            None,
            Os::MacOs,
        );
        assert_eq!(r.form.radius, crate::form::glass().radius);
        assert_eq!(w.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_huge_files_are_skipped() {
        let dir = std::env::temp_dir().join(format!("berth-themes-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.bin");
        std::fs::write(&big, vec![b'#'; 300 * 1024]).unwrap();
        std::os::unix::fs::symlink(&big, dir.join("x.toml")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.toml")).unwrap();
        assert!(user_themes(Some(&dir)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_values_and_unknown_keys_warn() {
        let (r, w) = resolve(
            &cfg(
                None,
                Some("wobbly"),
                &[
                    ("density", "huge".into()),
                    ("nope", 1.into()),
                    ("motion", false.into()),
                ],
            ),
            None,
            Os::MacOs,
        );
        assert!(!r.form.motion);
        assert_eq!(w.len(), 3, "{w:?}");
    }

    #[test]
    fn user_values_beat_the_table() {
        let (r, _) = resolve(
            &cfg(None, None, &[("ui_font_size", 15.0.into())]),
            None,
            Os::Windows,
        );
        assert_eq!(r.form.ui_font_size, 15.0);
        let (r, _) = resolve(&AppearanceConfig::default(), None, Os::Windows);
        assert_eq!(r.form.ui_font_size, 14.0);
    }
}
