//! 内置主题（spec §5.2）：与程序坞图标成对的 9 套原创，另有许可证允许的经典配色。顺序就是色板的顺序。

use crate::ThemeFile;

/// 程序坞图标的 8 套（与 `berth_client::config::APP_ICONS` 一致；那边的测试断言两边相同）。
pub const ICONS: [&str; 11] = [
    "bay",
    "night",
    "porcelain",
    "dusk",
    "harbor",
    "mint",
    "ocean",
    "grape",
    "paper",
    "ink",
    "sakura",
];

pub const DEFAULT_THEME: &str = "暮色";

/// 默认风格（水滴）在浅色时配的主题。
pub const LIQUID_THEME: &str = "水滴";

/// 默认风格在系统深色时配的主题。
pub const LIQUID_DARK_THEME: &str = "深色水滴";

const FILES: &[&str] = &[
    include_str!("../themes/dusk.toml"),
    include_str!("../themes/afterglow.toml"),
    include_str!("../themes/paper.toml"),
    include_str!("../themes/harbor.toml"),
    include_str!("../themes/mint.toml"),
    include_str!("../themes/ocean.toml"),
    include_str!("../themes/grape.toml"),
    include_str!("../themes/ink.toml"),
    include_str!("../themes/sakura.toml"),
    include_str!("../themes/liquid.toml"),
    include_str!("../themes/liquid-dark.toml"),
    include_str!("../themes/night.toml"),
    include_str!("../themes/xuan.toml"),
    include_str!("../themes/plain.toml"),
    include_str!("../themes/aurora.toml"),
    include_str!("../themes/papercut.toml"),
    include_str!("../themes/glassmorph.toml"),
    include_str!("../themes/style-ink-wash.toml"),
    include_str!("../themes/style-paper.toml"),
    include_str!("../themes/style-organic.toml"),
    include_str!("../themes/style-floating.toml"),
    include_str!("../themes/style-flat.toml"),
    include_str!("../themes/style-modernist.toml"),
    include_str!("../themes/style-sharp.toml"),
    include_str!("../themes/style-compact.toml"),
    include_str!("../themes/tao.toml"),
    include_str!("../themes/xiangcheng-muzi.toml"),
    include_str!("../themes/yeqing-tuifei.toml"),
    include_str!("../themes/qiujin-mozi.toml"),
    include_str!("../themes/dianqing-haitang.toml"),
    include_str!("../themes/xingye.toml"),
    include_str!("../themes/nord.toml"),
    include_str!("../themes/solarized-dark.toml"),
    include_str!("../themes/solarized-light.toml"),
    include_str!("../themes/dracula.toml"),
    include_str!("../themes/catppuccin-mocha.toml"),
    include_str!("../themes/catppuccin-latte.toml"),
    include_str!("../themes/gruvbox-dark.toml"),
    include_str!("../themes/tokyo-night.toml"),
];

pub fn builtins() -> Vec<ThemeFile> {
    FILES
        .iter()
        .filter_map(|t| ThemeFile::parse(t).ok().map(|(f, _)| f))
        .collect()
}

