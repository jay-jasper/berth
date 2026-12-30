//! 外观页（界面重做 spec §5.7）：风格 → 配色（按家族分组）→ 分组的自定义 → 存为 / 导出 / 导入。
//! 改了立刻套到窗口上；设置窗口里停下来就写，别处点「保存」才写。只写改过的键（风格的 `节.键`）。
//! 换风格只换风格，清掉单独改过的布局键，页上出「撤销」。

use berth_client::config::Setting;
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Swatch};
use berth_theme::resolve::{form_values, style_key};
use berth_theme::{AppearanceConfig, Os};
use std::collections::BTreeMap;

pub const SAVE: &str = "appearance.save";
pub const CHANGE: &str = "appearance.change";
/// 「用推荐配色」。
pub const USE_PAIRED: &str = "appearance.paired";
/// 换风格之后的「撤销」。
pub const UNDO: &str = "appearance.undo";
/// 「↺」：这一项回到风格的值（后面接键名）。
pub const RESET: &str = "appearance.reset:";
/// 「存为我的风格」、「导出…」。
pub const SAVE_STYLE: &str = "appearance.save_style";
pub const EXPORT_STYLE: &str = "appearance.export_style";
/// 存为风格的名字、连配色一起存（不是外观的值，不进 `values`）。
pub const STYLE_NAME: &str = "style_name";
pub const WITH_THEME: &str = "style_with_theme";

pub type Values = BTreeMap<String, String>;

/// 列表键在页上是一排开关：`键:选项`。
const LISTS: [(&str, &[&str]); 4] = [
    ("sidebar.rows", &berth_theme::form::SIDEBAR_ROWS),
    ("composer.chips", &berth_theme::form::COMPOSER_CHIPS),
    ("composer.tools", &berth_theme::form::COMPOSER_TOOLS),
    ("rail.panels", &["changes", "files", "ports", "sessions"]),
];

/// 页上不给改的（晕染的颜色跟着配色走）。
/// 页上不给改的：晕染的颜色跟着配色走（风格文件里能写）。
const HIDDEN: [&str; 1] = ["window.wash_colors"];

fn num(f: f64) -> String {
    let s = format!("{f:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 一个外观的全部风格键，写成页上的值（开关 "1"/"0"，数字去掉多余的 0，列表拆成一排开关）。
fn values_of(f: &berth_theme::Form) -> Values {
    let mut v = Values::new();
    for (k, val) in form_values(f) {
        if HIDDEN.contains(&k.as_str()) {
            continue;
        }
        if let Some((_, opts)) = LISTS.iter().find(|(l, _)| *l == k) {
            let on: Vec<&str> = val
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                .unwrap_or_default();
            for o in opts.iter() {
                v.insert(
                    format!("{k}:{o}"),
                    if on.contains(o) { "1" } else { "0" }.into(),
                );
            }
            continue;
        }
        let text = match &val {
            toml::Value::String(s) => s.clone(),
            toml::Value::Boolean(b) => if *b { "1" } else { "0" }.into(),
            toml::Value::Float(x) => num(*x),
            toml::Value::Integer(n) => n.to_string(),
            other => other.to_string(),
        };
        v.insert(k, text);
    }
    v
}

/// 个人偏好（字号、终端的留白行高光标……）：换风格时不清（spec §5.7「配色、字号这类不属于风格的不动」）。
fn personal(k: &str) -> bool {
    style_key(k).is_some_and(|d| d == "shape.ui_font_size" || d.starts_with("terminal."))
}

/// 换风格时要清掉的键：属于风格、又不是个人偏好的。
fn clears(k: &str) -> bool {
    style_key(k).is_some() && !personal(k)
}

/// 页上一个键属于哪个风格键（`sidebar.rows:dir` → `sidebar.rows`）。
fn base_key(k: &str) -> &str {
    k.split_once(':').map_or(k, |(b, _)| b)
}

/// 页上的字 → 配置里的值（照玻璃里这个键的类型）。
/// 列表键：`order` 是现在的顺序（自己写的顺序留着，新开的排在后面）。
fn typed(key: &str, text: &str, values: &Values, order: &[String]) -> Option<toml::Value> {
    if let Some((_, opts)) = LISTS.iter().find(|(l, _)| *l == key) {
        let on = |o: &str| values.get(&format!("{key}:{o}")).is_some_and(|x| x == "1");
        let mut list: Vec<String> = order.iter().filter(|o| on(o)).cloned().collect();
        for o in opts.iter() {
            if on(o) && !list.iter().any(|x| x == o) {
                list.push(o.to_string());
            }
        }
        return Some(toml::Value::Array(
            list.into_iter().map(toml::Value::String).collect(),
        ));
    }
    let base = form_values(&berth_theme::form::glass());
    let (_, kind) = base.iter().find(|(k, _)| k == key)?;
    Some(match kind {
        toml::Value::Float(_) => toml::Value::Float(text.parse().ok()?),
        toml::Value::Integer(_) => toml::Value::Integer(text.parse().ok()?),
        toml::Value::Boolean(_) => toml::Value::Boolean(text == "1"),
        _ => toml::Value::String(text.to_string()),
    })
}

fn setting_of(v: &toml::Value) -> Setting {
    match v {
        toml::Value::Float(f) => Setting::Float(*f),
        toml::Value::Integer(n) => Setting::Int(*n),
        toml::Value::Boolean(b) => Setting::Bool(*b),
        toml::Value::Array(a) => Setting::List(
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect(),
        ),
        other => Setting::Str(
            other
                .as_str()
                .map_or_else(|| other.to_string(), str::to_string),
        ),
    }
}

/// 打开时的值：照配置推出来的外观。
pub fn initial(cfg: &AppearanceConfig, r: &berth_theme::Resolved) -> Values {
    let mut v = values_of(&r.form);
    v.insert("theme".into(), r.theme.name.clone());
    v.insert("style".into(), r.style.clone());
    v.insert(
        "icon_follows_theme".into(),
        if cfg.icon_follows_theme { "1" } else { "0" }.into(),
    );
    v
}

/// 色板：「系统」第一个，内置的按家族、导入的在后：(家族, 色块)。英文界面用英文名。
pub fn swatches(
    dir: Option<&std::path::Path>,
    system: Option<berth_theme::SystemLook>,
) -> Vec<(String, Swatch)> {
    let en = berth_i18n::lang() == berth_i18n::Lang::En;
    let swatch = |t: &berth_theme::ThemeFile| {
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
            layout: None,
        }
    };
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
        let family = match t.name.as_str() {
            n if n == berth_theme::SYSTEM_THEME.0 => "Berth 原创".to_string(),
            _ => t.family.clone().unwrap_or_else(|| "导入的".into()),
        };
        (family, swatch(&t))
    })
    .collect()
}

