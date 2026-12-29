//! 风格（界面重做 spec §5.2）：一个文件管布局与造型。内置的编进程序；用户的放在配置目录的 `styles/` 下。

use std::path::Path;

use crate::form::Form;

/// 默认风格。
pub const DEFAULT_STYLE: &str = "水滴";

/// 读进来的风格文件：各节摊平成 `节.键`。
#[derive(Clone, Debug, PartialEq)]
pub struct StyleFile {
    pub name: String,
    pub name_en: Option<String>,
    /// 推荐搭配的配色。
    pub pairs_with: Option<String>,
    /// 「连配色一起存」时写的配色：加载这个风格时同时套它。
    pub theme: Option<String>,
    pub values: Vec<(String, toml::Value)>,
    /// 文件名（不带扩展名）；内置的是英文名，旧预设名（flat、sharp…）靠它认。
    pub stem: String,
}

const BUILTIN: [(&str, &str); 16] = [
    ("liquid", include_str!("../styles/liquid.toml")),
    ("night", include_str!("../styles/night.toml")),
    ("xuan", include_str!("../styles/xuan.toml")),
    ("plain", include_str!("../styles/plain.toml")),
    ("aurora", include_str!("../styles/aurora.toml")),
    ("papercut", include_str!("../styles/papercut.toml")),
    ("glassmorph", include_str!("../styles/glassmorph.toml")),
    ("glass", include_str!("../styles/glass.toml")),
    ("organic", include_str!("../styles/organic.toml")),
    ("modernist", include_str!("../styles/modernist.toml")),
    ("ink-wash", include_str!("../styles/ink-wash.toml")),
    ("flat", include_str!("../styles/flat.toml")),
    ("floating", include_str!("../styles/floating.toml")),
    ("paper", include_str!("../styles/paper.toml")),
    ("sharp", include_str!("../styles/sharp.toml")),
    ("compact", include_str!("../styles/compact.toml")),
];

fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(60).collect()
}

pub fn parse_style(text: &str) -> Result<StyleFile, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| e.message().to_string())?;
    let word = |k: &str| {
        table
            .get(k)
            .and_then(|v| v.as_str())
            .map(|s| shown(s.trim()))
    };
    let name = word("name")
        .filter(|n| !n.is_empty())
        .ok_or("style file needs name = \"…\"")?;
    let mut values = Vec::new();
    for (k, v) in &table {
        match (k.as_str(), v) {
            ("name" | "name_en" | "pairs_with" | "theme", _) => {}
            (section, toml::Value::Table(t)) => {
                for (key, val) in t {
                    values.push((format!("{section}.{key}"), val.clone()));
                }
            }
            // 节外面的别的键：照原样交给 apply（认不出就警告）。
            (k, v) => values.push((k.to_string(), v.clone())),
        }
    }
    Ok(StyleFile {
        name,
        name_en: word("name_en"),
        pairs_with: word("pairs_with"),
        theme: word("theme"),
        values,
        stem: String::new(),
    })
}

pub fn builtin_styles() -> Vec<StyleFile> {
    BUILTIN
        .iter()
        .map(|(stem, text)| StyleFile {
            stem: stem.to_string(),
            ..parse_style(text).expect("builtin style parses")
        })
        .collect()
}

/// 风格目录：主题目录（`resolve` 收到的 `dir`）旁边的 `styles/`。
pub fn styles_dir_of(themes: &Path) -> std::path::PathBuf {
    themes.with_file_name("styles")
}

/// `styles/` 下的风格（按文件名排序，读不了的跳过）。`dir` 是主题目录。
pub fn user_styles(dir: Option<&Path>) -> Vec<StyleFile> {
    let Some(dir) = dir else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(styles_dir_of(dir)) else {
        return Vec::new();
    };
    let mut out: Vec<StyleFile> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let stem = e.path().file_stem()?.to_string_lossy().into_owned();
            Some(StyleFile {
                stem,
                ..parse_style(&text).ok()?
            })
        })
        .collect();
    out.sort_by(|a, b| a.stem.cmp(&b.stem));
    out
}

