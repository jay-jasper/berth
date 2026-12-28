//! 主题背景图的模糊（工作区与标签页规格 5.9）：nsh 不会模糊图片，这里先做好一张模糊过的放在缓存里。
//! PNG / JPEG 读进来，长边缩到 2048 以内，三遍盒式模糊（约等于高斯），写成 PNG；同一张图、同一个半径只做一次。

use std::path::{Path, PathBuf};

/// 长边最多这么多像素。
const MAX_SIDE: u32 = 2048;
/// 模糊半径最多这么多像素。
const MAX_RADIUS: u32 = 200;

/// 风格的背景（界面重做 spec §5.2 `window.background`）换成窗口底下那一层：
/// theme = 配色自己的；solid = 纯色；gradient = 配色的渐变（配色没有就用强调色、辅色两团光晕）；
/// wash = 程序生成的水墨晕染（缓存在 `cache/wash/`）；image = 风格写的图片。
pub fn style_backdrop(r: &berth_theme::Resolved, cache: &Path) -> berth_theme::Backdrop {
    use berth_theme::form::Background;
    use berth_theme::{Backdrop, Fit, Glow};
    let f = &r.form;
    match f.background {
        Background::Theme => r.theme.backdrop.clone(),
        Background::Solid => Backdrop::Solid,
        Background::Gradient => match &r.theme.backdrop {
            g @ Backdrop::Gradient { .. } => g.clone(),
            _ => {
                let s = &r.theme.seeds;
                let glow = |c: berth_theme::Rgba, x, y| Glow {
                    color: c.with_alpha(0x40),
                    x,
                    y,
                    radius: 0.8,
                };
                Backdrop::Gradient {
                    angle: 160.0,
                    stops: vec![s.background, s.background],
                    glows: vec![
                        glow(s.accent, 1.0, 0.0),
                        glow(s.accent2.unwrap_or(s.accent), 0.0, 1.0),
                    ],
                }
            }
        },
        Background::Image if !f.image.trim().is_empty() => Backdrop::Image {
            path: PathBuf::from(f.image.trim()),
            fit: Fit::Fill,
            opacity: f.image_opacity,
            blur: f.image_blur,
        },
        Background::Image => r.theme.backdrop.clone(),
        // 做好了的用它；还没有：先用配色自己的背景，`App::make_wash` 在后台做好再换上（界面重做审查 I5）。
        Background::Wash => match wash_target(r, cache) {
            t if t.path.is_file() => Backdrop::Image {
                path: t.path,
                fit: Fit::Fill,
                opacity: 1.0,
                blur: 0.0,
            },
            _ => r.theme.backdrop.clone(),
        },
    }
}

/// 一张水墨晕染：放在哪、照什么颜色做。
#[derive(Clone, Debug, PartialEq)]
pub struct WashTarget {
    pub path: PathBuf,
    pub colors: Vec<berth_theme::Rgba>,
    pub paper: berth_theme::Rgba,
    pub strength: f32,
}

/// 这个外观要的晕染（同样的颜色、纸色、浓淡是同一个文件）。
pub fn wash_target(r: &berth_theme::Resolved, cache: &Path) -> WashTarget {
    let colors = berth_theme::wash::wash_colors(&r.form.wash_colors, &r.theme);
    let paper = r.theme.seeds.background;
    let key = format!("{colors:?}|{paper:?}|{}", r.form.wash_strength);
    WashTarget {
        path: cache.join("wash").join(format!(
            "{:016x}.png",
            berth_client::paths::fnv1a(key.as_bytes())
        )),
        colors,
        paper,
        strength: r.form.wash_strength,
    }
}

/// 做一张晕染（慢：后台线程上调）：1280×800，先写到旁边再改名（半截的文件不会被当成做好了的）；
/// 目录里只留最近的 8 张。
pub fn make_wash(t: &WashTarget) -> Result<(), String> {
    let (w, h) = (1280, 800);
    let px = berth_theme::wash::wash_rgba(w, h, &t.colors, t.paper, t.strength, 7);
    let dir = t.path.parent().ok_or("no cache dir")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = t.path.with_extension(format!("tmp{}", std::process::id()));
    write_png(&tmp, w, h, &px)?;
    std::fs::rename(&tmp, &t.path).map_err(|e| format!("{}: {e}", t.path.display()))?;
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut old: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        old.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        for (_, p) in old.into_iter().skip(8) {
            let _ = std::fs::remove_file(p);
        }
    }
    Ok(())
}