/// 风格卡片：每张用它推荐的配色画（底、强调、字）。
fn style_cards(dir: Option<&std::path::Path>) -> Vec<Swatch> {
    let en = berth_i18n::lang() == berth_i18n::Lang::En;
    berth_theme::style::list_styles(dir)
        .into_iter()
        .map(|(name, name_en, _)| {
            let paired = berth_theme::style::find_style(&name, dir)
                .and_then(|s| s.pairs_with)
                // 配的是「系统」（玻璃：跟着系统深浅色）：卡片用水滴的配色画，不退回暮色。
                .map(|p| match p == berth_theme::SYSTEM_THEME.0 {
                    true => berth_theme::LIQUID_THEME.to_string(),
                    false => p,
                })
                .and_then(|p| berth_theme::find_builtin(&p))
                .or_else(|| berth_theme::find_builtin(berth_theme::DEFAULT_THEME))
                .expect("default theme");
            // 卡片里的小窗口照这个风格画。
            let mut form = berth_theme::form::glass();
            if let Some(st) = berth_theme::style::find_style(&name, dir) {
                for (k, v) in &st.values {
                    let _ = berth_theme::resolve::apply_key(&mut form, k, v);
                }
            }
            use berth_theme::form::{Background, BlocksStyle, RowStyle, Separators, TabsShape};
            let layout = berth_shell::form::MiniLayout {
                radius: form.radius.round().clamp(0.0, 20.0) as u8,
                pill_tabs: form.tabs_shape == TabsShape::Pill,
                rules: form.separators == Separators::Rule,
                stripes: form.row_style == RowStyle::Stripe,
                card_blocks: form.blocks_style == BlocksStyle::Card,
                wash: form.background == Background::Wash,
            };
            Swatch {
                layout: Some(layout),
                label: match (name_en, en) {
                    (Some(e), true) => e,
                    _ => name.clone(),
                },
                value: name,
                bg: paired.seeds.background.u32(),
                accent: paired.seeds.accent.u32(),
                fg: paired.seeds.text.u32(),
            }
        })
        .collect()
}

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
    /// 现在这个风格自己的值（和它不同的项旁边出「↺」）。
    pub style_values: Values,
    pub swatches: Vec<(String, Swatch)>,
    /// 显示的值不是用户刚选的那些时（换了风格、导入）加一：外壳清掉表单里选过的，按新的值重画。
    pub id: u64,
    pub status: Option<String>,
    /// 刚换了风格：(原来的风格, 清掉的那些覆盖)；页上出「撤销」。
    pub undo: Option<(String, Vec<(String, toml::Value)>)>,
    /// 撤销时要写回去的覆盖。
    pub restore: Vec<(String, toml::Value)>,
    /// 风格卡片（打开时读一次，导入后重读）。
    styles: Vec<Swatch>,
    /// 列表键现在的顺序（开关改了也照这个顺序写）。
    lists: BTreeMap<String, Vec<String>>,
    dir: Option<std::path::PathBuf>,
}

impl Page {
    pub fn open(
        config: AppearanceConfig,
        dir: Option<std::path::PathBuf>,
        swatches: Vec<(String, Swatch)>,
    ) -> Page {
        let mut p = Page {
            config,
            touched: Values::new(),
            values: Values::new(),
            style_values: Values::new(),
            swatches,
            id: 1,
            status: None,
            undo: None,
            restore: Vec::new(),
            styles: style_cards(dir.as_deref()),
            lists: BTreeMap::new(),
            dir,
        };
        p.recompute();
        p
    }

    fn resolve(&self, cfg: &AppearanceConfig) -> berth_theme::Resolved {
        berth_theme::resolve(cfg, self.dir.as_deref(), Os::current()).0
    }

    /// 照草稿重算页上的值与风格自己的值。
    fn recompute(&mut self) {
        let cfg = self.draft();
        let r = self.resolve(&cfg);
        self.lists = BTreeMap::from([
            ("sidebar.rows".to_string(), r.form.sidebar_rows.clone()),
            ("composer.chips".to_string(), r.form.composer_chips.clone()),
            ("composer.tools".to_string(), r.form.composer_tools.clone()),
            (
                "rail.panels".to_string(),
                r.form
                    .rail_panels
                    .iter()
                    .map(|p| p.key().to_string())
                    .collect(),
            ),
        ]);
        self.values = initial(&cfg, &r);
        let bare = AppearanceConfig {
            overrides: Vec::new(),
            ..cfg
        };
        self.style_values = values_of(&self.resolve(&bare).form);
    }

    /// 页上的改动（外壳交来的全部值）：记下变了的键，按新的草稿重算显示的值。
    pub fn change(&mut self, sent: &Values, _dir: Option<&std::path::Path>) {
        for (k, v) in sent {
            // 存为风格的名字之类：不是外观的值。
            if !self.values.contains_key(k) || self.values.get(k) == Some(v) {
                continue;
            }
            if k == "style" {
                self.clear_overrides();
                // 「连配色一起存」的风格：配色也跟着换（和点「用推荐配色」一样）。
                if let Some(t) =
                    berth_theme::style::find_style(v, self.dir.as_deref()).and_then(|s| s.theme)
                {
                    self.touched.insert("theme".into(), t);
                }
            }
            self.touched.insert(k.clone(), v.clone());
        }
        let before = sent.clone();
        // 先换成刚交来的值（列表开关从这里拼），再按草稿重算。
        self.values = sent.clone();
        self.recompute();
        if self.values != before {
            self.id += 1;
        }
    }

