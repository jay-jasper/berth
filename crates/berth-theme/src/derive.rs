//! 从种子推出整套令牌（spec §5.1）：界面画的时候只用这些名字。

use crate::Rgba;
use crate::color::{contrast, ensure_contrast, from_oklch, mix, over, to_oklch};
use crate::model::{Appearance, ThemeFile};
use std::collections::BTreeMap;

/// 界面令牌的全部名字（spec §5.1 的表）。
pub const UI_TOKENS: &[&str] = &[
    "bg.window",
    "bg.sidebar",
    "bg.panel",
    "bg.raised",
    "bg.overlay",
    "fg.primary",
    "fg.secondary",
    "fg.tertiary",
    "fg.disabled",
    "fg.on_accent",
    "accent",
    "accent.soft",
    "accent2",
    "accent2.soft",
    "status.waiting",
    "status.working",
    "status.done",
    "status.error",
    "status.idle",
    "status.resting",
    "stroke.subtle",
    "stroke.strong",
    "focus.ring",
    "hover",
    "pressed",
    "selected",
    "shadow",
    "diff.added",
    "diff.removed",
    "diff.added_text",
    "diff.removed_text",
];

#[derive(Clone, Debug, PartialEq)]
pub struct TermTokens {
    pub background: Rgba,
    pub foreground: Rgba,
    pub cursor: Rgba,
    pub cursor_text: Rgba,
    pub selection: Rgba,
    pub selection_text: Rgba,
    pub search: Rgba,
    pub search_active: Rgba,
    pub ansi: [Rgba; 16],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub ui: BTreeMap<&'static str, Rgba>,
    pub term: TermTokens,
    pub appearance: Appearance,
}

impl Tokens {
    /// 一个界面令牌；名字不在 `UI_TOKENS` 里时调试版 panic，发布版给 `fg.primary`。
    pub fn get(&self, name: &str) -> Rgba {
        match self.ui.get(name) {
            Some(c) => *c,
            None => {
                debug_assert!(false, "unknown token {name}");
                self.ui["fg.primary"]
            }
        }
    }
}

/// 在 OKLCH 亮度上挪 `d`（深色主题往亮处，浅色往暗处），色相、饱和度不变。
fn lift(c: Rgba, d: f32, dark: bool) -> Rgba {
    let (l, ch, h) = to_oklch(c);
    from_oklch((l + if dark { d } else { -d }).clamp(0.0, 1.0), ch, h, c.a)
}

/// 一个状态色：没给就用默认的那个色相，调到在这个背景上看得清。
fn status(given: Option<Rgba>, hue: f32, dark: bool) -> Rgba {
    given.unwrap_or_else(|| from_oklch(if dark { 0.78 } else { 0.55 }, 0.15, hue, 255))
}

/// 16 色：红绿黄蓝紫青按背景的明暗定亮度，0 / 8 号是背景方向的「黑」，7 / 15 号是文字方向的「白」。
fn ansi(bg: Rgba, text: Rgba, dark: bool) -> [Rgba; 16] {
    const HUES: [f32; 6] = [25.0, 145.0, 95.0, 260.0, 320.0, 195.0];
    let (bl, bc, bh) = to_oklch(bg);
    let (normal, bright) = if dark { (0.70, 0.80) } else { (0.50, 0.42) };
    let mut out = [Rgba::rgb(0); 16];
    let black = |d: f32| {
        from_oklch(
            (bl + if dark { d } else { -d }).clamp(0.0, 1.0),
            bc,
            bh,
            255,
        )
    };
    out[0] = black(0.12);
    out[8] = black(0.30);
    out[7] = mix(text, bg, 0.25);
    out[15] = text;
    for (i, h) in HUES.iter().enumerate() {
        out[1 + i] = from_oklch(normal, 0.14, *h, 255);
        out[9 + i] = from_oklch(bright, 0.15, *h, 255);
    }
    out
}