/// 模糊过的图在缓存里的路径；还没有就做一张（慢：放在后台线程上调）。`cache` 下面的 `backdrop/` 里。
pub fn blurred(path: &Path, blur: f32, cache: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a file", path.display()));
    }
    // 图换了（大小、修改时间）或半径变了就是另一张。
    let stamp = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let key = format!("{}|{}|{stamp}|{blur}", path.display(), meta.len());
    let out = cache.join("backdrop").join(format!(
        "{:016x}.png",
        berth_client::paths::fnv1a(key.as_bytes())
    ));
    if out.is_file() {
        return Ok(out);
    }
    let (w, h, px) = decode(path)?;
    let (nw, nh) = fit(w, h);
    let mut px = scale(&px, (w, h), (nw, nh));
    // 半径来自主题文件：夹在 1..=200，也不超过图的长边（再大也只是一片均匀的颜色）。
    let r = (blur.round().clamp(1.0, MAX_RADIUS as f32) as usize).min(nw.max(nh) as usize);
    for _ in 0..3 {
        box_blur(&mut px, nw as usize, nh as usize, r);
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // 先写到旁边再改名：另一个窗口同时在读也读不到半张。
    // 临时文件名每次不同：两个同时做的不会写进同一个文件。
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = out.with_extension(format!("{}.{nanos}.tmp", std::process::id()));
    write_png(&tmp, nw, nh, &px)?;
    std::fs::rename(&tmp, &out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(out)
}

/// 读 PNG 或 JPEG（看文件头），成 RGBA。
/// 图的原尺寸，只读文件头（PNG、JPEG）。读不出来是 `None`。
pub fn size(path: &Path) -> Option<(u32, u32)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut d = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&bytes));
        d.decode_headers().ok()?;
        let info = d.info()?;
        return Some((u32::from(info.width), u32::from(info.height)));
    }
    let info = png::Decoder::new(std::io::Cursor::new(&bytes))
        .read_info()
        .ok()?;
    let i = info.info();
    Some((i.width, i.height))
}

fn decode(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.starts_with(&[0xff, 0xd8]) {
        use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
        // 再大的照片也只缩到 2048：长宽各不超过 12000（约 550 MB 的像素），免得一张图吃光内存。
        let opts = DecoderOptions::default()
            .jpeg_set_out_colorspace(ColorSpace::RGBA)
            .set_max_width(12_000)
            .set_max_height(12_000);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(bytes), opts);
        let px = d
            .decode()
            .map_err(|e| format!("{}: {e:?}", path.display()))?;
        let info = d.info().ok_or("jpeg: no size")?;
        return Ok((u32::from(info.width), u32::from(info.height), px));
    }
    // png 默认只许分配 64 MB：6K 的壁纸就超了。放到 512 MB（解完马上缩小）。
    let mut dec = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits { bytes: 512 << 20 },
    );
    dec.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = dec
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("png: too large")?];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    buf.truncate(frame.buffer_size());
    let px = match frame.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::GrayscaleAlpha => buf
            .chunks(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        other => return Err(format!("png: unexpected {other:?}")),
    };
    Ok((frame.width, frame.height, px))
}

/// 长边缩到 `MAX_SIDE` 以内，保持比例。
fn fit(w: u32, h: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= MAX_SIDE {
        return (w, h);
    }
    let k = f64::from(MAX_SIDE) / f64::from(long);
    (
        ((f64::from(w) * k).round() as u32).max(1),
        ((f64::from(h) * k).round() as u32).max(1),
    )
}

/// 缩小（每个新像素取它盖住的那块的平均）。
fn scale(px: &[u8], (w, h): (u32, u32), (nw, nh): (u32, u32)) -> Vec<u8> {
    if (w, h) == (nw, nh) {
        return px.to_vec();
    }
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let mut sum = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = ((sy * w + sx) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += u32::from(px[i + c]);
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            let o = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (sum[c] / n) as u8;
            }
        }
    }
    out
}

/// 一遍盒式模糊：先横着、再竖着，半径 `r`（边上按边缘像素延伸）。
fn box_blur(px: &mut [u8], w: usize, h: usize, r: usize) {
    let mut tmp = vec![0u8; px.len()];
    let pass = |src: &[u8],
                dst: &mut [u8],
                len: usize,
                lines: usize,
                at: &dyn Fn(usize, usize) -> usize| {
        let n = (2 * r + 1) as u32;
        for line in 0..lines {
            for c in 0..4 {
                let get =
                    |i: isize| u32::from(src[at(line, i.clamp(0, len as isize - 1) as usize) + c]);
                let mut sum: u32 = (-(r as isize)..=r as isize).map(get).sum();
                for i in 0..len {
                    dst[at(line, i) + c] = (sum / n) as u8;
                    sum += get(i as isize + r as isize + 1);
                    sum -= get(i as isize - r as isize);
                }
            }
        }
    };
    pass(px, &mut tmp, w, h, &|y, x| (y * w + x) * 4);
    pass(&tmp, px, h, w, &|x, y| (y * w + x) * 4);
}

