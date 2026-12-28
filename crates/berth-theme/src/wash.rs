//! 水墨晕染背景（界面重做 spec §5.5）：程序生成，不用任何图片。在纸色上画几团柔和色团，
//! 边缘用噪声扰动出「洇开」的不规则边，叠一层极淡的纸纹。同输入同输出。

use crate::{Rgba, ThemeFile};

/// 色团的锚点（相对宽高）：第一种颜色在右上、第二种在左下，再有的在下中、左上。
const ANCHORS: [(f32, f32); 4] = [(0.85, 0.2), (0.15, 0.85), (0.55, 1.0), (0.08, 0.1)];

/// `[0, 1)` 的伪随机数：格点 (x, y) 与种子。
fn hash(x: i32, y: i32, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

/// 平滑的值噪声，`[0, 1)`。
fn noise(x: f32, y: f32, seed: u64) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (ix, iy) = (x0 as i32, y0 as i32);
    let a = hash(ix, iy, seed);
    let b = hash(ix + 1, iy, seed);
    let c = hash(ix, iy + 1, seed);
    let d = hash(ix + 1, iy + 1, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sy
}

/// 晕染的像素（RGBA，一行一行）：`w × h`，纸色 `paper`，最多四团 `colors`，`strength` 0–1 乘色团的浓淡。
pub fn wash_rgba(
    w: u32,
    h: u32,
    colors: &[Rgba],
    paper: Rgba,
    strength: f32,
    seed: u64,
) -> Vec<u8> {
    let (wf, hf) = (w as f32, h as f32);
    let short = wf.min(hf).max(1.0);
    let strength = strength.clamp(0.0, 1.0);
    let blobs: Vec<(f32, f32, f32, Rgba)> = colors
        .iter()
        .take(4)
        .zip(ANCHORS)
        .enumerate()
        .map(|(i, (c, (ax, ay)))| (ax * wf, ay * hf, short * (0.62 - 0.06 * i as f32), *c))
        .collect();
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32, y as f32);
            let mut rgb = [f32::from(paper.r), f32::from(paper.g), f32::from(paper.b)];
            for (i, (bx, by, r, c)) in blobs.iter().enumerate() {
                let s = seed.wrapping_add(i as u64 * 101);
                // 两层噪声扰动距离：大的让边不圆，小的让边毛。
                let wobble = 1.0
                    + 0.45 * (noise(px / (short * 0.18), py / (short * 0.18), s) - 0.5)
                    + 0.2 * (noise(px / (short * 0.05), py / (short * 0.05), s ^ 7) - 0.5);
                let d = ((px - bx).powi(2) + (py - by).powi(2)).sqrt() / r * wobble;
                let t = (1.0 - d).clamp(0.0, 1.0);
                let k = t * t * (3.0 - 2.0 * t) * strength * 0.8;
                for (ch, v) in rgb.iter_mut().zip([c.r, c.g, c.b]) {
                    *ch += (f32::from(v) - *ch) * k;
                }
            }
            // 纸纹：很淡的细噪声（±2）。
            let grain = (noise(px / 1.7, py / 1.7, seed ^ 99) - 0.5) * 4.0;
            for v in rgb {
                out.push((v + grain).round().clamp(0.0, 255.0) as u8);
            }
            out.push(255);
        }
    }
    out
}

/// 晕染用的颜色：配色里的名字（accent、accent2、success、warning、danger、text）或 `#rrggbb`；认不出的跳过。
pub fn wash_colors(names: &[String], theme: &ThemeFile) -> Vec<Rgba> {
    let s = &theme.seeds;
    names
        .iter()
        .filter_map(|n| match n.as_str() {
            "accent" => Some(s.accent),
            "accent2" => s.accent2.or(Some(s.accent)),
            "success" => s.success,
            "warning" => s.warning,
            "danger" => s.danger,
            "text" => Some(s.text),
            other => Rgba::parse(other),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rgba;

    fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    #[test]
    fn wash_is_deterministic_and_tinted() {
        let paper = rgb(244, 239, 230);
        let colors = [rgb(61, 107, 155), rgb(223, 119, 138)];
        let a = wash_rgba(128, 80, &colors, paper, 0.6, 7);
        let b = wash_rgba(128, 80, &colors, paper, 0.6, 7);
        assert_eq!(a, b);
        assert_eq!(a.len(), 128 * 80 * 4);
        // 右上（靛青那团）比纸色更蓝、左下（海棠那团）比纸色更红。
        let px = |x: usize, y: usize| {
            let i = (y * 128 + x) * 4;
            (a[i], a[i + 1], a[i + 2])
        };
        let (r, _, bl) = px(110, 14);
        assert!(
            bl as i32 - r as i32 > paper.b as i32 - paper.r as i32,
            "{:?}",
            px(110, 14)
        );
        let (r, g, _) = px(18, 70);
        assert!(
            r as i32 - g as i32 > paper.r as i32 - paper.g as i32,
            "{:?}",
            px(18, 70)
        );
    }

    #[test]
    fn wash_strength_zero_is_paper() {
        let paper = rgb(244, 239, 230);
        let a = wash_rgba(64, 40, &[rgb(0, 0, 255)], paper, 0.0, 1);
        for p in a.chunks(4) {
            assert!(
                (p[0] as i32 - 244).abs() <= 3 && (p[2] as i32 - 230).abs() <= 3,
                "{p:?}"
            );
            assert_eq!(p[3], 255);
        }
    }

    #[test]
    fn colour_names_resolve_against_the_theme() {
        let t = crate::find_builtin("靛青·海棠").unwrap();
        let c = wash_colors(
            &[
                "accent".into(),
                "accent2".into(),
                "#102030".into(),
                "nope".into(),
            ],
            &t,
        );
        assert_eq!(
            c,
            vec![
                t.seeds.accent,
                t.seeds.accent2.unwrap(),
                rgb(0x10, 0x20, 0x30)
            ]
        );
    }
}
