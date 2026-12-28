//! 主题文件（spec §5.1）：只有 `name` 与 `seeds` 的三项必填。

use crate::Rgba;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seeds {
    pub background: Rgba,
    pub text: Rgba,
    pub accent: Rgba,
    pub accent2: Option<Rgba>,
    pub success: Option<Rgba>,
    pub warning: Option<Rgba>,
    pub danger: Option<Rgba>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Glow {
    pub color: Rgba,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Fill,
    Fit,
    Tile,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Backdrop {
    Solid,
    Gradient {
        angle: f32,
        stops: Vec<Rgba>,
        glows: Vec<Glow>,
    },
    Image {
        path: PathBuf,
        fit: Fit,
        opacity: f32,
        blur: f32,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerminalColors {
    pub background: Option<Rgba>,
    pub foreground: Option<Rgba>,
    pub cursor: Option<Rgba>,
    pub selection: Option<Rgba>,
    /// 0–16 个（少于 16 的其余由推导补）。
    pub palette: Vec<Rgba>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeFile {
    pub name: String,
    pub name_en: Option<String>,
    pub appearance: Option<Appearance>,
    pub pairs_with_icon: Option<String>,
    /// 家族（设置里按它分组）：Berth 原创、中国风、经典；没写的归「导入的」。
    pub family: Option<String>,
    pub seeds: Seeds,
    pub backdrop: Backdrop,
    pub terminal: TerminalColors,
    pub overrides: Vec<(String, Rgba)>,
}

fn shown(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(60).collect()
}

/// 一个颜色项：没写是 None；写错进警告、也是 None。
fn color(table: &toml::Table, key: &str, at: &str, warnings: &mut Vec<String>) -> Option<Rgba> {
    let v = table.get(key)?;
    match v.as_str().and_then(Rgba::parse) {
        Some(c) => Some(c),
        None => {
            warnings.push(format!("{at}{key}: not a color (#rrggbb)"));
            None
        }
    }
}

fn float(
    table: &toml::Table,
    key: &str,
    default: f32,
    at: &str,
    warnings: &mut Vec<String>,
) -> f32 {
    match table.get(key) {
        None => default,
        Some(v) => match v.as_float().or_else(|| v.as_integer().map(|i| i as f64)) {
            Some(f) => f as f32,
            None => {
                warnings.push(format!("{at}{key}: not a number"));
                default
            }
        },
    }
}

fn colors(v: Option<&toml::Value>, at: &str, warnings: &mut Vec<String>) -> Vec<Rgba> {
    let Some(items) = v.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let c = v.as_str().and_then(Rgba::parse);
            if c.is_none() {
                warnings.push(format!("{at}[{i}]: not a color (#rrggbb)"));
            }
            c
        })
        .collect()
}

impl ThemeFile {
    /// 一项写错：进警告、用推导值；缺 `name` 或 seeds 的三项：整个报错。
    pub fn parse(text: &str) -> Result<(ThemeFile, Vec<String>), String> {
        let root: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| e.message().to_string())?;
        let mut w = Vec::new();
        let name = root
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|n| !n.trim().is_empty())
            .ok_or("name is missing")?
            .trim()
            .to_string();
        let text_of = |k: &str| {
            root.get(k)
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
        };
        let appearance = match text_of("appearance").as_deref() {
            None => None,
            Some("dark") => Some(Appearance::Dark),
            Some("light") => Some(Appearance::Light),
            Some(other) => {
                w.push(format!("appearance: {} (dark or light)", shown(other)));
                None
            }
        };
        let empty = toml::Table::new();
        let seeds_t = root
            .get("seeds")
            .and_then(|v| v.as_table())
            .unwrap_or(&empty);
        let need = |k: &str, w: &mut Vec<String>| {
            color(seeds_t, k, "seeds.", w).ok_or_else(|| format!("seeds.{k} is missing"))
        };
        let seeds = Seeds {
            background: need("background", &mut w)?,
            text: need("text", &mut w)?,
            accent: need("accent", &mut w)?,
            accent2: color(seeds_t, "accent2", "seeds.", &mut w),
            success: color(seeds_t, "success", "seeds.", &mut w),
            warning: color(seeds_t, "warning", "seeds.", &mut w),
            danger: color(seeds_t, "danger", "seeds.", &mut w),
        };
        let bd = root
            .get("backdrop")
            .and_then(|v| v.as_table())
            .unwrap_or(&empty);
        let backdrop = match bd.get("kind").and_then(|v| v.as_str()).unwrap_or("solid") {
            "solid" => Backdrop::Solid,
            "gradient" => {
                let glows = bd
                    .get("glows")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|g| {
                                let g = g.as_table()?;
                                Some(Glow {
                                    color: color(g, "color", "backdrop.glows.", &mut w)?,
                                    x: float(g, "x", 0.5, "backdrop.glows.", &mut w),
                                    y: float(g, "y", 0.5, "backdrop.glows.", &mut w),
                                    radius: float(g, "radius", 0.6, "backdrop.glows.", &mut w),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Backdrop::Gradient {
                    angle: float(bd, "angle", 180.0, "backdrop.", &mut w),
                    stops: colors(bd.get("stops"), "backdrop.stops", &mut w),
                    glows,
                }
            }
            "image" => match bd.get("path").and_then(|v| v.as_str()) {
                Some(p) => Backdrop::Image {
                    path: PathBuf::from(p),
                    fit: match bd.get("fit").and_then(|v| v.as_str()).unwrap_or("fill") {
                        "fit" => Fit::Fit,
                        "tile" => Fit::Tile,
                        _ => Fit::Fill,
                    },
                    opacity: float(bd, "opacity", 1.0, "backdrop.", &mut w),
                    blur: float(bd, "blur", 0.0, "backdrop.", &mut w),
                },
                None => {
                    w.push("backdrop.path is missing".into());
                    Backdrop::Solid
                }
            },
            other => {
                w.push(format!(
                    "backdrop.kind: {} (solid, gradient or image)",
                    shown(other)
                ));
                Backdrop::Solid
            }
        };
        let tt = root
            .get("terminal")
            .and_then(|v| v.as_table())
            .unwrap_or(&empty);
        let terminal = TerminalColors {
            background: color(tt, "background", "terminal.", &mut w),
            foreground: color(tt, "foreground", "terminal.", &mut w),
            cursor: color(tt, "cursor", "terminal.", &mut w),
            selection: color(tt, "selection", "terminal.", &mut w),
            palette: colors(tt.get("palette"), "terminal.palette", &mut w),
        };
        let ov = root
            .get("overrides")
            .and_then(|v| v.as_table())
            .unwrap_or(&empty);
        let overrides = ov
            .keys()
            .filter_map(|k| Some((k.clone(), color(ov, k, "overrides.", &mut w)?)))
            .collect();
        Ok((
            ThemeFile {
                name,
                name_en: text_of("name_en").filter(|s| !s.is_empty()),
                appearance,
                pairs_with_icon: text_of("pairs_with_icon").filter(|s| !s.is_empty()),
                family: text_of("family").filter(|s| !s.is_empty()),
                seeds,
                backdrop,
                terminal,
                overrides,
            },
            w,
        ))
    }

    pub fn to_toml(&self) -> String {
        use toml::{Table, Value};
        let hex = |c: &Rgba| Value::String(c.to_hex());
        let list = |v: &[Rgba]| Value::Array(v.iter().map(hex).collect());
        let mut root = Table::new();
        root.insert("name".into(), self.name.clone().into());
        if let Some(n) = &self.name_en {
            root.insert("name_en".into(), n.clone().into());
        }
        if let Some(a) = self.appearance {
            let a = if a == Appearance::Dark {
                "dark"
            } else {
                "light"
            };
            root.insert("appearance".into(), a.into());
        }
        if let Some(i) = &self.pairs_with_icon {
            root.insert("pairs_with_icon".into(), i.clone().into());
        }
        if let Some(f) = &self.family {
            root.insert("family".into(), f.clone().into());
        }
        let mut seeds = Table::new();
        let s = &self.seeds;
        for (k, v) in [
            ("background", Some(s.background)),
            ("text", Some(s.text)),
            ("accent", Some(s.accent)),
            ("accent2", s.accent2),
            ("success", s.success),
            ("warning", s.warning),
            ("danger", s.danger),
        ] {
            if let Some(c) = v {
                seeds.insert(k.into(), hex(&c));
            }
        }
        root.insert("seeds".into(), seeds.into());
        let mut bd = Table::new();
        match &self.backdrop {
            Backdrop::Solid => {}
            Backdrop::Gradient {
                angle,
                stops,
                glows,
            } => {
                bd.insert("kind".into(), "gradient".into());
                bd.insert("angle".into(), f64::from(*angle).into());
                bd.insert("stops".into(), list(stops));
                let g: Vec<Value> = glows
                    .iter()
                    .map(|g| {
                        let mut t = Table::new();
                        t.insert("color".into(), hex(&g.color));
                        t.insert("x".into(), f64::from(g.x).into());
                        t.insert("y".into(), f64::from(g.y).into());
                        t.insert("radius".into(), f64::from(g.radius).into());
                        Value::Table(t)
                    })
                    .collect();
                bd.insert("glows".into(), Value::Array(g));
            }
            Backdrop::Image {
                path,
                fit,
                opacity,
                blur,
            } => {
                bd.insert("kind".into(), "image".into());
                bd.insert("path".into(), path.display().to_string().into());
                let fit = match fit {
                    Fit::Fill => "fill",
                    Fit::Fit => "fit",
                    Fit::Tile => "tile",
                };
                bd.insert("fit".into(), fit.into());
                bd.insert("opacity".into(), f64::from(*opacity).into());
                bd.insert("blur".into(), f64::from(*blur).into());
            }
        }
        if !bd.is_empty() {
            root.insert("backdrop".into(), bd.into());
        }
        let t = &self.terminal;
        let mut term = Table::new();
        for (k, v) in [
            ("background", t.background),
            ("foreground", t.foreground),
            ("cursor", t.cursor),
            ("selection", t.selection),
        ] {
            if let Some(c) = v {
                term.insert(k.into(), hex(&c));
            }
        }
        if !t.palette.is_empty() {
            term.insert("palette".into(), list(&t.palette));
        }
        if !term.is_empty() {
            root.insert("terminal".into(), term.into());
        }
        if !self.overrides.is_empty() {
            let ov: Table = self
                .overrides
                .iter()
                .map(|(k, c)| (k.clone(), hex(c)))
                .collect();
            root.insert("overrides".into(), ov.into());
        }
        toml::to_string(&root).unwrap_or_default()
    }
}
