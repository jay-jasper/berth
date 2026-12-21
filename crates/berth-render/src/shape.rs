//! 塑形：一格里有几个码点（带组合符号的字母、国旗、家庭 emoji……）时，问字体该用哪几个字形、各放在哪里
//! （docs/05 第 4 节：三平台统一用 rustybuzz）。单个码点不走这里。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use memmap2::Mmap;
use rustybuzz::ttf_parser::{self, name_id};
use rustybuzz::{Face, UnicodeBuffer};

use crate::font::{FaceIn, FontFile, GlyphFormat, RasterGlyph};

/// 一个字形，和它相对这一格笔位置的偏移（像素；y 向上为正）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shaped {
    pub index: u32,
    pub x: f32,
    pub y: f32,
}

#[derive(Default)]
pub struct Shaper {
    /// 映射进来的字体文件（emoji 字体有一两百 MB，不读进内存）。打不开的记 None，不反复试。
    files: HashMap<PathBuf, Option<Arc<Mmap>>>,
    /// 按名字找到的是文件里的第几个。
    named: HashMap<FontFile, Option<u32>>,
}

impl Shaper {
    fn data(&mut self, path: &PathBuf) -> Option<Arc<Mmap>> {
        if let Some(hit) = self.files.get(path) {
            return hit.clone();
        }
        let map = std::fs::File::open(path)
            // SAFETY: 只读地映射字体文件。内容被人改掉时解析库只会报错；文件被**原地截短**时访问会让进程
            // 收到 SIGBUS——装、更新字体都是换一个新文件，不这么做，所以接受。
            .and_then(|f| unsafe { Mmap::map(&f) })
            .inspect_err(|e| log::debug!("font {}: {e}", path.display()))
            .ok()
            .map(Arc::new);
        self.files.insert(path.clone(), map.clone());
        map
    }

    fn index(&mut self, file: &FontFile, data: &[u8]) -> Option<u32> {
        let name = match &file.face {
            FaceIn::Index(i) => return Some(*i),
            FaceIn::PostScript(name) => name,
        };
        if let Some(hit) = self.named.get(file) {
            return *hit;
        }
        let count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
        let named = |i: &u32| {
            ttf_parser::Face::parse(data, *i).is_ok_and(|f| {
                f.names().into_iter().any(|n| {
                    n.name_id == name_id::POST_SCRIPT_NAME
                        // 老的 Mac 编码 `to_string` 不认；PostScript 名只有 ASCII，直接比字节。
                        && (n.name == name.as_bytes()
                            || n.to_string().as_deref() == Some(name.as_str()))
                })
            })
        };
        // 只有一个的不用认名字（可变字体的实例名和文件里写的对不上）。
        let found = (0..count).find(named).or((count == 1).then_some(0));
        self.named.insert(file.clone(), found);
        found
    }

    /// 用这个字体排 `text`。有哪个码点它没有的，返回 None。
    pub fn shape(&mut self, file: &FontFile, size_px: f32, text: &str) -> Option<Vec<Shaped>> {
        let data = self.data(&file.path)?;
        let index = self.index(file, &data)?;
        let face = Face::from_slice(&data, index)?;
        let scale = size_px / face.units_per_em() as f32;
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let out = rustybuzz::shape(&face, &[], buffer);
        let mut pen = 0.0;
        let mut glyphs = Vec::new();
        for (info, pos) in out.glyph_infos().iter().zip(out.glyph_positions()) {
            // 0 号是「没有这个字」的方框。
            if info.glyph_id == 0 {
                return None;
            }
            glyphs.push(Shaped {
                index: info.glyph_id,
                x: pen + pos.x_offset as f32 * scale,
                y: pos.y_offset as f32 * scale,
            });
            pen += pos.x_advance as f32 * scale;
        }
        (!glyphs.is_empty()).then_some(glyphs)
    }
}

