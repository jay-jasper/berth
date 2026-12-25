//! 配置里的 `[appearance]` → 用哪个主题、什么造型（spec §5.6）。数值夹在范围里，出问题的写进警告。

use crate::form::{Form, preset_for};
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

/// 全部主题：(名字, 英文名, 是不是内置)。内置在前（色板顺序），导入的按文件名。
pub fn list_themes(dir: Option<&Path>) -> Vec<(String, Option<String>, bool)> {
    std::iter::once((
        SYSTEM_THEME.0.to_string(),
        Some(SYSTEM_THEME.1.to_string()),
        true,
    ))
    .chain(
        crate::builtins()
            .into_iter()
            .map(|t| (t.name, t.name_en, true)),
    )
    .chain(
        user_themes(dir)
            .into_iter()
            .map(|(_, t)| (t.name, t.name_en, false)),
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

/// 一项造型参数；返回 Err(原因) 时这一项不改。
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
            form.density = match pick(&["compact", "standard", "comfortable"])?.as_str() {
                "compact" => Density::Compact,
                "standard" => Density::Standard,
                _ => Density::Comfortable,
            }
        }
        "tab_bar" => {
            form.tab_bar = match pick(&["bar", "title_row", "hidden"])?.as_str() {
                "bar" => crate::form::TabBar::Bar,
                "title_row" => crate::form::TabBar::TitleRow,
                _ => crate::form::TabBar::Hidden,
            }
        }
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
                _ => form.window_opacity = clamped,
            }
            if clamped != n {
                return Err(format!("{n} is out of range {lo}–{hi}; using {clamped}"));
            }
        }
    }
    Ok(())
}

/// 没写 `form` 时这个主题配哪个造型预设。
pub fn default_form(theme: &str) -> &'static str {
    match theme {
        "晚霞" => "floating",
        "纸面" => "paper",
        _ => "flat",
    }
}

pub fn resolve(cfg: &AppearanceConfig, dir: Option<&Path>, os: Os) -> (Resolved, Vec<String>) {
    let mut w = Vec::new();
    let name = cfg.theme.as_deref().unwrap_or(crate::DEFAULT_THEME);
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
    let default_form = default_form(&theme.name);
    let mut form = match cfg.form.as_deref().map(|f| (f, preset_for(f, os))) {
        Some((_, Some(f))) => f,
        Some((bad, None)) => {
            w.push(format!(
                "appearance.form: {} ({})",
                shown(bad),
                crate::form::PRESETS.join(" / ")
            ));
            preset_for(default_form, os).expect("preset")
        }
        None => preset_for(default_form, os).expect("preset"),
    };
    for (k, v) in &cfg.overrides {
        if let Err(why) = apply(&mut form, k, v) {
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
    if crate::find_builtin(&theme.name).as_ref() != Some(&theme) {
        w.extend(tw.into_iter().map(|t| format!("theme {}: {t}", theme.name)));
    }
    (
        Resolved {
            theme,
            tokens,
            form,
        },
        w,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::{Panels, TitleBar};

    fn cfg(
        theme: Option<&str>,
        form: Option<&str>,
        kv: &[(&str, toml::Value)],
    ) -> AppearanceConfig {
        AppearanceConfig {
            theme: theme.map(str::to_string),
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
    fn defaults_are_dusk_and_flat() {
        let (r, w) = resolve(&AppearanceConfig::default(), None, Os::MacOs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(r.theme.name, "暮色");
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
            (TabBar::Bar, TabShow::Always)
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
        assert_eq!(r.form.radius, crate::form::preset("flat").unwrap().radius);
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