pub(crate) fn write_png(path: &Path, w: u32, h: u32, px: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(px).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("berth-blur-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 一张 `w`×`h` 的黑图，中间一个白点。
    fn dot_png(path: &Path, w: u32, h: u32) {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for p in px.chunks_mut(4) {
            p[3] = 255;
        }
        let c = ((h / 2 * w + w / 2) * 4) as usize;
        px[c..c + 3].copy_from_slice(&[255, 255, 255]);
        write_png(path, w, h, &px).unwrap();
    }

    fn read_rgba(path: &Path) -> (u32, u32, Vec<u8>) {
        let (w, h, px) = decode(path).unwrap();
        (w, h, px)
    }

    #[test]
    fn the_size_is_read_from_the_header() {
        let d = dir("size");
        let src = d.join("a.png");
        dot_png(&src, 7, 5);
        assert_eq!(size(&src), Some((7, 5)));
        std::fs::write(d.join("bad.png"), b"nope").unwrap();
        assert_eq!(size(&d.join("bad.png")), None);
        assert_eq!(size(&d.join("missing.png")), None);
    }

    #[test]
    fn blur_spreads_a_dot() {
        let d = dir("dot");
        let src = d.join("dot.png");
        dot_png(&src, 21, 21);
        let out = blurred(&src, 3.0, &d.join("cache")).unwrap();
        let (w, _, px) = read_rgba(&out);
        let at = |x: u32, y: u32| px[((y * w + x) * 4) as usize];
        assert!(at(10, 10) < 255, "the dot is spread out");
        assert!(at(12, 10) > 0 && at(10, 8) > 0, "neighbours lit");
        assert_eq!(at(0, 0), 0, "far corners stay dark");
    }

    #[test]
    fn blur_is_cached_and_reused() {
        let d = dir("cache");
        let src = d.join("a.png");
        dot_png(&src, 8, 8);
        let a = blurred(&src, 2.0, &d.join("cache")).unwrap();
        let t = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = blurred(&src, 2.0, &d.join("cache")).unwrap();
        assert_eq!(a, b);
        assert_eq!(
            std::fs::metadata(&b).unwrap().modified().unwrap(),
            t,
            "not recomputed"
        );
        // 换个半径是另一张。
        assert_ne!(blurred(&src, 4.0, &d.join("cache")).unwrap(), a);
    }

    #[test]
    fn jpeg_and_png_both_load() {
        let d = dir("jpeg");
        // 一张 8×8 的灰色 JPEG（基线，单色），手写的最小文件。
        let jpeg = include_bytes!("../tests/data/gray8.jpg");
        let src = d.join("g.jpg");
        std::fs::write(&src, jpeg).unwrap();
        let (w, h, px) = decode(&src).unwrap();
        assert_eq!((w, h, px.len()), (8, 8, 8 * 8 * 4));
        let png = d.join("p.png");
        dot_png(&png, 4, 3);
        assert_eq!(decode(&png).unwrap().0, 4);
        assert!(decode(&d.join("missing.png")).is_err());
    }

    #[test]
    fn big_images_are_scaled_down() {
        let (w, h) = fit(4096, 1024);
        assert_eq!((w, h), (2048, 512));
        assert_eq!(fit(100, 50), (100, 50));
    }

    #[test]
    fn a_huge_radius_is_capped() {
        let d = dir("huge");
        let src = d.join("a.png");
        dot_png(&src, 6, 6);
        let start = std::time::Instant::now();
        blurred(&src, 1e9, &d.join("cache")).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
}

#[cfg(test)]
mod wash_tests {
    use super::*;

    /// 晕染还没做好：先用配色自己的背景；做好之后换上图（界面重做审查 I5）。
    #[test]
    fn wash_waits_for_the_background_thread() {
        let cache = std::env::temp_dir().join(format!("berth-wash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let cfg = berth_theme::AppearanceConfig {
            style: Some("水墨".into()),
            theme: Some("靛青·海棠".into()),
            ..Default::default()
        };
        let r = berth_theme::resolve(&cfg, None, berth_theme::Os::MacOs).0;
        assert_eq!(style_backdrop(&r, &cache), r.theme.backdrop);
        let t = wash_target(&r, &cache);
        make_wash(&t).unwrap();
        assert!(matches!(
            style_backdrop(&r, &cache),
            berth_theme::Backdrop::Image { path, .. } if path == t.path
        ));
        // 没有留下半截的临时文件。
        let left: Vec<_> = std::fs::read_dir(t.path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        let _ = std::fs::remove_dir_all(&cache);
    }
}