/// 几张位图按各自的偏移合成一张。同一个字体出的，格式一样；不一样的那张不画。
/// `limit`：最多画到基线下面多少、上面多少、多宽，超出的切掉。
pub fn compose(parts: &[(RasterGlyph, f32, f32)], limit: (i32, i32, i32)) -> Option<RasterGlyph> {
    let drawn = parts.iter().filter(|(g, ..)| g.width > 0 && g.height > 0);
    // (位图, 左缘, 顶边离基线多高)。
    let placed: Vec<(&RasterGlyph, i32, i32)> = drawn
        .map(|(g, x, y)| (g, g.left + x.round() as i32, g.top + y.round() as i32))
        .collect();
    let format = placed.first()?.0.format;
    // 叠了十几个记号的字能有好几行高：超出上下各半行的切掉，盖不到别的行，也撑不爆图集。
    let room = |v: i32| v.clamp(-limit.0, limit.1);
    let left = placed.iter().map(|(_, l, _)| *l).min()?;
    let top = room(placed.iter().map(|(.., t)| *t).max()?);
    let right = placed.iter().map(|(g, l, _)| l + g.width as i32).max()?;
    let right = right.min(left + limit.2);
    let bottom = room(placed.iter().map(|(g, _, t)| t - g.height as i32).min()?);
    if bottom >= top {
        return None;
    }
    let (width, height) = ((right - left) as usize, (top - bottom) as usize);
    let bpp = match format {
        GlyphFormat::Gray => 1,
        GlyphFormat::Color => 4,
    };
    let mut pixels = vec![0u8; width * height * bpp];
    for (g, l, t) in placed {
        if g.format != format {
            continue;
        }
        let row = g.width as usize * bpp;
        for (y, from) in g.pixels.chunks_exact(row).enumerate() {
            let y = y as i32 + top - t;
            if !(0..height as i32).contains(&y) || l >= right {
                continue;
            }
            let seen = row.min((right - l) as usize * bpp);
            let at = (y as usize * width + (l - left) as usize) * bpp;
            for (to, from) in pixels[at..at + seen]
                .chunks_exact_mut(bpp)
                .zip(from.chunks_exact(bpp))
            {
                match format {
                    GlyphFormat::Gray => to[0] = to[0].max(from[0]),
                    // 预乘的「盖在上面」。
                    GlyphFormat::Color => {
                        let keep = 255 - u16::from(from[3]);
                        for (a, b) in to.iter_mut().zip(from) {
                            *a = b.saturating_add((u16::from(*a) * keep / 255) as u8);
                        }
                    }
                }
            }
        }
    }
    Some(RasterGlyph {
        width: width as u32,
        height: height as u32,
        left,
        top,
        format,
        pixels,
    })
}

/// 「彩色」其实只有深灰的符号（`✔️`、`➕`）：换成按文字颜色画的，不然在深色背景上看不见。
pub fn tinted(mut g: RasterGlyph) -> RasterGlyph {
    // 多给一点：边上很淡的像素，舍入之后会显得偏亮。
    let dull = |p: &[u8]| {
        let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        hi - lo < 16 && u16::from(hi) * 2 <= u16::from(p[3]) + 16
    };
    if g.format == GlyphFormat::Color && g.pixels.as_chunks::<4>().0.iter().all(|p| dull(p)) {
        g.pixels = g.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        g.format = GlyphFormat::Gray;
    }
    g
}