    /// 换风格（或「全部恢复」）：清掉单独改过的布局键（配置里的、页上刚改的），记下来好撤销。
    fn clear_overrides(&mut self) {
        {
            {
                let mut cleared: Vec<(String, toml::Value)> = self
                    .config
                    .overrides
                    .iter()
                    .filter(|(o, _)| clears(o))
                    .cloned()
                    .collect();
                for (tk, tv) in self.touched.iter() {
                    let b = base_key(tk);
                    if clears(b)
                        && !cleared.iter().any(|(c, _)| c == b)
                        && let Some(val) = typed(b, tv, &self.values, self.order(b))
                    {
                        cleared.push((b.to_string(), val));
                    }
                }
                let old = self.values.get("style").cloned().unwrap_or_default();
                self.touched.retain(|tk, _| !clears(base_key(tk)));
                self.restore.clear();
                self.undo = (!cleared.is_empty()).then_some((old, cleared));
            }
        }
    }

    /// 「全部恢复为风格的值」：和换成同一个风格一样（也能撤销）。
    pub fn reset_all(&mut self) {
        let current = self.values.get("style").cloned().unwrap_or_default();
        self.clear_overrides();
        self.touched.insert("style".into(), current);
        self.recompute();
        self.id += 1;
    }

    /// 选中一个主题（导入之后、用推荐配色）。
    pub fn select_theme(&mut self, name: &str) {
        let mut sent = self.values.clone();
        sent.insert("theme".into(), name.into());
        self.change(&sent, None);
        self.id += 1;
    }

    /// 选中一个风格（导入之后）。
    pub fn select_style(&mut self, name: &str) {
        let mut sent = self.values.clone();
        sent.insert("style".into(), name.into());
        self.change(&sent, None);
        self.id += 1;
    }

    /// 「用推荐配色」：换成这个风格推荐的配色。
    pub fn use_paired(&mut self) {
        let cfg = self.draft();
        if let Some(p) = self.resolve(&cfg).pairs_with {
            self.select_theme(&p);
        }
    }

    /// 「撤销」：回到原来的风格，清掉的覆盖写回去。
    pub fn undo_style(&mut self) {
        let Some((old, cleared)) = self.undo.take() else {
            return;
        };
        self.touched.insert("style".into(), old);
        self.restore = cleared;
        self.recompute();
        self.id += 1;
    }

    /// 「↺」：这一项回到风格的值。
    pub fn reset(&mut self, key: &str) {
        let keys: Vec<String> = self
            .style_values
            .keys()
            .filter(|k| base_key(k) == key)
            .cloned()
            .collect();
        for k in keys {
            self.touched
                .insert(k.clone(), self.style_values[&k].clone());
        }
        let mut sent = self.values.clone();
        for (k, v) in &self.touched {
            sent.insert(k.clone(), v.clone());
        }
        self.values = sent;
        self.recompute();
        self.id += 1;
    }