/// `styles/` 里读不懂的文件：(文件名, 哪里错)。
pub fn broken_styles(dir: Option<&Path>) -> Vec<(String, String)> {
    let Some(dir) = dir else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(styles_dir_of(dir)) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let text = match std::fs::read_to_string(e.path()) {
                Ok(t) => t,
                Err(err) => return Some((name, err.to_string())),
            };
            parse_style(&text).err().map(|why| (name, shown(&why)))
        })
        .collect();
    out.sort();
    out
}

/// 用户的风格名：和内置的撞了（名字、英文名、旧预设名）就加「（我的）」，免得被内置的盖住选不到。
pub fn own_name(name: &str) -> String {
    let taken = builtin_styles().iter().any(|b| {
        b.name == name
            || b.stem.eq_ignore_ascii_case(name)
            || b.name_en
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(name))
    });
    match taken {
        true => format!("{name}（我的）"),
        false => name.to_string(),
    }
}

/// 风格文件换个名字（改第一行 `name = …`；没有就加在最前面）。
pub fn with_name(text: &str, name: &str) -> String {
    let line = format!("name = {}", toml::Value::String(name.to_string()));
    let mut done = false;
    let mut out: Vec<String> = text
        .lines()
        .map(
            |l| match !done && l.trim_start().starts_with("name") && l.contains('=') {
                true if l.split('=').next().is_some_and(|k| k.trim() == "name") => {
                    done = true;
                    line.clone()
                }
                _ => l.to_string(),
            },
        )
        .collect();
    if !done {
        out.insert(0, line);
    }
    out.join("\n") + "\n"
}

/// 按名字找：内置优先（名字、英文名、文件名），再找 `styles/` 里的。
pub fn find_style(name: &str, dir: Option<&Path>) -> Option<StyleFile> {
    let hit = |s: &StyleFile| {
        s.name == name
            || s.stem == name
            || s.name_en
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(name))
    };
    builtin_styles()
        .into_iter()
        .find(hit)
        .or_else(|| user_styles(dir).into_iter().find(hit))
}

/// (名字, 英文名, 是不是内置)：内置在前。用户文件和内置重名的不列（用不上）。
pub fn list_styles(dir: Option<&Path>) -> Vec<(String, Option<String>, bool)> {
    let builtin = builtin_styles();
    let mut out: Vec<_> = builtin
        .iter()
        .map(|s| (s.name.clone(), s.name_en.clone(), true))
        .collect();
    for s in user_styles(dir) {
        if !out.iter().any(|(n, _, _)| *n == s.name) {
            out.push((s.name, s.name_en, false));
        }
    }
    out
}