/// 推导；警告 = 对比度被调过、或 overrides 里不认识的令牌名。
pub fn derive(t: &ThemeFile) -> (Tokens, Vec<String>) {
    let s = &t.seeds;
    let dark = match t.appearance {
        Some(a) => a == Appearance::Dark,
        None => to_oklch(s.background).0 < 0.6,
    };
    let bg = s.background;
    let mut w = Vec::new();
    let mut ui: BTreeMap<&'static str, Rgba> = BTreeMap::new();
    let sidebar = lift(bg, 0.03, dark);
    let panel = lift(bg, 0.015, dark);
    let accent2 = s.accent2.unwrap_or_else(|| {
        let (l, c, h) = to_oklch(s.accent);
        from_oklch(l, c, (h + 330.0) % 360.0, 255)
    });
    let success = status(s.success, 150.0, dark);
    let warning = status(s.warning, 90.0, dark);
    let danger = status(s.danger, 25.0, dark);
    ui.insert("bg.window", bg);
    ui.insert("bg.sidebar", sidebar);
    ui.insert("bg.panel", panel);
    ui.insert("bg.raised", lift(bg, 0.06, dark));
    ui.insert("bg.overlay", lift(bg, 0.09, dark));
    ui.insert("fg.primary", s.text);
    ui.insert("fg.secondary", mix(s.text, bg, 0.35));
    ui.insert("fg.tertiary", mix(s.text, bg, 0.55));
    ui.insert("fg.disabled", mix(s.text, bg, 0.70));
    let on = if contrast(Rgba::rgb(0xffffff), s.accent) >= contrast(bg, s.accent) {
        Rgba::rgb(0xffffff)
    } else {
        bg
    };
    ui.insert("fg.on_accent", on);
    ui.insert("accent", s.accent);
    ui.insert("accent.soft", mix(s.accent, bg, 0.82));
    ui.insert("accent2", accent2);
    ui.insert("accent2.soft", mix(accent2, bg, 0.82));
    ui.insert("status.waiting", s.accent2.unwrap_or(danger));
    ui.insert("status.working", warning);
    ui.insert("status.done", success);
    ui.insert("status.error", danger);
    ui.insert("status.idle", mix(s.text, bg, 0.55));
    ui.insert("status.resting", mix(s.text, bg, 0.45));
    ui.insert("stroke.subtle", mix(s.text, bg, 0.88));
    ui.insert("stroke.strong", mix(s.text, bg, 0.72));
    ui.insert("focus.ring", s.accent);
    // 悬停、按下、选中：文字色薄薄地叠在侧栏底上（任何主题都自然）。浅色主题叠得重一点才看得出。
    let k = if dark { 1.0 } else { 1.6 };
    let film = |a: f32| over(s.text.with_alpha((a * k * 255.0) as u8), sidebar);
    ui.insert("hover", film(0.05));
    ui.insert("pressed", film(0.09));
    ui.insert("selected", film(0.08));
    ui.insert(
        "shadow",
        if dark {
            lift(bg, -0.08, true).with_alpha(160)
        } else {
            Rgba::rgb(0x1b1036).with_alpha(40)
        },
    );
    ui.insert("diff.added", mix(success, panel, 0.82));
    ui.insert("diff.removed", mix(danger, panel, 0.82));
    ui.insert("diff.added_text", success);
    ui.insert("diff.removed_text", danger);
    for (k, c) in &t.overrides {
        match UI_TOKENS.iter().find(|n| *n == k) {
            Some(n) => {
                ui.insert(n, *c);
            }
            None => w.push(format!("overrides: unknown token {k}")),
        }
    }
    // 对比度：主文字、次文字对它们会落在的几种底色都要够。主文字调过了，次一级的从调过的重新混。
    let fixed = |ui: &mut BTreeMap<&'static str, Rgba>, name: &'static str, min: f32| {
        let mut changed = false;
        for _ in 0..4 {
            let mut again = false;
            for base in ["bg.panel", "bg.sidebar", "bg.raised"] {
                let (c, moved) = ensure_contrast(ui[name], ui[base], min);
                if moved {
                    ui.insert(name, c);
                    again = true;
                }
            }
            changed |= again;
            if !again {
                break;
            }
        }
        changed
    };
    if fixed(&mut ui, "fg.primary", 4.5) {
        w.push("fg.primary: raised to 4.5:1".into());
        let p = ui["fg.primary"];
        if !t
            .overrides
            .iter()
            .any(|(k, _)| k.starts_with("fg.") && k != "fg.primary")
        {
            ui.insert("fg.secondary", mix(p, bg, 0.35));
            ui.insert("fg.tertiary", mix(p, bg, 0.55));
            ui.insert("fg.disabled", mix(p, bg, 0.70));
        }
    }
    if fixed(&mut ui, "fg.secondary", 3.0) {
        w.push("fg.secondary: raised to 3:1".into());
    }
    let tc = &t.terminal;
    let tbg = tc.background.unwrap_or(panel);
    let mut palette = ansi(tbg, s.text, dark);
    for (i, c) in tc.palette.iter().take(16).enumerate() {
        palette[i] = *c;
    }
    for (i, c) in palette.iter_mut().enumerate() {
        if i % 8 == 0 {
            continue;
        }
        let (fixed, changed) = ensure_contrast(*c, tbg, 3.0);
        if changed {
            *c = fixed;
            w.push(format!("terminal ansi {i}: raised to 3:1"));
        }
    }
    let (fg, changed) = ensure_contrast(tc.foreground.unwrap_or(s.text), tbg, 4.5);
    if changed {
        w.push("terminal foreground: raised to 4.5:1".into());
    }
    let cursor = tc.cursor.unwrap_or(s.accent);
    let selection = tc.selection.unwrap_or_else(|| mix(s.accent, tbg, 0.7));
    let term = TermTokens {
        background: tbg,
        foreground: fg,
        cursor,
        cursor_text: if contrast(tbg, cursor) >= contrast(fg, cursor) {
            tbg
        } else {
            fg
        },
        selection,
        selection_text: fg,
        search: mix(warning, tbg, 0.6),
        search_active: warning,
        ansi: palette,
    };
    let appearance = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    (
        Tokens {
            ui,
            term,
            appearance,
        },
        w,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{contrast, to_oklch};

    fn theme(bg: &str, text: &str, accent: &str) -> ThemeFile {
        ThemeFile::parse(&format!(
            "name = \"t\"\n[seeds]\nbackground = \"{bg}\"\ntext = \"{text}\"\naccent = \"{accent}\"\n"
        ))
        .unwrap()
        .0
    }

    #[test]
    fn parses_colors() {
        assert_eq!(Rgba::parse("#abc"), Some(Rgba::rgb(0xaabbcc)));
        assert_eq!(Rgba::parse("#AABBCC"), Some(Rgba::rgb(0xaabbcc)));
        assert_eq!(Rgba::parse("#aabbcc80").map(|c| c.a), Some(0x80));
        assert_eq!(Rgba::parse("rgb(1,2,3)"), None);
        assert_eq!(Rgba::parse(""), None);
        assert_eq!(Rgba::rgb(0x0a0b0c).to_hex(), "#0a0b0c");
        assert_eq!(Rgba::rgb(0x0a0b0c).u32(), 0x0a0b0c);
    }

    #[test]
    fn dark_theme_lifts_and_light_theme_sinks() {
        let l = |t: &Tokens, n: &str| to_oklch(t.get(n)).0;
        let (dusk, _) = derive(&theme("#150c2b", "#e9e3f5", "#ff9a3c"));
        let base = to_oklch(Rgba::rgb(0x150c2b)).0;
        assert!(l(&dusk, "bg.sidebar") > base && l(&dusk, "bg.raised") > l(&dusk, "bg.sidebar"));
        let (paper, _) = derive(&theme("#fdf9f3", "#2b2140", "#e8682f"));
        let base = to_oklch(Rgba::rgb(0xfdf9f3)).0;
        assert!(l(&paper, "bg.sidebar") < base && l(&paper, "bg.raised") < l(&paper, "bg.sidebar"));
        assert_eq!(paper.appearance, Appearance::Light);
        // 浅色主题的悬停要看得出来（不是白叠白）。
        assert!(contrast(paper.get("hover"), paper.get("bg.sidebar")) > 1.02);
    }

    #[test]
    fn every_token_is_present() {
        let (t, _) = derive(&theme("#150c2b", "#e9e3f5", "#ff9a3c"));
        for n in UI_TOKENS {
            assert!(t.ui.contains_key(n), "{n}");
        }
    }

    #[test]
    fn contrast_is_enforced() {
        let (t, warnings) = derive(&theme("#777777", "#808080", "#7a7a7a"));
        assert!(contrast(t.get("fg.primary"), t.get("bg.panel")) >= 4.5);
        assert!(contrast(t.get("fg.secondary"), t.get("bg.panel")) >= 3.0);
        assert!(contrast(t.term.foreground, t.term.background) >= 4.5);
        for c in &t.term.ansi[1..8] {
            assert!(contrast(*c, t.term.background) >= 3.0, "{c:?}");
        }
        assert!(!warnings.is_empty());
    }

    #[test]
    fn terminal_falls_back_to_seeds() {
        let (t, _) = derive(&theme("#150c2b", "#e9e3f5", "#ff9a3c"));
        assert_eq!(t.term.cursor, Rgba::rgb(0xff9a3c));
        assert_eq!(t.term.foreground, Rgba::rgb(0xe9e3f5));
    }

    #[test]
    fn overrides_win() {
        let (f, _) = ThemeFile::parse(
            "name = \"t\"\n[seeds]\nbackground = \"#150c2b\"\ntext = \"#e9e3f5\"\naccent = \"#ff9a3c\"\n[overrides]\n\"bg.sidebar\" = \"#010203\"\n",
        )
        .unwrap();
        let (t, _) = derive(&f);
        assert_eq!(t.get("bg.sidebar"), Rgba::rgb(0x010203));
    }

    #[test]
    fn round_trips() {
        let (f, w) = ThemeFile::parse(
            "name = \"晚霞\"\nname_en = \"Afterglow\"\nappearance = \"dark\"\npairs_with_icon = \"dusk\"\n[seeds]\nbackground = \"#150c2b\"\ntext = \"#e9e3f5\"\naccent = \"#ff9a3c\"\naccent2 = \"#ff5e62\"\n[backdrop]\nkind = \"gradient\"\nangle = 160\nstops = [\"#241046\", \"#0f0820\"]\nglows = [{ color = \"#ff5e6260\", x = 0.0, y = 1.0, radius = 0.9 }]\n[terminal]\nbackground = \"#120a24\"\npalette = [\"#000000\", \"#ff0000\"]\n[overrides]\n\"bg.sidebar\" = \"#010203\"\n",
        )
        .unwrap();
        assert!(w.is_empty(), "{w:?}");
        let (back, w) = ThemeFile::parse(&f.to_toml()).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(back, f);
    }

    #[test]
    fn bad_items_warn_and_missing_seeds_fail() {
        let (f, w) = ThemeFile::parse(
            "name = \"t\"\n[seeds]\nbackground = \"#150c2b\"\ntext = \"#e9e3f5\"\naccent = \"#ff9a3c\"\nsuccess = \"rgb(1,2,3)\"\n",
        )
        .unwrap();
        assert_eq!(f.seeds.success, None);
        assert_eq!(w.len(), 1);
        assert!(ThemeFile::parse("name = \"t\"\n[seeds]\nbackground = \"#000\"\n").is_err());
    }
}
