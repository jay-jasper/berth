//! 内置主题（spec §5.2）：与程序坞图标成对的 9 套原创，另有许可证允许的经典配色。顺序就是色板的顺序。

use crate::ThemeFile;

/// 程序坞图标的 8 套（与 `berth_client::config::APP_ICONS` 一致；那边的测试断言两边相同）。
pub const ICONS: [&str; 8] = [
    "dusk", "harbor", "mint", "ocean", "grape", "paper", "ink", "sakura",
];

pub const DEFAULT_THEME: &str = "暮色";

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

    const ORIGINAL: [&str; 9] = [
        "暮色", "晚霞", "纸面", "港湾", "薄荷", "深海", "葡萄", "墨", "樱",
    ];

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

    /// 原创的 9 套对比度本来就要够（不靠推导时调）；经典配色照官方的值，被调过可以。
    #[test]
    fn originals_need_no_contrast_fixes() {
        let names: Vec<String> = builtins().iter().take(9).map(|t| t.name.clone()).collect();
        assert_eq!(names, ORIGINAL);
        for t in builtins().iter().take(9) {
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