/// 太大的彩色字形缩到 `max` 以内，按面积平均，脚底对着原来的位置。
pub fn shrink(g: RasterGlyph, max: (u32, u32)) -> RasterGlyph {
    let ratio = (max.0 as f32 / g.width as f32).min(max.1 as f32 / g.height as f32);
    // 只大一点点的不动：重新采样会糊。
    if ratio >= 0.85 || g.format != GlyphFormat::Color {
        return g;
    }
    let size = |v: u32| ((v as f32 * ratio).round() as u32).max(1);
    let (width, height) = (size(g.width), size(g.height));
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    let span = |i: u32, from: u32, to: u32| {
        let a = i * from / to;
        a..((i + 1) * from).div_ceil(to).clamp(a + 1, from)
    };
    for y in 0..height {
        for x in 0..width {
            let (mut sum, mut n) = ([0u32; 4], 0);
            for sy in span(y, g.height, height) {
                for sx in span(x, g.width, width) {
                    let at = ((sy * g.width + sx) * 4) as usize;
                    for (s, p) in sum.iter_mut().zip(&g.pixels[at..at + 4]) {
                        *s += u32::from(*p);
                    }
                    n += 1;
                }
            }
            pixels.extend(sum.map(|s| (s / n) as u8));
        }
    }
    let bottom = g.top - g.height as i32;
    RasterGlyph {
        width,
        height,
        left: (g.left as f32 * ratio).round() as i32,
        top: (bottom as f32 * ratio).round() as i32 + height as i32,
        format: g.format,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(width: u32, height: u32, left: i32, top: i32, v: u8) -> RasterGlyph {
        RasterGlyph {
            width,
            height,
            left,
            top,
            format: GlyphFormat::Gray,
            pixels: vec![v; (width * height) as usize],
        }
    }

    const ROOM: (i32, i32, i32) = (100, 100, 100);

    /// 高得离谱、宽得离谱的切掉，不越界。
    #[test]
    fn towering_marks_are_cut_off() {
        let parts: Vec<_> = (0..20)
            .map(|i| (gray(3, 4, i, 4, 9), i as f32, i as f32 * 4.0 - 20.0))
            .collect();
        let g = compose(&parts, (5, 12, 10)).unwrap();
        assert_eq!((g.width, g.height, g.top), (10, 17, 12));
        assert_eq!(g.pixels.len(), 170);
        assert!(compose(&[(gray(1, 1, 0, 90, 9), 0.0, 0.0)], (5, 12, 10)).is_none());
    }

    #[test]
    fn parts_land_where_the_font_says() {
        // 2×2 的底，上面一个 1×1 的记号，往右 1、往上 3。
        let out = compose(
            &[
                (gray(2, 2, 0, 2, 100), 0.0, 0.0),
                (gray(1, 1, 0, 1, 200), 1.0, 3.0),
                (gray(0, 0, 0, 0, 0), 9.0, 9.0),
            ],
            ROOM,
        )
        .unwrap();
        assert_eq!((out.width, out.height, out.left, out.top), (2, 4, 0, 4));
        assert_eq!(out.pixels, [0, 200, 0, 0, 100, 100, 100, 100]);
        assert!(compose(&[(gray(0, 0, 0, 0, 0), 0.0, 0.0)], ROOM).is_none());
    }

    #[test]
    fn colors_cover_what_is_below() {
        let color = |p: [u8; 4]| RasterGlyph {
            format: GlyphFormat::Color,
            pixels: p.to_vec(),
            ..gray(1, 1, 0, 1, 0)
        };
        let out = compose(
            &[
                (color([200, 0, 0, 255]), 0.0, 0.0),
                (color([0, 100, 0, 128]), 0.0, 0.0),
            ],
            ROOM,
        );
        assert_eq!(out.unwrap().pixels, [99, 100, 0, 255]);
    }

    #[test]
    fn dark_symbols_take_the_text_color_and_pictures_do_not() {
        let color = |p: [u8; 4]| RasterGlyph {
            format: GlyphFormat::Color,
            pixels: [p, [0, 0, 0, 0]].concat(),
            ..gray(2, 1, 0, 1, 0)
        };
        let mark = tinted(color([70, 72, 75, 255]));
        assert_eq!(
            (mark.format, &mark.pixels[..]),
            (GlyphFormat::Gray, &[255, 0][..])
        );
        for keep in [[200, 0, 0, 255], [220, 220, 220, 255]] {
            assert_eq!(tinted(color(keep)), color(keep));
        }
    }

    #[test]
    fn oversized_emoji_shrink_and_keep_their_feet() {
        let big = RasterGlyph {
            format: GlyphFormat::Color,
            pixels: [10, 20, 30, 40].repeat(40 * 20),
            ..gray(40, 20, 2, 16, 0)
        };
        let small = shrink(big.clone(), (20, 20));
        assert_eq!((small.width, small.height), (20, 10));
        assert_eq!((small.left, small.top), (1, 8));
        assert!(small.pixels.chunks(4).all(|p| p == [10, 20, 30, 40]));
        assert_eq!(shrink(big.clone(), (36, 20)), big, "close enough");
    }
}
