//! 外观页（界面改版 spec §5.7）：色板、造型预设与参数。改了立刻套到窗口上（不写文件），
//! 「保存」只写改过的键，「取消」/ Esc 恢复打开时的样子。

use berth_client::config::Setting;
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Swatch};
use berth_theme::{AppearanceConfig, Os};
use std::collections::BTreeMap;

pub const SAVE: &str = "appearance.save";
pub const CHANGE: &str = "appearance.change";

pub type Values = BTreeMap<String, String>;

/// 数值参数：(键, 可选的值)。用胶囊选，值都在 spec 的范围里。
const STEPS: &[(&str, &[&str])] = &[
    ("radius", &["0", "4", "6", "8", "10", "12", "16", "20"]),
    ("gap", &["0", "4", "6", "8", "10", "12", "16"]),
    ("terminal_padding", &["0", "4", "8", "12", "16", "24"]),
    ("inactive_dim", &["0", "0.15", "0.25", "0.4", "0.6"]),
    ("line_height", &["1", "1.1", "1.2", "1.3", "1.4", "1.6"]),
    ("ui_font_size", &["11", "12", "13", "14", "15", "16"]),
    ("sidebar_width", &["180", "200", "220", "260", "300", "360"]),
];

fn word<T: PartialEq>(v: T, map: &[(T, &'static str)]) -> &'static str {
    map.iter().find(|(k, _)| *k == v).map_or("", |(_, w)| w)
}

fn num(f: f32) -> String {
    let s = format!("{f:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 打开时的值：照配置推出来的外观。
pub fn initial(cfg: &AppearanceConfig, r: &berth_theme::Resolved) -> Values {
    use berth_theme::form::*;
    let f = &r.form;
    let mut v = Values::new();
    let mut put = |k: &str, val: String| {
        v.insert(k.to_string(), val);
    };
    put("theme", r.theme.name.clone());
    put("form", cfg.form.clone().unwrap_or_else(|| "custom".into()));
    put(
        "title_bar",
        word(
            f.title_bar,
            &[
                (TitleBar::System, "system"),
                (TitleBar::Unified, "unified"),
                (TitleBar::Compact, "compact"),
            ],
        )
        .into(),
    );
    put(
        "panels",
        word(
            f.panels,
            &[(Panels::Flat, "flat"), (Panels::Floating, "floating")],
        )
        .into(),
    );
    put(
        "shadow",
        word(
            f.shadow,
            &[
                (Shadow::None, "none"),
                (Shadow::Small, "small"),
                (Shadow::Medium, "medium"),
                (Shadow::Large, "large"),
            ],
        )
        .into(),
    );
    put(
        "density",
        word(
            f.density,
            &[
                (Density::Compact, "compact"),
                (Density::Standard, "standard"),
                (Density::Comfortable, "comfortable"),
            ],
        )
        .into(),
    );
    put(
        "cursor_style",
        word(
            f.cursor_style,
            &[
                (CursorStyle::Block, "block"),
                (CursorStyle::Bar, "bar"),
                (CursorStyle::Underline, "underline"),
            ],
        )
        .into(),
    );
    put(
        "sidebar_position",
        word(
            f.sidebar_side,
            &[(SidebarSide::Left, "left"), (SidebarSide::Right, "right")],
        )
        .into(),
    );
    put("radius", num(f.radius));
    put("gap", num(f.gap));
    put("terminal_padding", num(f.terminal_padding));
    put("inactive_dim", num(f.inactive_dim));
    put("line_height", num(f.line_height));
    put("ui_font_size", num(f.ui_font_size));
    put("sidebar_width", num(f.sidebar_width));
    put("ui_font", f.ui_font.clone());
    for row in ["latest", "port", "dir"] {
        put(
            &format!("row_{row}"),
            if f.sidebar_rows.iter().any(|r| r == row) {
                "1"
            } else {
                "0"
            }
            .into(),
        );
    }
    put("motion", if f.motion { "1" } else { "0" }.into());
    put(
        "icon_follows_theme",
        if cfg.icon_follows_theme { "1" } else { "0" }.into(),
    );
    v
}

/// 换了造型预设：参数回到预设的值，主题与其余开关不动。
pub fn apply_preset(values: &Values, preset: &str) -> Values {
    let Some(f) = berth_theme::form::preset(preset) else {
        return values.clone();
    };
    let cfg = AppearanceConfig {
        theme: values.get("theme").cloned(),
        form: Some(preset.into()),
        ..Default::default()
    };
    let r = berth_theme::Resolved {
        theme: berth_theme::find_builtin(berth_theme::DEFAULT_THEME).expect("default theme"),
        tokens: berth_theme::derive(
            &berth_theme::find_builtin(berth_theme::DEFAULT_THEME).expect("default theme"),
        )
        .0,
        form: f,
    };
    let fresh = initial(&cfg, &r);
    let mut out = values.clone();
    for (k, v) in fresh {
        if !matches!(
            k.as_str(),
            "theme" | "icon_follows_theme" | "ui_font" | "title_bar"
        ) {
            out.insert(k, v);
        }
    }
    out
}

/// 每个造型参数写进配置时的样子。
fn setting(key: &str, v: &str) -> Option<Setting> {
    match key {
        "radius" | "gap" | "terminal_padding" | "inactive_dim" | "line_height" | "ui_font_size"
        | "sidebar_width" => v.parse::<f64>().ok().map(Setting::Float),
        "title_bar" | "panels" | "shadow" | "density" | "cursor_style" | "sidebar_position"
        | "ui_font" => Some(Setting::Str(v.to_string())),
        "motion" => Some(Setting::Bool(v == "1")),
        _ => None,
    }
}

fn rows(v: &Values) -> Vec<String> {
    ["port", "dir", "latest"]
        .into_iter()
        .filter(|r| v.get(&format!("row_{r}")).is_some_and(|x| x == "1"))
        .map(str::to_string)
        .collect()
}

/// 当前的值 → 外观配置（预览用）。
pub fn draft(values: &Values) -> AppearanceConfig {
    let mut overrides = Vec::new();
    for (k, v) in values {
        let value = match setting(k, v) {
            Some(Setting::Float(f)) => toml::Value::Float(f),
            Some(Setting::Str(s)) => toml::Value::String(s),
            Some(Setting::Bool(b)) => toml::Value::Boolean(b),
            _ => continue,
        };
        overrides.push((k.clone(), value));
    }
    overrides.push((
        "sidebar_rows".into(),
        toml::Value::Array(rows(values).into_iter().map(toml::Value::String).collect()),
    ));
    AppearanceConfig {
        theme: values.get("theme").cloned(),
        form: values
            .get("form")
            .filter(|f| f.as_str() != "custom")
            .cloned(),
        icon_follows_theme: values.get("icon_follows_theme").is_some_and(|v| v == "1"),
        overrides,
    }
}

/// 要写进配置的：只有和打开时不一样的；跟着主题换图标时另写 `[app] icon`。
pub fn edits(
    before: &Values,
    after: &Values,
    icon_of: impl Fn(&str) -> Option<String>,
) -> Vec<(&'static str, &'static str, Setting)> {
    let mut out = Vec::new();
    let changed = |k: &str| before.get(k) != after.get(k);
    let text = |k: &str| after.get(k).cloned().unwrap_or_default();
    for key in ["theme", "form"] {
        if changed(key) {
            out.push(("appearance", key, Setting::Str(text(key))));
        }
    }
    if changed("icon_follows_theme") {
        out.push((
            "appearance",
            "icon_follows_theme",
            Setting::Bool(text("icon_follows_theme") == "1"),
        ));
    }
    const KEYS: [&str; 15] = [
        "title_bar",
        "panels",
        "shadow",
        "density",
        "cursor_style",
        "sidebar_position",
        "radius",
        "gap",
        "terminal_padding",
        "inactive_dim",
        "line_height",
        "ui_font_size",
        "sidebar_width",
        "ui_font",
        "motion",
    ];
    for key in KEYS {
        if changed(key)
            && let Some(s) = setting(key, &text(key))
        {
            out.push(("appearance", key, s));
        }
    }
    if rows(before) != rows(after) {
        out.push(("appearance", "sidebar_rows", Setting::List(rows(after))));
    }
    if changed("theme")
        && text("icon_follows_theme") == "1"
        && let Some(icon) = icon_of(&text("theme"))
    {
        out.push(("app", "icon", Setting::Str(icon)));
    }
    out
}

fn chips(key: &str, options: &[(&str, &str)], values: &Values) -> Item {
    Item::Choice {
        key: key.into(),
        options: options
            .iter()
            .map(|(v, t)| (v.to_string(), t.to_string()))
            .collect(),
        selected: values.get(key).cloned().unwrap_or_default(),
    }
}

fn toggle(key: &str, label: &str, values: &Values) -> Item {
    Item::Toggle {
        key: key.into(),
        label: label.into(),
        on: values.get(key).is_some_and(|v| v == "1"),
    }
}

/// 色板：内置的在前，导入的在后。英文界面用英文名。
pub fn swatches(dir: Option<&std::path::Path>) -> Vec<Swatch> {
    let en = berth_i18n::lang() == berth_i18n::Lang::En;
    berth_theme::builtins()
        .into_iter()
        .chain(
            berth_theme::resolve::user_themes(dir)
                .into_iter()
                .map(|(_, t)| t),
        )
        .map(|t| {
            let label = match (&t.name_en, en) {
                (Some(e), true) => e.clone(),
                _ => t.name.clone(),
            };
            Swatch {
                value: t.name.clone(),
                label,
                bg: t.seeds.background.u32(),
                accent: t.seeds.accent.u32(),
                fg: t.seeds.text.u32(),
            }
        })
        .collect()
}

/// 外观页开着时的状态。
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// 打开时的值（保存时对比、取消时恢复）。
    pub opened: Values,
    pub values: Values,
    pub swatches: Vec<Swatch>,
    /// 换预设、导入后加一：外壳清掉表单里选过的，按新的值重画。
    pub id: u64,
    pub status: Option<String>,
}

/// 外观页的表单。`id` 换了，外壳就清掉上一个表单里选的（换预设时用）。
pub fn form(
    values: &Values,
    swatches: Vec<Swatch>,
    id: u64,
    os: Os,
    status: Option<String>,
) -> Form {
    let experimental = os != Os::MacOs;
    let unified = if experimental {
        tr!("融合（实验）")
    } else {
        tr!("融合")
    };
    let compact = if experimental {
        tr!("紧凑（实验）")
    } else {
        tr!("紧凑")
    };
    let mut items = vec![
        Item::Muted(tr!("配色").into()),
        Item::Swatches {
            key: "theme".into(),
            options: swatches,
            selected: values.get("theme").cloned().unwrap_or_default(),
            import: tr!("＋ 导入…").into(),
        },
        toggle("icon_follows_theme", tr!("程序坞图标跟着主题换"), values),
        Item::Muted(tr!("造型").into()),
        chips(
            "form",
            &[
                ("flat", tr!("平铺")),
                ("floating", tr!("浮起")),
                ("paper", tr!("纸片")),
                ("sharp", tr!("锐利")),
                ("compact", tr!("紧凑")),
                ("custom", tr!("自定义")),
            ],
            values,
        ),
        Item::Text(tr!("标题栏（重开窗口后生效）").into()),
        chips(
            "title_bar",
            &[
                ("system", tr!("系统")),
                ("unified", unified),
                ("compact", compact),
            ],
            values,
        ),
        Item::Text(tr!("面板（重开窗口后生效）").into()),
        chips(
            "panels",
            &[("flat", tr!("铺满")), ("floating", tr!("浮起"))],
            values,
        ),
        Item::Text(tr!("阴影").into()),
        chips(
            "shadow",
            &[
                ("none", tr!("无")),
                ("small", tr!("小")),
                ("medium", tr!("中")),
                ("large", tr!("大")),
            ],
            values,
        ),
        Item::Text(tr!("密度").into()),
        chips(
            "density",
            &[
                ("compact", tr!("紧凑")),
                ("standard", tr!("标准")),
                ("comfortable", tr!("宽松")),
            ],
            values,
        ),
    ];
    let labels: [(&str, &str); 7] = [
        ("radius", tr!("圆角")),
        ("gap", tr!("面板间距")),
        ("terminal_padding", tr!("终端留白")),
        ("inactive_dim", tr!("没选中的栏变暗")),
        ("line_height", tr!("终端行高")),
        ("ui_font_size", tr!("界面字号")),
        ("sidebar_width", tr!("侧栏宽度")),
    ];
    for (key, label) in labels {
        let steps = STEPS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(&[][..], |(_, s)| s);
        let opts: Vec<(&str, &str)> = steps.iter().map(|s| (*s, *s)).collect();
        items.push(Item::Text(label.into()));
        let mut c = chips(key, &opts, values);
        // 现在的值不在这几档里（手写进配置的）：也列出来，免得看不出选的是哪个。
        if let Item::Choice {
            options, selected, ..
        } = &mut c
            && !options.iter().any(|(v, _)| v == selected)
            && !selected.is_empty()
        {
            options.push((selected.clone(), selected.clone()));
        }
        items.push(c);
    }
    items.extend([
        Item::Text(tr!("光标").into()),
        chips(
            "cursor_style",
            &[
                ("block", tr!("方块")),
                ("bar", tr!("竖线")),
                ("underline", tr!("下划线")),
            ],
            values,
        ),
        Item::Text(tr!("侧栏位置（重开窗口后生效）").into()),
        chips(
            "sidebar_position",
            &[("left", tr!("左")), ("right", tr!("右"))],
            values,
        ),
        Item::Muted(tr!("侧栏每行显示").into()),
        toggle("row_latest", tr!("agent 最新的一句话"), values),
        toggle("row_port", tr!("端口"), values),
        toggle("row_dir", tr!("目录"), values),
        Item::Input {
            key: "ui_font".into(),
            label: tr!("界面字体（空着 = 系统的）").into(),
            initial: values.get("ui_font").cloned().unwrap_or_default(),
        },
        toggle("motion", tr!("动效（状态点呼吸、转圈）"), values),
    ]);
    Form {
        id: format!("appearance-{id}"),
        title: tr!("外观").into(),
        items,
        status: status.map(|s| (s, true)),
        buttons: vec![
            Button::new(tr!("取消"), CANCEL),
            Button::new(tr!("保存"), SAVE),
        ],
        submit: SAVE.into(),
        submit_shift: String::new(),
        change: CHANGE.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Values {
        let cfg = AppearanceConfig::default();
        let (r, _) = berth_theme::resolve(&cfg, None, Os::MacOs);
        initial(&cfg, &r)
    }

    #[test]
    fn only_changed_keys_are_written() {
        let before = start();
        assert_eq!(before["theme"], "暮色");
        assert_eq!(edits(&before, &before, |_| None), Vec::new());
        let mut after = before.clone();
        after.insert("radius".into(), "4".into());
        after.insert("row_dir".into(), "1".into());
        let e = edits(&before, &after, |_| None);
        assert_eq!(
            e,
            vec![
                ("appearance", "radius", Setting::Float(4.0)),
                (
                    "appearance",
                    "sidebar_rows",
                    Setting::List(vec!["port".into(), "dir".into(), "latest".into()])
                ),
            ]
        );
    }

    #[test]
    fn changing_theme_moves_icon_when_following() {
        let before = start();
        let mut after = before.clone();
        after.insert("theme".into(), "港湾".into());
        after.insert("icon_follows_theme".into(), "1".into());
        let e = edits(&before, &after, |t| {
            (t == "港湾").then(|| "harbor".to_string())
        });
        assert!(e.contains(&("appearance", "theme", Setting::Str("港湾".into()))));
        assert!(e.contains(&("app", "icon", Setting::Str("harbor".into()))));
        assert!(e.contains(&("appearance", "icon_follows_theme", Setting::Bool(true))));
    }

    #[test]
    fn preset_resets_params() {
        let mut v = start();
        v.insert("radius".into(), "20".into());
        let f = apply_preset(&v, "floating");
        assert_eq!(
            (f["form"].as_str(), f["radius"].as_str(), f["gap"].as_str()),
            ("floating", "12", "10")
        );
        assert_eq!(f["theme"], v["theme"]);
    }

    #[test]
    fn draft_round_trips_through_resolve() {
        let mut v = start();
        v.insert("radius".into(), "8".into());
        v.insert("cursor_style".into(), "bar".into());
        let (r, w) = berth_theme::resolve(&draft(&v), None, Os::MacOs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(r.form.radius, 8.0);
        assert_eq!(r.form.cursor_style, berth_theme::form::CursorStyle::Bar);
    }

    #[test]
    fn the_form_offers_every_value() {
        let v = start();
        let f = form(&v, vec![], 1, Os::Windows, None);
        let d = f.defaults();
        for k in v.keys() {
            assert!(d.contains_key(k), "{k}");
        }
        assert!(f.items.len() > 12);
    }
}