/// 存为 / 导出：只写和玻璃不同的键（`theme` 给了就写）。
pub fn style_text(name: &str, name_en: Option<&str>, form: &Form, theme: Option<&str>) -> String {
    let base = crate::resolve::form_values(&crate::form::glass());
    let mine = crate::resolve::form_values(form);
    let q = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut out = format!("name = {}\n", q(name));
    if let Some(e) = name_en {
        out += &format!("name_en = {}\n", q(e));
    }
    if let Some(t) = theme {
        out += &format!("theme = {}\n", q(t));
    }
    let mut section = "";
    for (k, v) in &mine {
        if base.iter().any(|(bk, bv)| bk == k && bv == v) {
            continue;
        }
        let (sec, key) = k.split_once('.').expect("form_values keys are dotted");
        if sec != section {
            out += &format!("\n[{sec}]\n");
            section = sec;
        }
        out += &format!("{key} = {v}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::*;
    use crate::resolve::{AppearanceConfig, Os, resolve};

    fn cfg_kv(style: Option<&str>, kv: &[(&str, toml::Value)]) -> AppearanceConfig {
        AppearanceConfig {
            style: style.map(str::to_string),
            overrides: kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            ..Default::default()
        }
    }
    fn cfg_style(s: &str) -> AppearanceConfig {
        cfg_kv(Some(s), &[])
    }
    /// 唯一名字的临时目录（并行跑的测试不撞）。
    fn tempdir_with(rel: &str, text: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "berth-style-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
        d
    }

    #[test]
    fn builtin_styles_use_sidebar_rows() {
        use crate::form::{RowStyle, TabShow, TabsPlace};
        for st in builtin_styles() {
            let f = resolve(
                &AppearanceConfig {
                    style: Some(st.name.clone()),
                    ..Default::default()
                },
                None,
                Os::MacOs,
            )
            .0
            .form;
            // 标签不列在侧栏（pane 行就是入口，不重复）。
            assert_eq!(f.tabs_place, TabsPlace::Hidden, "{}", st.name);
            assert_eq!(f.tab_bar_show, TabShow::Multiple, "{}", st.name);
            // 行的样子各套不同（第 2 段：胶囊、彩条、填色、无）；都是单行。
            let _: RowStyle = f.row_style;
            assert_eq!(f.row_lines, 1, "{}", st.name);
        }
    }

    #[test]
    fn every_old_name_resolves() {
        for n in [
            "玻璃", "Glass", "glass", "水墨", "圆润", "锐利", "扁平", "flat", "浮起", "纸面",
            "锐角", "sharp", "紧凑",
        ] {
            assert!(find_style(n, None).is_some(), "{n}");
        }
    }

    /// 16 套一眼能分出来：形状（圆角、材质、行样子、弹窗材质）加配色，两两不同；每套都有自己的配色。
    #[test]
    fn styles_are_distinct() {
        let looks: Vec<(String, String)> = builtin_styles()
            .iter()
            .map(|s| {
                let r = resolve(&cfg_style(&s.name), None, Os::MacOs).0;
                let f = r.form;
                let shape = format!(
                    "{:?}",
                    (f.radius as i32, f.material, f.row_style, f.dialog_look)
                );
                (shape, r.theme.name)
            })
            .collect();
        for (i, a) in looks.iter().enumerate() {
            for b in &looks[i + 1..] {
                assert_ne!(a.1, b.1, "same palette: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn round_two_styles_exist() {
        for n in ["夜航", "宣纸", "素白", "极光", "新剪纸", "玻璃拟态"] {
            let s = find_style(n, None).unwrap_or_else(|| panic!("{n}"));
            let pair = s.pairs_with.clone().unwrap();
            assert!(crate::find_builtin(&pair).is_some(), "{n}: {pair}");
        }
    }

    #[test]
    fn builtin_styles_parse_and_cover_the_spec() {
        let names: Vec<_> = builtin_styles().into_iter().map(|s| s.name).collect();
        for n in [
            "玻璃", "圆润", "锐利", "水墨", "扁平", "浮起", "纸面", "锐角", "紧凑",
        ] {
            assert!(names.contains(&n.to_string()), "{n}");
        }
    }

    #[test]
    fn glass_keeps_sidebar_layout() {
        let (r, w) = resolve(&cfg_style("玻璃"), None, Os::MacOs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(r.style, "玻璃");
        assert_eq!(r.form.tabs_place, TabsPlace::Hidden);
        assert!(r.form.rail_enabled && r.form.material);
        assert_eq!(r.form.row_style, RowStyle::Plain);
        // 默认输入框是浮起的卡片（照 Warp / AgentTerm 重做后）。
        assert_eq!(r.form.composer_style, ComposerStyle::Card);
    }

    #[test]
    fn four_new_styles_match_the_spec_table() {
        let f = |n| resolve(&cfg_style(n), None, Os::MacOs).0.form;
        assert_eq!(f("圆润").radius, 16.0);
        assert_eq!(f("圆润").tabs_shape, TabsShape::Pill);
        assert_eq!(f("圆润").blocks_style, BlocksStyle::Card);
        assert_eq!(f("圆润").composer_style, ComposerStyle::Card);
        assert_eq!(f("锐利").radius, 0.0);
        assert_eq!(f("锐利").separators, Separators::Rule);
        assert_eq!(f("锐利").composer_style, ComposerStyle::Bare);
        assert_eq!(f("水墨").radius, 6.0);
        assert_eq!(f("水墨").background, Background::Wash);
        assert!(f("水墨").seal);
        assert_eq!(f("玻璃").radius, 8.0);
    }

    #[test]
    fn old_appearance_keys_still_apply() {
        let c = AppearanceConfig {
            form: Some("paper".into()),
            ..cfg_kv(
                None,
                &[
                    ("tab_bar", "bar".into()),
                    ("sidebar_rows", toml::Value::Array(vec!["dir".into()])),
                ],
            )
        };
        let (r, w) = resolve(&c, None, Os::MacOs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(r.form.tabs_place, TabsPlace::Bar);
        assert_eq!(r.form.sidebar_rows, ["dir"]);
        // 旧预设名只管造型，布局取新默认。
        assert!(r.form.rail_enabled);
        assert_eq!(r.form.panels, Panels::Floating);
    }

    #[test]
    fn dotted_overrides_win_over_the_style() {
        let c = cfg_kv(
            None,
            &[
                ("shape.radius", 12.into()),
                ("tabs.place", "sidebar".into()),
            ],
        );
        let r = resolve(&c, None, Os::MacOs).0;
        assert_eq!(r.form.radius, 12.0);
        assert_eq!(r.form.tabs_place, TabsPlace::Sidebar);
    }

    #[test]
    fn user_style_with_bad_values_still_loads() {
        let d = tempdir_with(
            "styles/mine.toml",
            "name = \"我的\"\n[shape]\nradius = 99\nbogus = 1\n[tabs]\nplace = 3\n",
        );
        let (r, w) = resolve(&cfg_style("我的"), Some(&d.join("themes")), Os::MacOs);
        assert_eq!(r.style, "我的");
        assert_eq!(r.form.radius, 20.0);
        assert_eq!(r.form.tabs_place, TabsPlace::Title);
        assert_eq!(w.len(), 3, "{w:?}");
    }

    /// 列表里有一项写错：认得的照用、写错的警告（和侧栏字段一样）。
    #[test]
    fn a_bad_list_item_keeps_the_good_ones() {
        let c = cfg_kv(
            None,
            &[(
                "rail.panels",
                toml::Value::Array(vec!["files".into(), "nope".into(), "ports".into()]),
            )],
        );
        let (r, w) = resolve(&c, None, Os::MacOs);
        assert_eq!(r.form.rail_panels, [RailPanel::Files, RailPanel::Ports]);
        assert_eq!(w.len(), 1, "{w:?}");
    }

    /// 读不懂的风格文件：警告里说是哪个文件、哪里错（不只是「没有这个风格」）。
    #[test]
    fn a_broken_style_file_says_why() {
        let d = tempdir_with("styles/mine.toml", "name = \"我的\"\n[shape\nradius = 3\n");
        let (r, w) = resolve(&cfg_style("mine"), Some(&d.join("themes")), Os::MacOs);
        assert_eq!(r.style, DEFAULT_STYLE);
        assert!(w.iter().any(|x| x.contains("mine.toml")), "{w:?}");
    }

    /// 和内置风格撞名（名字、英文名、旧预设名）：存 / 导入时改成「名字（我的）」，不然选不到。
    #[test]
    fn colliding_names_get_a_suffix() {
        assert_eq!(own_name("玻璃"), "玻璃（我的）");
        assert_eq!(own_name("glass"), "glass（我的）");
        assert_eq!(own_name("paper"), "paper（我的）");
        assert_eq!(own_name("安静"), "安静");
        let text = with_name("name = \"玻璃\"\n[shape]\nradius = 3\n", "玻璃（我的）");
        let s = parse_style(&text).unwrap();
        assert_eq!(s.name, "玻璃（我的）");
        assert_eq!(s.values.len(), 1);
    }

    #[test]
    fn builtin_name_wins_over_user_file() {
        let d = tempdir_with("styles/x.toml", "name = \"玻璃\"\n[shape]\nradius = 3\n");
        assert_eq!(
            resolve(&cfg_style("玻璃"), Some(&d.join("themes")), Os::MacOs)
                .0
                .form
                .radius,
            8.0
        );
    }

    #[test]
    fn style_text_round_trips() {
        let mut f = resolve(&AppearanceConfig::default(), None, Os::MacOs)
            .0
            .form;
        f.radius = 14.0;
        f.tabs_place = TabsPlace::Hidden;
        let s = parse_style(&style_text("我的", None, &f, Some("墨"))).unwrap();
        assert_eq!(s.theme.as_deref(), Some("墨"));
        assert!(s.values.iter().any(|(k, _)| k == "shape.radius"));
        // 和玻璃一样的不写。
        assert!(!s.values.iter().any(|(k, _)| k == "rail.enabled"));
        let mut g = glass();
        for (k, v) in &s.values {
            crate::resolve::apply_key(&mut g, k, v).unwrap();
        }
        assert_eq!((g.radius, g.tabs_place), (14.0, TabsPlace::Hidden));
    }
}