    /// 页上动过的风格键（列表只算一次），按名字排。
    fn touched_style_keys(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = self
            .touched
            .keys()
            .filter_map(|k| style_key(base_key(k)))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// 预览用的外观：配置里的，盖上动过的键。
    pub fn draft(&self) -> AppearanceConfig {
        let mut cfg = self.config.clone();
        if let Some(t) = self.touched.get("theme") {
            cfg.theme = Some(t.clone());
        }
        if let Some(i) = self.touched.get("icon_follows_theme") {
            cfg.icon_follows_theme = i == "1";
        }
        if let Some(s) = self.touched.get("style") {
            cfg.style = Some(s.clone());
            cfg.form = None;
            cfg.overrides.retain(|(o, _)| !clears(o));
        }
        for (k, v) in &self.restore {
            cfg.overrides.retain(|(o, _)| style_key(o) != style_key(k));
            cfg.overrides.push((k.clone(), v.clone()));
        }
        for key in self.touched_style_keys() {
            let text = self.touched.get(key).cloned().unwrap_or_default();
            if let Some(v) = typed(key, &text, &self.values, self.order(key)) {
                cfg.overrides.retain(|(o, _)| style_key(o) != Some(key));
                cfg.overrides.push((key.to_string(), v));
            }
        }
        cfg
    }

    /// 要写进配置的：只有动过的键。换了风格：配置里盖着风格的键删掉（旧的 `form` 也删）。
    /// 跟着主题换图标时另写 `[app] icon`。
    pub fn edits(
        &self,
        icon_of: impl Fn(&str) -> Option<String>,
    ) -> Vec<(&'static str, String, Setting)> {
        let mut out = Vec::new();
        let t = |k: &str| self.touched.get(k);
        for key in ["theme", "style"] {
            if let Some(v) = t(key) {
                out.push(("appearance", key.to_string(), Setting::Str(v.clone())));
            }
        }
        if t("style").is_some() && self.config.form.is_some() {
            out.push(("appearance", "form".to_string(), Setting::Remove));
        }
        if let Some(v) = t("icon_follows_theme") {
            out.push((
                "appearance",
                "icon_follows_theme".to_string(),
                Setting::Bool(v == "1"),
            ));
        }
        let mine = self.touched_style_keys();
        let restored: Vec<&str> = self
            .restore
            .iter()
            .filter_map(|(k, _)| style_key(k))
            .collect();
        if t("style").is_some() {
            for (o, _) in &self.config.overrides {
                if let Some(k) = style_key(o)
                    && clears(o)
                    && !mine.contains(&k)
                    && !restored.contains(&k)
                {
                    out.push(("appearance", o.clone(), Setting::Remove));
                }
            }
        }
        for (k, v) in &self.restore {
            out.push(("appearance", k.clone(), setting_of(v)));
        }
        for key in mine {
            let text = self.touched.get(key).cloned().unwrap_or_default();
            let Some(v) = typed(key, &text, &self.values, self.order(key)) else {
                continue;
            };
            out.push(("appearance", key.to_string(), setting_of(&v)));
            // 旧名字写的同一项（`radius`、`sidebar_rows`……）：删掉，免得两处打架。
            for (o, _) in &self.config.overrides {
                if o != key && style_key(o) == Some(key) {
                    out.push(("appearance", o.clone(), Setting::Remove));
                }
            }
        }
        if t("theme").is_some()
            && self
                .values
                .get("icon_follows_theme")
                .is_some_and(|v| v == "1")
            && let Some(icon) = icon_of(&self.values["theme"])
        {
            out.push(("app", "icon".to_string(), Setting::Str(icon)));
        }
        out
    }

    /// 「存为我的风格」 / 「导出」的文件内容：现在的布局与造型（不套平台调整），`with_theme` 时连配色。
    pub fn style_file(&self, name: &str, with_theme: bool) -> String {
        let cfg = self.draft();
        let wanted = cfg
            .style
            .clone()
            .or(cfg.form.clone())
            .unwrap_or_else(|| berth_theme::style::DEFAULT_STYLE.into());
        let mut f = berth_theme::form::glass();
        if let Some(s) = berth_theme::style::find_style(&wanted, self.dir.as_deref()) {
            for (k, v) in &s.values {
                let _ = berth_theme::resolve::apply_key(&mut f, k, v);
            }
        }
        for (k, v) in &cfg.overrides {
            let _ = berth_theme::resolve::apply_key(&mut f, k, v);
        }
        let theme = with_theme.then(|| self.values["theme"].clone());
        berth_theme::style::style_text(name, None, &f, theme.as_deref())
    }

    /// 风格卡片（外观页用）。
    pub fn styles(&self) -> Vec<Swatch> {
        self.styles.clone()
    }

    /// 导入了风格之后重读风格卡片。
    pub fn refresh_styles(&mut self) {
        self.styles = style_cards(self.dir.as_deref());
    }

    /// 一个列表键现在的顺序（打开页、上次重算时的外观）。
    fn order(&self, key: &str) -> &[String] {
        self.lists.get(key).map_or(&[], Vec::as_slice)
    }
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

/// 数值参数的滑块：范围照 `berth_theme::form::RANGES`（旧名、新名都认）。
fn slider(key: &str, label: &str, step: f64, values: &Values) -> Item {
    let flat = berth_theme::resolve::style_key(key)
        .and_then(|d| {
            berth_theme::form::RANGES
                .iter()
                .find(|(k, _, _)| style_key(k) == Some(d))
        })
        .map(|(_, lo, hi)| (f64::from(*lo), f64::from(*hi)));
    let (min, max) = flat.unwrap_or((0.0, 1.0));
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

/// 外观页的表单。`page.id` 换了，外壳就清掉上一个表单里选的（换风格时用）。
pub fn form(page: &Page, os: Os) -> Form {
    let values = &page.values;
    let mut items: Vec<Item> = Vec::new();
    // 和风格不同的项：后面跟一个「↺」。
    let changed = |key: &str| {
        page.values
            .iter()
            .filter(|(k, _)| base_key(k) == key)
            .any(|(k, v)| page.style_values.get(k).is_some_and(|s| s != v))
    };
    let reset = |key: &str, label: &str| Item::Pick {
        label: tr!("↺ {what} 回到风格的值", what = label).to_string(),
        action: format!("{RESET}{key}"),
        current: false,
    };
    // —— 风格 ——
    items.push(Item::Muted(tr!("风格").into()));
    items.push(Item::Swatches {
        key: "style".into(),
        options: page.styles(),
        selected: values.get("style").cloned().unwrap_or_default(),
        import: tr!("＋ 导入…").into(),
    });
    items.push(Item::Pick {
        label: tr!("用这个风格推荐的配色").into(),
        action: USE_PAIRED.into(),
        current: false,
    });
    if let Some((old, _)) = &page.undo {
        items.push(Item::Text(
            tr!(
                "已恢复为「{style}」的值",
                style = values.get("style").cloned().unwrap_or_default()
            )
            .to_string(),
        ));
        items.push(Item::Pick {
            label: tr!("撤销（回到「{old}」和改过的项）", old = old).to_string(),
            action: UNDO.into(),
            current: false,
        });
    }
    // —— 配色：按家族分组；「导入…」在最后一组 ——
    let groups: Vec<(&str, Vec<Swatch>)> = berth_theme::resolve::families()
        .into_iter()
        .map(|family| {
            let options = page
                .swatches
                .iter()
                .filter(|(f, _)| f == family)
                .map(|(_, s)| s.clone())
                .collect::<Vec<_>>();
            (family, options)
        })
        .filter(|(_, o)| !o.is_empty())
        .collect();
    let last = groups.len().saturating_sub(1);
    for (i, (family, options)) in groups.into_iter().enumerate() {
        items.push(Item::Muted(match family {
            "Berth 原创" => tr!("配色 · Berth 原创").to_string(),
            "Berth 风格" => tr!("配色 · 风格配色").to_string(),
            "中国风" => tr!("配色 · 中国风").to_string(),
            "经典" => tr!("配色 · 经典").to_string(),
            _ => tr!("配色 · 导入的").to_string(),
        }));
        items.push(Item::Swatches {
            key: "theme".into(),
            options,
            selected: values.get("theme").cloned().unwrap_or_default(),
            import: match i == last {
                true => tr!("＋ 导入…").into(),
                false => String::new(),
            },
        });
    }
    items.push(toggle(
        "icon_follows_theme",
        tr!("程序坞图标跟着主题换"),
        values,
    ));

    // —— 自定义 ——
    let group = |title: &str, list: Vec<(Option<(&str, &str)>, Item)>, items: &mut Vec<Item>| {
        items.push(Item::Muted(title.to_string()));
        for (key, item) in list {
            items.push(item);
            if let Some((k, label)) = key
                && changed(k)
            {
                items.push(reset(k, label));
            }
        }
    };
    let text_item = |s: &str| (None, Item::Text(s.to_string()));
    let mut window = vec![
        text_item(tr!("标题栏（重启 Berth 后生效）")),
        (
            Some(("window.title_bar", tr!("标题栏"))),
            chips(
                "window.title_bar",
                &[
                    ("system", tr!("系统")),
                    ("unified", tr!("融合")),
                    ("compact", tr!("紧凑")),
                ],
                values,
            ),
        ),
        text_item(tr!("面板（重启 Berth 后生效）")),
        (
            Some(("window.panels", tr!("面板"))),
            chips(
                "window.panels",
                &[("flat", tr!("铺满")), ("floating", tr!("浮起"))],
                values,
            ),
        ),
        (
            Some(("window.material", tr!("毛玻璃"))),
            toggle(
                "window.material",
                tr!("毛玻璃（侧栏透出桌面，按配色染色）"),
                values,
            ),
        ),
        text_item(tr!("背景")),
        (
            Some(("window.background", tr!("背景"))),
            chips(
                "window.background",
                &[
                    ("theme", tr!("跟配色")),
                    ("solid", tr!("纯色")),
                    ("gradient", tr!("渐变")),
                    ("wash", tr!("水墨晕染")),
                    ("image", tr!("图片")),
                ],
                values,
            ),
        ),
        (
            Some(("window.wash_strength", tr!("晕染浓淡"))),
            slider("window.wash_strength", tr!("晕染浓淡"), 0.05, values),
        ),
        (
            Some(("window.image", tr!("背景图片"))),
            Item::Input {
                key: "window.image".into(),
                label: tr!("背景图片的路径").into(),
                initial: values.get("window.image").cloned().unwrap_or_default(),
            },
        ),
        (
            Some(("window.image_opacity", tr!("背景图片不透明度"))),
            slider(
                "window.image_opacity",
                tr!("背景图片不透明度"),
                0.05,
                values,
            ),
        ),
        (
            Some(("window.blur", tr!("背景图片模糊"))),
            slider("window.blur", tr!("背景图片模糊"), 1.0, values),
        ),
        (
            Some(("window.surface_opacity", tr!("面板不透明度"))),
            slider(
                "window.surface_opacity",
                tr!("面板不透明度（透出背景）"),
                0.02,
                values,
            ),
        ),
        (
            Some(("window.gap", tr!("面板间距"))),
            slider("window.gap", tr!("面板间距"), 1.0, values),
        ),
    ];
    // 窗口半透明只在支持的平台上列出来（别的平台写了也照 1.0 用）。
    if os.supports_window_opacity() {
        window.push((
            Some(("window.opacity", tr!("窗口不透明度"))),
            slider(
                "window.opacity",
                tr!("窗口不透明度（新开的窗口生效）"),
                0.05,
                values,
            ),
        ));
    }
    group(tr!("窗口与背景"), window, &mut items);
    group(
        tr!("造型"),
        vec![
            (
                Some(("shape.radius", tr!("圆角"))),
                slider("shape.radius", tr!("圆角"), 1.0, values),
            ),
            text_item(tr!("密度")),
            (
                Some(("shape.density", tr!("密度"))),
                chips(
                    "shape.density",
                    &[
                        ("compact", tr!("紧凑")),
                        ("standard", tr!("标准")),
                        ("comfortable", tr!("宽松")),
                    ],
                    values,
                ),
            ),
            text_item(tr!("阴影")),
            (
                Some(("shape.shadow", tr!("阴影"))),
                chips(
                    "shape.shadow",
                    &[
                        ("none", tr!("无")),
                        ("small", tr!("小")),
                        ("medium", tr!("中")),
                        ("large", tr!("大")),
                    ],
                    values,
                ),
            ),
            (
                Some(("shape.border", tr!("细线粗细"))),
                slider("shape.border", tr!("细线粗细"), 0.5, values),
            ),
            text_item(tr!("分隔线")),
            (
                Some(("shape.separators", tr!("分隔线"))),
                chips(
                    "shape.separators",
                    &[
                        ("hairline", tr!("细线")),
                        ("rule", tr!("粗线")),
                        ("none", tr!("不画")),
                    ],
                    values,
                ),
            ),
            (
                Some(("shape.ui_font", tr!("界面字体"))),
                Item::Input {
                    key: "shape.ui_font".into(),
                    label: tr!("界面字体（空着 = 系统的）").into(),
                    initial: values.get("shape.ui_font").cloned().unwrap_or_default(),
                },
            ),
            text_item(tr!("标题字体")),
            (
                Some(("shape.heading_font", tr!("标题字体"))),
                chips(
                    "shape.heading_font",
                    &[
                        ("", tr!("同界面")),
                        ("display", tr!("个性（Caprasimo）")),
                        ("serif-cjk", tr!("宋体")),
                    ],
                    values,
                ),
            ),
            (
                Some(("shape.ui_font_size", tr!("界面字号"))),
                slider("shape.ui_font_size", tr!("界面字号"), 1.0, values),
            ),
            (
                Some(("shape.motion", tr!("动效"))),
                toggle("shape.motion", tr!("动效（状态点呼吸、转圈）"), values),
            ),
            (
                Some(("shape.seal", tr!("印章"))),
                toggle("shape.seal", tr!("侧栏底部的「泊」印章"), values),
            ),
            (
                Some(("shape.controls", tr!("控件尺寸"))),
                chips(
                    "shape.controls",
                    &[
                        ("native", tr!("照系统")),
                        ("tight", tr!("紧凑")),
                        ("compact", tr!("最紧")),
                    ],
                    values,
                ),
            ),
            (
                Some(("shape.pills", tr!("胶囊形"))),
                toggle("shape.pills", tr!("按钮、输入框、行都是胶囊形"), values),
            ),
            (
                Some(("shape.depth", tr!("层次"))),
                chips(
                    "shape.depth",
                    &[("flat", tr!("平")), ("paper", tr!("纸片叠层"))],
                    values,
                ),
            ),
            (
                Some(("shape.decor", tr!("装饰"))),
                chips(
                    "shape.decor",
                    &[("none", tr!("无")), ("chuanghua", tr!("窗花"))],
                    values,
                ),
            ),
            (
                Some(("shape.gradient_buttons", tr!("渐变主按钮"))),
                toggle(
                    "shape.gradient_buttons",
                    tr!("主按钮用两种强调色的渐变"),
                    values,
                ),
            ),
            (
                Some(("dialog.look", tr!("弹窗材质"))),
                chips(
                    "dialog.look",
                    &[("solid", tr!("实色")), ("glass", tr!("玻璃"))],
                    values,
                ),
            ),
            (
                Some(("dialog.motion", tr!("弹窗动画"))),
                chips(
                    "dialog.motion",
                    &[("pop", tr!("轻弹")), ("drop", tr!("水滴"))],
                    values,
                ),
            ),
        ],
        &mut items,
    );
    group(
        tr!("标签"),
        vec![
            (
                Some(("tabs.place", tr!("标签位置"))),
                chips(
                    "tabs.place",
                    &[
                        ("title", tr!("标题栏里")),
                        ("bar", tr!("独立一条")),
                        ("sidebar", tr!("侧栏里")),
                        ("hidden", tr!("不显示")),
                    ],
                    values,
                ),
            ),
            (
                Some(("tabs.show", tr!("什么时候显示"))),
                chips(
                    "tabs.show",
                    &[
                        ("always", tr!("总是显示")),
                        ("multiple", tr!("两个以上才显示")),
                    ],
                    values,
                ),
            ),
            (
                Some(("tabs.shape", tr!("标签样子"))),
                chips(
                    "tabs.shape",
                    &[
                        ("flush", tr!("平贴")),
                        ("pill", tr!("胶囊")),
                        ("underline", tr!("下划线")),
                    ],
                    values,
                ),
            ),
            (
                Some(("tabs.accent_edge", tr!("强调条"))),
                chips(
                    "tabs.accent_edge",
                    &[("top", tr!("强调条在上")), ("bottom", tr!("强调条在下"))],
                    values,
                ),
            ),
        ],
        &mut items,
    );
    let mut sidebar = vec![
        text_item(tr!("侧栏位置（重启 Berth 后生效）")),
        (
            Some(("sidebar.side", tr!("侧栏位置"))),
            chips(
                "sidebar.side",
                &[("left", tr!("左")), ("right", tr!("右"))],
                values,
            ),
        ),
        (
            Some(("sidebar.width", tr!("侧栏宽度"))),
            slider("sidebar.width", tr!("侧栏宽度"), 10.0, values),
        ),
        text_item(tr!("任务行")),
        (
            Some(("sidebar.row_style", tr!("任务行"))),
            chips(
                "sidebar.row_style",
                &[
                    ("stripe", tr!("彩条")),
                    ("filled", tr!("填色")),
                    ("plain", tr!("无")),
                    ("pill", tr!("胶囊")),
                ],
                values,
            ),
        ),
        (
            Some(("sidebar.row_lines", tr!("每行最多几行"))),
            slider("sidebar.row_lines", tr!("每行最多几行"), 1.0, values),
        ),
        text_item(tr!("每行显示")),
    ];
    for (opt, label) in [
        ("agent", tr!("agent 状态")),
        ("latest", tr!("agent 最新的一句话")),
        ("dir", tr!("目录")),
        ("branch", tr!("分支")),
        ("port", tr!("端口")),
    ] {
        sidebar.push((None, toggle(&format!("sidebar.rows:{opt}"), label, values)));
    }
    if changed("sidebar.rows") {
        sidebar.push((None, reset("sidebar.rows", tr!("每行显示"))));
    }
    group(tr!("侧栏"), sidebar, &mut items);
    let mut rail = vec![
        (
            Some(("rail.enabled", tr!("右栏"))),
            toggle(
                "rail.enabled",
                tr!("右栏（改动、文件、端口、会话）"),
                values,
            ),
        ),
        (
            Some(("rail.icons", tr!("右栏图标"))),
            chips(
                "rail.icons",
                &[
                    ("title", tr!("图标在标题栏")),
                    ("edge", tr!("图标在右栏里")),
                ],
                values,
            ),
        ),
        (
            Some(("rail.width", tr!("右栏宽度"))),
            slider("rail.width", tr!("右栏宽度"), 10.0, values),
        ),
    ];
    for (opt, label) in [
        ("changes", tr!("改动")),
        ("files", tr!("文件")),
        ("ports", tr!("端口")),
        ("sessions", tr!("会话")),
    ] {
        rail.push((None, toggle(&format!("rail.panels:{opt}"), label, values)));
    }
    group(tr!("右栏"), rail, &mut items);
    let mut composer = vec![
        (
            Some(("composer.style", tr!("输入框样式"))),
            chips(
                "composer.style",
                &[
                    ("warp", tr!("贴边一条线")),
                    ("card", tr!("浮起卡片")),
                    ("outline", tr!("描边")),
                    ("shadow", tr!("投影")),
                    ("bare", tr!("无框")),
                ],
                values,
            ),
        ),
        (
            Some(("composer.size", tr!("输入框大小"))),
            chips(
                "composer.size",
                &[
                    ("compact", tr!("紧凑")),
                    ("regular", tr!("标准")),
                    ("large", tr!("宽松")),
                ],
                values,
            ),
        ),
        (
            Some(("composer.hints", tr!("按键提示"))),
            toggle("composer.hints", tr!("底下写按键提示"), values),
        ),
    ];
    for (opt, label) in [
        ("dir", tr!("目录")),
        ("branch", tr!("分支")),
        ("changes", tr!("改动数")),
    ]
    .into_iter()
    .filter(|(o, _)| berth_theme::form::COMPOSER_CHIPS.contains(o))
    {
        composer.push((
            None,
            toggle(&format!("composer.chips:{opt}"), label, values),
        ));
    }
    // 底部工具栏放哪几样（第一样带小标题）。
    for (i, (opt, label)) in [
        ("mode", tr!("终端 / Agent 切换")),
        ("file", tr!("@ 文件")),
        ("commands", tr!("/ 命令")),
        ("send", tr!("执行按钮")),
    ]
    .into_iter()
    .enumerate()
    {
        composer.push((
            (i == 0).then(|| ("composer.tools", tr!("底部工具栏"))),
            toggle(&format!("composer.tools:{opt}"), label, values),
        ));
    }
    group(tr!("输入框"), composer, &mut items);
    group(
        tr!("命令块"),
        vec![
            (
                Some(("blocks.style", tr!("命令块样子"))),
                chips(
                    "blocks.style",
                    &[
                        ("edge", tr!("边条")),
                        ("card", tr!("卡片")),
                        ("line", tr!("只有分隔线")),
                    ],
                    values,
                ),
            ),
            (
                Some(("blocks.meta", tr!("用时"))),
                chips(
                    "blocks.meta",
                    &[
                        ("hover", tr!("悬停时写用时")),
                        ("always", tr!("总是写用时")),
                    ],
                    values,
                ),
            ),
            (
                Some(("blocks.agent_mark", tr!("agent 记号"))),
                toggle("blocks.agent_mark", tr!("agent 写的命令带 ✦"), values),
            ),
        ],
        &mut items,
    );
    group(
        tr!("终端"),
        vec![
            (
                Some(("terminal.padding", tr!("终端留白"))),
                slider("terminal.padding", tr!("终端留白"), 1.0, values),
            ),
            (
                Some(("terminal.line_height", tr!("终端行高"))),
                slider("terminal.line_height", tr!("终端行高"), 0.05, values),
            ),
            (
                Some(("terminal.inactive_dim", tr!("没选中的栏变暗"))),
                slider("terminal.inactive_dim", tr!("没选中的栏变暗"), 0.05, values),
            ),
            text_item(tr!("光标")),
            (
                Some(("terminal.cursor", tr!("光标"))),
                chips(
                    "terminal.cursor",
                    &[
                        ("block", tr!("方块")),
                        ("bar", tr!("竖线")),
                        ("underline", tr!("下划线")),
                    ],
                    values,
                ),
            ),
            (
                Some(("terminal.cursor_blink", tr!("光标闪烁"))),
                toggle("terminal.cursor_blink", tr!("光标闪烁"), values),
            ),
        ],
        &mut items,
    );
    // —— 存为 / 导出 / 恢复 ——
    items.push(Item::Muted(tr!("我的风格").into()));
    items.push(Item::Input {
        key: STYLE_NAME.into(),
        label: tr!("名字").into(),
        initial: String::new(),
    });
    items.push(Item::Toggle {
        key: WITH_THEME.into(),
        label: tr!("连配色一起存").into(),
        on: false,
    });
    items.push(Item::Pick {
        label: tr!("存为我的风格").into(),
        action: SAVE_STYLE.into(),
        current: false,
    });
    items.push(Item::Pick {
        label: tr!("导出成文件…").into(),
        action: EXPORT_STYLE.into(),
        current: false,
    });
    items.push(Item::Pick {
        label: tr!("全部恢复为风格的值").into(),
        action: format!("{RESET}*"),
        current: false,
    });
    Form {
        id: format!("appearance-{}", page.id),
        title: tr!("外观").into(),
        items,
        status: page.status.clone().map(|s| (s, true)),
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

    /// 玻璃配的是「系统」：卡片用水滴的配色画，不是退回的暮色。
    #[test]
    fn glass_card_is_not_dusk() {
        let cards = style_cards(None);
        let glass = cards
            .iter()
            .find(|c| c.value == "玻璃")
            .expect("glass card");
        let liquid = berth_theme::find_builtin(berth_theme::LIQUID_THEME).unwrap();
        let dusk = berth_theme::find_builtin(berth_theme::DEFAULT_THEME).unwrap();
        assert_eq!(glass.bg, liquid.seeds.background.u32());
        assert_ne!(glass.bg, dusk.seeds.background.u32());
    }

    fn page(cfg: AppearanceConfig) -> Page {
        Page::open(cfg, None, swatches(None, None))
    }

    fn pick(p: &mut Page, k: &str, v: &str) {
        let mut sent = p.values.clone();
        sent.insert(k.into(), v.into());
        p.change(&sent, None);
    }

    fn resolved(cfg: &AppearanceConfig) -> berth_theme::Resolved {
        berth_theme::resolve(cfg, None, Os::MacOs).0
    }

    fn e(k: &str, s: Setting) -> (&'static str, String, Setting) {
        ("appearance", k.to_string(), s)
    }

    #[test]
    fn previewing_a_theme_matches_saving_it() {
        let mut p = page(AppearanceConfig::default());
        assert_eq!(p.values["style"], "水滴");
        pick(&mut p, "theme", "晚霞");
        // 晚霞默认配浮起：预览里就是浮起。
        let preview = resolved(&p.draft());
        assert_eq!(preview.form.panels, berth_theme::form::Panels::Floating);
        assert_eq!(
            p.edits(|_| None),
            vec![e("theme", Setting::Str("晚霞".into()))]
        );
        let saved = AppearanceConfig {
            theme: Some("晚霞".into()),
            ..Default::default()
        };
        assert_eq!(resolved(&saved), preview);
    }

    #[test]
    fn only_touched_keys_are_written() {
        let mut p = page(AppearanceConfig::default());
        assert_eq!(p.edits(|_| None), Vec::new());
        pick(&mut p, "shape.radius", "4");
        pick(&mut p, "sidebar.rows:dir", "0");
        assert_eq!(
            p.edits(|_| None),
            vec![
                e("shape.radius", Setting::Float(4.0)),
                e(
                    "sidebar.rows",
                    Setting::List(
                        ["branch", "latest", "agent", "port"]
                            .map(String::from)
                            .to_vec()
                    )
                ),
            ]
        );
    }

    /// 换风格清掉改过的项（数组键也算），撤销原样写回去；配色不动（界面重做 Review Focus 4）。
    #[test]
    fn undo_restores_cleared_overrides() {
        let cfg = AppearanceConfig {
            theme: Some("墨".into()),
            overrides: vec![
                ("shape.radius".into(), toml::Value::Integer(12)),
                (
                    "sidebar_rows".into(),
                    toml::Value::Array(vec!["dir".into()]),
                ),
                ("cursor_style".into(), toml::Value::String("block".into())),
            ],
            ..Default::default()
        };
        let mut p = page(cfg.clone());
        pick(&mut p, "style", "锐利");
        let r = resolved(&p.draft());
        assert_eq!(r.form.radius, 0.0);
        assert_eq!(r.theme.name, "墨");
        let edits = p.edits(|_| None);
        assert!(edits.contains(&e("style", Setting::Str("锐利".into()))));
        assert!(edits.contains(&e("shape.radius", Setting::Remove)));
        assert!(edits.contains(&e("sidebar_rows", Setting::Remove)));
        assert!(p.undo.is_some());
        p.undo_style();
        let back = resolved(&p.draft());
        assert_eq!(back.form.radius, 12.0);
        assert_eq!(back.form.sidebar_rows, ["dir"]);
        assert_eq!(
            back.form.cursor_style,
            berth_theme::form::CursorStyle::Block
        );
        assert_eq!(back.style, "水滴");
    }

    /// 换风格不动字号、终端这些个人偏好（spec §5.7）。
    #[test]
    fn switching_style_keeps_personal_preferences() {
        let cfg = AppearanceConfig {
            overrides: vec![
                ("ui_font_size".into(), toml::Value::Integer(15)),
                ("cursor_style".into(), toml::Value::String("block".into())),
                ("terminal.padding".into(), toml::Value::Integer(4)),
                ("shape.radius".into(), toml::Value::Integer(12)),
            ],
            ..Default::default()
        };
        let mut p = page(cfg);
        pick(&mut p, "style", "锐利");
        let r = resolved(&p.draft());
        assert_eq!(r.form.ui_font_size, 15.0);
        assert_eq!(r.form.cursor_style, berth_theme::form::CursorStyle::Block);
        assert_eq!(r.form.terminal_padding, 4.0);
        assert_eq!(r.form.radius, 0.0);
        let edits = p.edits(|_| None);
        assert!(
            !edits
                .iter()
                .any(|(_, k, s)| k == "ui_font_size" && *s == Setting::Remove)
        );
    }

    /// 连配色一起存的风格：选它时配色也跟着换（即使配置里已经写了 theme）。
    #[test]
    fn a_style_with_colours_brings_them_back() {
        let dir = std::env::temp_dir().join(format!("berth-ap-style-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("styles")).unwrap();
        std::fs::write(
            dir.join("styles/m.toml"),
            "name = \"带色\"\ntheme = \"墨\"\n[shape]\nradius = 3\n",
        )
        .unwrap();
        let cfg = AppearanceConfig {
            theme: Some("港湾".into()),
            ..Default::default()
        };
        let mut p = Page::open(cfg, Some(dir.join("themes")), swatches(None, None));
        pick(&mut p, "style", "带色");
        let r = berth_theme::resolve(&p.draft(), Some(&dir.join("themes")), Os::MacOs).0;
        assert_eq!(r.theme.name, "墨");
        assert_eq!(r.form.radius, 3.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 列表开关不打乱自己写的顺序：关掉一项、再开一项，原来的顺序留着，新开的排在后面。
    #[test]
    fn toggles_keep_a_hand_written_order() {
        let cfg = AppearanceConfig {
            overrides: vec![(
                "sidebar.rows".into(),
                toml::Value::Array(vec!["port".into(), "dir".into(), "agent".into()]),
            )],
            ..Default::default()
        };
        let mut p = page(cfg);
        pick(&mut p, "sidebar.rows:dir", "0");
        pick(&mut p, "sidebar.rows:branch", "1");
        assert_eq!(
            resolved(&p.draft()).form.sidebar_rows,
            ["port", "agent", "branch"]
        );
    }

    #[test]
    fn page_groups_themes_by_family() {
        let p = page(AppearanceConfig::default());
        let f = form(&p, Os::MacOs);
        let heads: Vec<String> = f
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Muted(s) if s.starts_with("配色") => Some(s.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            heads,
            [
                "配色 · Berth 原创",
                "配色 · 风格配色",
                "配色 · 中国风",
                "配色 · 经典"
            ]
        );
    }

    #[test]
    fn reset_marks_only_changed_keys() {
        let mut p = page(AppearanceConfig::default());
        pick(&mut p, "shape.radius", "14");
        let f = form(&p, Os::MacOs);
        let resets: Vec<&str> = f
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Pick { action, .. } => action.strip_prefix(RESET),
                _ => None,
            })
            .collect();
        assert_eq!(resets, ["shape.radius", "*"]);
        p.reset("shape.radius");
        assert_eq!(resolved(&p.draft()).form.radius, 8.0);
    }

    #[test]
    fn save_style_with_theme_writes_theme_key() {
        let mut p = page(AppearanceConfig::default());
        pick(&mut p, "shape.radius", "14");
        let s = berth_theme::style::parse_style(&p.style_file("我的", true)).unwrap();
        assert_eq!(s.theme.as_deref(), Some(p.values["theme"].as_str()));
        assert!(
            s.values
                .iter()
                .any(|(k, v)| k == "shape.radius" && v.as_float() == Some(14.0))
        );
        let s = berth_theme::style::parse_style(&p.style_file("我的", false)).unwrap();
        assert!(s.theme.is_none());
    }

    #[test]
    fn changing_theme_moves_icon_when_following() {
        let mut p = page(AppearanceConfig::default());
        pick(&mut p, "icon_follows_theme", "1");
        pick(&mut p, "theme", "港湾");
        let ed = p.edits(|t| (t == "港湾").then(|| "harbor".to_string()));
        assert!(ed.contains(&e("theme", Setting::Str("港湾".into()))));
        assert!(ed.contains(&("app", "icon".to_string(), Setting::Str("harbor".into()))));
        assert!(ed.contains(&e("icon_follows_theme", Setting::Bool(true))));
    }

    #[test]
    fn the_form_offers_every_value() {
        let p = page(AppearanceConfig::default());
        let f = form(&p, Os::Windows);
        let d = f.defaults();
        // 窗口不透明度只在支持的平台（macOS）上列出来。
        for k in p.values.keys().filter(|k| *k != "window.opacity") {
            assert!(d.contains_key(k), "{k}");
        }
    }
}