/// 按 `name` 或 `name_en` 找（英文名不分大小写）。
pub fn find_builtin(name: &str) -> Option<ThemeFile> {
    builtins().into_iter().find(|t| {
        t.name == name
            || t.name_en
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 主按钮上的字够清楚（WCAG AA 4.5）：暖纸的主按钮、玻璃拟态渐变的两端。
    #[test]
    fn primary_buttons_are_readable() {
        use crate::color::contrast;
        for (theme, keys) in [
            ("暖纸", &["accent"][..]),
            ("玻璃拟态", &["accent", "accent2"][..]),
        ] {
            let t = crate::derive(&find_builtin(theme).unwrap_or_else(|| panic!("{theme}"))).0;
            let on = t.ui["fg.on_accent"];
            for k in keys {
                let c = contrast(on, t.ui[*k]);
                assert!(c >= 4.5, "{theme} {k}: {c:.2}");
            }
        }
    }

    const ORIGINAL: [&str; 11] = [
        "暮色",
        "晚霞",
        "纸面",
        "港湾",
        "薄荷",
        "深海",
        "葡萄",
        "墨",
        "樱",
        "水滴",
        "深色水滴",
    ];

    /// 界面重做 spec §5.4：中国风家族恰好五套。
    #[test]
    fn chinese_family_has_five_themes() {
        let names: Vec<String> = builtins()
            .into_iter()
            .filter(|t| t.family.as_deref() == Some("中国风"))
            .map(|t| t.name)
            .collect();
        assert_eq!(
            names,
            ["香橙·暮紫", "夜青·褪绯", "秋金·墨紫", "靛青·海棠", "星夜"]
        );
    }

    /// 字与底至少 7:1，强调色在底上至少 3:1（新加的配色；经典配色照官方的值，不改）。
    #[test]
    fn builtin_contrast_floors() {
        for t in builtins() {
            if t.family.as_deref() == Some("经典") {
                continue;
            }
            let s = &t.seeds;
            let text = crate::color::contrast(s.text, s.background);
            assert!(text >= 7.0, "{}: text {text}", t.name);
            let accent = crate::color::contrast(s.accent, s.background);
            assert!(accent >= 3.0, "{}: accent {accent}", t.name);
        }
    }

    /// 风格配的配色也是原创的：对比度本来就要够。
    #[test]
    fn style_palettes_need_no_contrast_fixes() {
        for t in builtins()
            .iter()
            .filter(|t| t.family.as_deref() == Some("Berth 风格"))
        {
            let (_, w) = crate::derive(t);
            assert!(w.is_empty(), "{}: {w:?}", t.name);
        }
    }

    /// 设置窗口、分段、方块的选中项：`fg.primary` 字压在 `accent.soft` 底上，每套内置配色都要够 4.5:1。
    #[test]
    fn selected_label_reads_on_soft_accent() {
        for t in builtins() {
            let (k, _) = crate::derive(&t);
            let c = crate::color::contrast(k.get("fg.primary"), k.get("accent.soft"));
            // 经典配色照官方的值，放宽到 4:1。
            let min = if t.family.as_deref() == Some("经典") {
                4.0
            } else {
                4.5
            };
            assert!(c >= min, "{}: {c:.2}", t.name);
        }
    }

    #[test]
    fn every_builtin_has_a_family() {
        for t in builtins() {
            let f = t.family.as_deref().unwrap_or("");
            assert!(crate::resolve::families().contains(&f), "{}: {f}", t.name);
        }
        assert!(find_builtin("陶").is_some_and(|t| t.family.as_deref() == Some("Berth 原创")));
    }

    #[test]
    fn every_builtin_parses() {
        for t in FILES {
            let (f, w) = ThemeFile::parse(t).unwrap();
            assert!(w.is_empty(), "{}: {w:?}", f.name);
            assert!(f.name_en.is_some(), "{}", f.name);
        }
        assert!(FILES.len() >= 16);
        assert_eq!(builtins().len(), FILES.len());
    }

    /// 原创的 11 套对比度本来就要够（不靠推导时调）；经典配色照官方的值，被调过可以。
    #[test]
    fn originals_need_no_contrast_fixes() {
        let names: Vec<String> = builtins().iter().take(11).map(|t| t.name.clone()).collect();
        assert_eq!(names, ORIGINAL);
        for t in builtins().iter().take(11) {
            let (_, w) = crate::derive(t);
            assert!(w.is_empty(), "{}: {w:?}", t.name);
        }
    }

    #[test]
    fn names_are_unique() {
        let all = builtins();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.name, b.name);
                assert_ne!(a.name_en, b.name_en);
            }
        }
    }

    #[test]
    fn found_by_either_name() {
        assert_eq!(find_builtin("afterglow"), find_builtin("晚霞"));
        assert!(find_builtin(DEFAULT_THEME).is_some());
        assert!(find_builtin("nope").is_none());
    }

    #[test]
    fn paired_icons_exist() {
        for t in builtins() {
            if let Some(i) = &t.pairs_with_icon {
                assert!(ICONS.contains(&i.as_str()), "{}: {i}", t.name);
            }
        }
        assert_eq!(
            find_builtin("晚霞").unwrap().pairs_with_icon.as_deref(),
            Some("dusk")
        );
    }
}
