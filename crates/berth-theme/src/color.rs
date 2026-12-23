//! 颜色：sRGB 的 `Rgba`，OKLCH 换算，WCAG 对比度，混合与合成。

/// sRGB，8 位一通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(v: u32) -> Rgba {
        Rgba {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
            a: 255,
        }
    }

    /// `#rgb`、`#rrggbb`、`#rrggbbaa`（不分大小写）。
    pub fn parse(s: &str) -> Option<Rgba> {
        let hex = s.trim().strip_prefix('#')?;
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        match hex.len() {
            3 => {
                let n = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|v| v * 17);
                Some(Rgba {
                    r: n(0)?,
                    g: n(1)?,
                    b: n(2)?,
                    a: 255,
                })
            }
            6 => Some(Rgba {
                r: byte(0)?,
                g: byte(2)?,
                b: byte(4)?,
                a: 255,
            }),
            8 => Some(Rgba {
                r: byte(0)?,
                g: byte(2)?,
                b: byte(4)?,
                a: byte(6)?,
            }),
            _ => None,
        }
    }

    pub fn to_hex(&self) -> String {
        match self.a {
            255 => format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b),
            a => format!("#{:02x}{:02x}{:02x}{a:02x}", self.r, self.g, self.b),
        }
    }

    /// 0xRRGGBB（丢掉透明度）。
    pub fn u32(&self) -> u32 {
        (u32::from(self.r) << 16) | (u32::from(self.g) << 8) | u32::from(self.b)
    }

    pub fn with_alpha(self, a: u8) -> Rgba {
        Rgba { a, ..self }
    }
}

fn to_linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// (L 0–1, C, H 度)。
pub fn to_oklch(c: Rgba) -> (f32, f32, f32) {
    let (r, g, b) = (to_linear(c.r), to_linear(c.g), to_linear(c.b));
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let ll = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let bb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    let h = bb.atan2(a).to_degrees();
    (
        ll,
        (a * a + bb * bb).sqrt(),
        if h < 0.0 { h + 360.0 } else { h },
    )
}

/// 超出 sRGB 的先降饱和度再截断（色相、亮度尽量不变）。
pub fn from_oklch(l: f32, c: f32, h: f32, a: u8) -> Rgba {
    let raw = |c: f32| {
        let (ha, hb) = (h.to_radians().cos() * c, h.to_radians().sin() * c);
        let l_ = (l + 0.396_337_78 * ha + 0.215_803_76 * hb).powi(3);
        let m_ = (l - 0.105_561_346 * ha - 0.063_854_17 * hb).powi(3);
        let s_ = (l - 0.089_484_18 * ha - 1.291_485_5 * hb).powi(3);
        [
            4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
            -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
            -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
        ]
    };
    let mut chroma = c.max(0.0);
    let mut rgb = raw(chroma);
    while rgb.iter().any(|v| !(-0.0005..=1.0005).contains(v)) && chroma > 0.0005 {
        chroma *= 0.92;
        rgb = raw(chroma);
    }
    Rgba {
        r: from_linear(rgb[0]),
        g: from_linear(rgb[1]),
        b: from_linear(rgb[2]),
        a,
    }
}

fn luminance(c: Rgba) -> f32 {
    0.2126 * to_linear(c.r) + 0.7152 * to_linear(c.g) + 0.0722 * to_linear(c.b)
}

/// WCAG 2 的对比度（1–21），不管透明度。
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `t` = 0 是 a，1 是 b（逐通道线性，透明度也混）。
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Rgba {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: m(a.a, b.a),
    }
}

/// `top` 按它的透明度盖在不透明的 `bottom` 上。
pub fn over(top: Rgba, bottom: Rgba) -> Rgba {
    mix(
        bottom.with_alpha(255),
        top.with_alpha(255),
        f32::from(top.a) / 255.0,
    )
}

/// 沿 OKLCH 亮度调 `fg`，直到对 `bg` 的对比度不小于 `min`。返回 (颜色, 调过没有)。
/// 往它本来所在的那一边调（比背景亮的更亮、暗的更暗），反复调整时不会来回跳；到头还不够才换另一头（背景在中灰时）。
pub fn ensure_contrast(fg: Rgba, bg: Rgba, min: f32) -> (Rgba, bool) {
    if contrast(fg, bg) >= min {
        return (fg, false);
    }
    let (l, c, h) = to_oklch(fg);
    let up = luminance(fg) >= luminance(bg);
    for dir in [up, !up] {
        let mut step = l;
        for _ in 0..100 {
            step = if dir {
                (step + 0.01).min(1.0)
            } else {
                (step - 0.01).max(0.0)
            };
            let cand = from_oklch(step, c, h, fg.a);
            if contrast(cand, bg) >= min {
                return (cand, true);
            }
            if step <= 0.0 || step >= 1.0 {
                break;
            }
        }
    }
    let bw = if luminance(bg) > 0.18 {
        Rgba::rgb(0x000000)
    } else {
        Rgba::rgb(0xffffff)
    };
    (bw.with_alpha(fg.a), true)
}
