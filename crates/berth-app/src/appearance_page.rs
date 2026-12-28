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
/// 数值参数的滑块一格走多少（范围照 `berth_theme::form::RANGES`）。
const STEPS: &[(&str, f64)] = &[
    ("radius", 1.0),
    ("gap", 1.0),
    ("terminal_padding", 1.0),
    ("inactive_dim", 0.05),
    ("line_height", 0.05),
    ("ui_font_size", 1.0),
    ("sidebar_width", 10.0),
    ("window_opacity", 0.05),
];

/// 一个数值参数的滑块。
fn slider(key: &str, label: &str, values: &Values) -> Item {
    let (min, max) = berth_theme::form::RANGES
        .iter()
        .find(|(k, _, _)| *k == key)
        .map_or((0.0, 1.0), |(_, lo, hi)| (f64::from(*lo), f64::from(*hi)));
    let step = STEPS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or(1.0, |(_, s)| *s);
    let value = values.get(key).and_then(|v| v.parse().ok()).unwrap_or(min);
    Item::Slider {
        key: key.into(),
        label: label.into(),
        min,
        max,
        step,
        value,
    }
}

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
    put(
        "form",
        cfg.form
            .clone()
            .unwrap_or_else(|| berth_theme::resolve::default_form(&r.theme.name).into()),
    );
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
        "tab_bar",
        word(
            f.tab_bar,
            &[
                (TabBar::Bar, "bar"),
                (TabBar::TitleRow, "title_row"),
                (TabBar::Hidden, "hidden"),
            ],
        )
        .into(),
    );
    put(
        "tab_bar_show",
        word(
            f.tab_bar_show,
            &[(TabShow::Always, "always"), (TabShow::Multiple, "multiple")],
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
    for row in berth_theme::form::SIDEBAR_ROWS {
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
        "cursor_blink",
        if f.cursor_blink { "1" } else { "0" }.into(),
    );
    put("window_opacity", format!("{}", f.window_opacity));
    put(
        "icon_follows_theme",
        if cfg.icon_follows_theme { "1" } else { "0" }.into(),
    );
    v
}

/// 每个造型参数写进配置时的样子。
fn setting(key: &str, v: &str) -> Option<Setting> {
    match key {
        "radius" | "gap" | "terminal_padding" | "inactive_dim" | "line_height" | "ui_font_size"
        | "sidebar_width" | "window_opacity" => v.parse::<f64>().ok().map(Setting::Float),
        "title_bar" | "panels" | "shadow" | "density" | "cursor_style" | "sidebar_position"
        | "ui_font" | "tab_bar" | "tab_bar_show" => Some(Setting::Str(v.to_string())),
        "motion" | "cursor_blink" => Some(Setting::Bool(v == "1")),
        _ => None,
    }
}

fn rows(v: &Values) -> Vec<String> {
    // 页面上没开关的（分支、agent 状态）也照原值写回，不丢。
    berth_theme::form::SIDEBAR_ROWS
        .into_iter()
        .filter(|r| v.get(&format!("row_{r}")).is_some_and(|x| x == "1"))
        .map(str::to_string)
        .collect()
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

/// 色板：「系统」第一个，内置的在前，导入的在后。英文界面用英文名。
pub fn swatches(
    dir: Option<&std::path::Path>,
    system: Option<berth_theme::SystemLook>,
) -> Vec<Swatch> {
    let en = berth_i18n::lang() == berth_i18n::Lang::En;
    // 「系统」的色块照系统现在的样子（深浅、强调色）。
    std::iter::once(berth_theme::resolve::system_theme(
        system.unwrap_or_default(),
    ))
    .chain(berth_theme::builtins())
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

/// 造型预设管的几项：换预设时回到预设的值。
const PRESET_KEYS: [&str; 7] = [
    "panels",
    "gap",
    "radius",
    "shadow",
    "border",
    "density",
    "title_bar",
];

/// 外观页开着时的状态。预览与保存走同一条路：配置文件里的外观，盖上用户在页上动过的键（`touched`），
/// 再交给 `resolve`——所以看到的就是存下去之后的样子。
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// 打开时配置里的外观。
    pub config: AppearanceConfig,
    /// 用户在页上动过的键与它现在的值。
    pub touched: Values,
    /// 页上显示的值（照预览推出来的外观）。
    pub values: Values,
    pub swatches: Vec<Swatch>,
    /// 显示的值不是用户刚选的那些时（换了预设、主题带来了别的造型、导入）加一：外壳清掉表单里选过的，按新的值重画。
    pub id: u64,
    pub status: Option<String>,
    dir: Option<std::path::PathBuf>,
}

impl Page {
    pub fn open(
        config: AppearanceConfig,
        dir: Option<std::path::PathBuf>,
        swatches: Vec<Swatch>,
    ) -> Page {
        let r = berth_theme::resolve(&config, dir.as_deref(), Os::current()).0;
        let values = initial(&config, &r);
        Page {
            config,
            touched: Values::new(),
            values,
            swatches,
            id: 1,
            status: None,
            dir,
        }
    }

    /// 页上的改动（外壳交来的全部值）：记下变了的键，按新的草稿重算显示的值。
    pub fn change(&mut self, sent: &Values, _dir: Option<&std::path::Path>) {
        for (k, v) in sent {
            if self.values.get(k) == Some(v) {
                continue;
            }
            self.touched.insert(k.clone(), v.clone());
            if k == "form" {
                for p in PRESET_KEYS {
                    self.touched.remove(p);
                }
            }
        }
        // 先换成刚交来的值（侧栏每行显示什么是从这里拼的），再按草稿重算。
        self.values = sent.clone();
        let cfg = self.draft();
        let r = berth_theme::resolve(&cfg, self.dir.as_deref(), Os::current()).0;
        let fresh = initial(&cfg, &r);
        if fresh != *sent {
            self.id += 1;
        }
        self.values = fresh;
    }

    /// 选中一个主题（导入之后）。
    pub fn select_theme(&mut self, name: &str) {
        let mut sent = self.values.clone();
        sent.insert("theme".into(), name.into());
        self.change(&sent, None);
        self.id += 1;
    }

    /// 预览用的外观：配置里的，盖上动过的键。
    pub fn draft(&self) -> AppearanceConfig {
        let mut cfg = self.config.clone();
        for (k, v) in &self.touched {
            match k.as_str() {
                "theme" => cfg.theme = Some(v.clone()),
                "form" => cfg.form = Some(v.clone()),
                "icon_follows_theme" => cfg.icon_follows_theme = v == "1",
                key => {
                    let value = match setting(key, v) {
                        Some(Setting::Float(f)) => toml::Value::Float(f),
                        Some(Setting::Str(s)) => toml::Value::String(s),
                        Some(Setting::Bool(b)) => toml::Value::Boolean(b),
                        _ => continue,
                    };
                    cfg.overrides.retain(|(o, _)| o != key);
                    cfg.overrides.push((key.to_string(), value));
                }
            }
        }
        if k_rows_touched(&self.touched) {
            cfg.overrides.retain(|(o, _)| o != "sidebar_rows");
            let list = rows(&self.values)
                .into_iter()
                .map(toml::Value::String)
                .collect();
            cfg.overrides
                .push(("sidebar_rows".into(), toml::Value::Array(list)));
        }
        // 换了预设：配置里原有的预设项不再盖住它。
        if self.touched.contains_key("form") {
            cfg.overrides.retain(|(o, _)| {
                !PRESET_KEYS.contains(&o.as_str()) || self.touched.contains_key(o)
            });
        }
        cfg
    }

    /// 要写进配置的：只有动过的键；换了预设时把配置里盖着预设的那几项也写成预设的值；跟着主题换图标时另写 `[app] icon`。
    pub fn edits(
        &self,
        icon_of: impl Fn(&str) -> Option<String>,
    ) -> Vec<(&'static str, &'static str, Setting)> {
        let mut out = Vec::new();
        let t = |k: &str| self.touched.get(k);
        for key in ["theme", "form"] {
            if let Some(v) = t(key) {
                out.push(("appearance", key, Setting::Str(v.clone())));
            }
        }
        if let Some(v) = t("icon_follows_theme") {
            out.push(("appearance", "icon_follows_theme", Setting::Bool(v == "1")));
        }
        const KEYS: [&str; 19] = [
            "tab_bar",
            "tab_bar_show",
            "window_opacity",
            "cursor_blink",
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
            let reset = t("form").is_some()
                && PRESET_KEYS.contains(&key)
                && self.config.overrides.iter().any(|(o, _)| o == key);
            let value = t(key).or_else(|| reset.then(|| &self.values[key]));
            if let Some(v) = value
                && let Some(s) = setting(key, v)
            {
                out.push(("appearance", key, s));
            }
        }
        if k_rows_touched(&self.touched) {
            out.push((
                "appearance",
                "sidebar_rows",
                Setting::List(rows(&self.values)),
            ));
        }
        if t("theme").is_some()
            && self
                .values
                .get("icon_follows_theme")
                .is_some_and(|v| v == "1")
            && let Some(icon) = icon_of(&self.values["theme"])
        {
            out.push(("app", "icon", Setting::Str(icon)));
        }
        out
    }
}

fn k_rows_touched(t: &Values) -> bool {
    t.keys().any(|k| k.starts_with("row_"))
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
        Item::Text(tr!("标题栏（重启 Berth 后生效）").into()),
        chips(
            "title_bar",
            &[
                ("system", tr!("系统")),
                ("unified", unified),
                ("compact", compact),
            ],
            values,
        ),
        Item::Text(tr!("面板（重启 Berth 后生效）").into()),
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
        items.push(slider(key, label, values));
    }
    items.extend([
        Item::Text(tr!("标签栏").into()),
        chips(
            "tab_bar",
            &[
                ("bar", tr!("铺满一排")),
                ("title_row", tr!("放在标题行")),
                ("hidden", tr!("不显示")),
            ],
            values,
        ),
        chips(
            "tab_bar_show",
            &[
                ("always", tr!("总是显示")),
                ("multiple", tr!("两个以上才显示")),
            ],
            values,
        ),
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
        toggle("cursor_blink", tr!("光标闪烁"), values),
    ]);
    // 窗口半透明只在支持的平台上列出来（别的平台写了也照 1.0 用）。
    if os.supports_window_opacity() {
        items.push(slider(
            "window_opacity",
            tr!("窗口不透明度（新开的窗口生效）"),
            values,
        ));
    }
    items.extend([
        Item::Text(tr!("侧栏位置（重启 Berth 后生效）").into()),
        chips(
            "sidebar_position",
            &[("left", tr!("左")), ("right", tr!("右"))],
            values,
        ),
        Item::Muted(tr!("侧栏每行显示").into()),
        toggle("row_latest", tr!("agent 最新的一句话"), values),
        toggle("row_port", tr!("端口"), values),
        toggle("row_dir", tr!("目录"), values),
        toggle("row_branch", tr!("分支"), values),
        toggle("row_agent", tr!("agent 状态"), values),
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

    fn page(cfg: AppearanceConfig) -> Page {
        Page::open(cfg, None, vec![])
    }

    fn pick(p: &mut Page, k: &str, v: &str) {
        let mut sent = p.values.clone();
        sent.insert(k.into(), v.into());
        p.change(&sent, None);
    }

    fn resolved(cfg: &AppearanceConfig) -> berth_theme::Resolved {
        berth_theme::resolve(cfg, None, Os::MacOs).0
    }

    #[test]
    fn previewing_a_theme_matches_saving_it() {
        let mut p = page(AppearanceConfig::default());
        assert_eq!(p.values["form"], "flat");
        pick(&mut p, "theme", "晚霞");
        // 晚霞默认配浮起：预览里就是浮起，页面上也显示出来。
        let preview = resolved(&p.draft());
        assert_eq!(preview.form.panels, berth_theme::form::Panels::Floating);
        assert_eq!(p.values["form"], "floating");
        // 只写主题；照写下去的配置推出来和预览一样。
        let e = p.edits(|_| None);
        assert_eq!(
            e,
            vec![("appearance", "theme", Setting::Str("晚霞".into()))]
        );
        let saved = AppearanceConfig {
            theme: Some("晚霞".into()),
            ..Default::default()
        };
        assert_eq!(resolved(&saved), preview);
    }

    #[test]
    fn a_preset_keeps_settings_it_does_not_own() {
        let cfg = AppearanceConfig {
            overrides: vec![
                ("cursor_style".into(), toml::Value::String("bar".into())),
                ("motion".into(), toml::Value::Boolean(false)),
                ("radius".into(), toml::Value::Integer(3)),
            ],
            ..Default::default()
        };
        let mut p = page(cfg);
        pick(&mut p, "form", "floating");
        let r = resolved(&p.draft());
        assert_eq!(r.form.cursor_style, berth_theme::form::CursorStyle::Bar);
        assert!(!r.form.motion);
        // 圆角是预设管的：回到预设的值。
        assert_eq!(r.form.radius, 12.0);
        assert_eq!(p.values["radius"], "12");
    }

    #[test]
    fn only_touched_keys_are_written() {
        let mut p = page(AppearanceConfig::default());
        assert_eq!(p.edits(|_| None), Vec::new());
        pick(&mut p, "radius", "4");
        pick(&mut p, "row_dir", "0");
        assert_eq!(
            p.edits(|_| None),
            vec![
                ("appearance", "radius", Setting::Float(4.0)),
                (
                    "appearance",
                    "sidebar_rows",
                    Setting::List(
                        ["branch", "port", "latest", "agent"]
                            .map(String::from)
                            .to_vec()
                    )
                ),
            ]
        );
    }

    #[test]
    fn changing_theme_moves_icon_when_following() {
        let mut p = page(AppearanceConfig::default());
        pick(&mut p, "icon_follows_theme", "1");
        pick(&mut p, "theme", "港湾");
        let e = p.edits(|t| (t == "港湾").then(|| "harbor".to_string()));
        assert!(e.contains(&("appearance", "theme", Setting::Str("港湾".into()))));
        assert!(e.contains(&("app", "icon", Setting::Str("harbor".into()))));
        assert!(e.contains(&("appearance", "icon_follows_theme", Setting::Bool(true))));
    }

    #[test]
    fn the_form_offers_every_value() {
        let p = page(AppearanceConfig::default());
        let f = form(&p.values, vec![], 1, Os::Windows, None);
        let d = f.defaults();
        // 窗口不透明度只在支持的平台（macOS）上列出来。
        for k in p.values.keys().filter(|k| *k != "window_opacity") {
            assert!(d.contains_key(k), "{k}");
        }
        assert!(f.items.len() > 12);
        let mac = form(&p.values, vec![], 1, Os::MacOs, None).defaults();
        assert!(mac.contains_key("window_opacity"));
    }
}
