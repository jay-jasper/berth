//! 把取到的图片字节解码成纹理用的像素（S4c 计划 3）。图片来自 pane 里的程序，不可信：
//! 尺寸先核对、解码有内存上限，解不开返回错误，不 panic。

use std::io::Cursor;

use berth_render::images::DecodedImage;
use berth_ui_model::images::{MAX_IMAGE_BYTES, RawImage};
use term_proto::msg::ImageFormat;

/// 解码成预乘的 RGBA8；边长超过 `max_side` 的按整数倍缩小。
pub fn decode(raw: RawImage, max_side: u32) -> Result<DecodedImage, String> {
    let (w, h) = (raw.width, raw.height);
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0 || pixels > MAX_IMAGE_BYTES / 4 {
        return Err(format!("{w}x{h} is out of range"));
    }
    let pixels = pixels as usize;
    let (channels, data) = match raw.format {
        ImageFormat::Missing => return Err("no data".into()),
        ImageFormat::Rgb => (3, raw.bytes),
        ImageFormat::Rgba => (4, raw.bytes),
        ImageFormat::Png => decode_png(&raw.bytes, w, h)?,
    };
    if data.len() != pixels * channels {
        return Err(format!("{} bytes for {w}x{h}", data.len()));
    }
    let mut rgba = Vec::with_capacity(pixels * 4);
    for p in data.chunks_exact(channels) {
        let (rgb, a) = match *p {
            [l] => ([l; 3], 255),
            [l, a] => ([l; 3], a),
            [r, g, b] => ([r, g, b], 255),
            [r, g, b, a] => ([r, g, b], a),
            _ => unreachable!("1 to 4 channels"),
        };
        let [r, g, b] = rgb.map(|c| ((u16::from(c) * u16::from(a) + 127) / 255) as u8);
        rgba.extend([r, g, b, a]);
    }
    let factor = w.max(h).div_ceil(max_side.max(1));
    let (width, height, rgba) = shrink(w, h, rgba, factor);
    Ok(DecodedImage {
        width,
        height,
        source: (w, h),
        rgba,
    })
}

/// 通道数（1–4）与 8 位的像素。
fn decode_png(bytes: &[u8], w: u32, h: u32) -> Result<(usize, Vec<u8>), String> {
    let limits = png::Limits {
        bytes: MAX_IMAGE_BYTES as usize,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    if reader.info().size() != (w, h) {
        return Err("size differs from the header".into());
    }
    // 宽高已经限过，这里最多 64 MiB。
    let size = reader.output_buffer_size().ok_or("too large")?;
    let mut data = vec![0; size];
    let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
    data.truncate(info.buffer_size());
    Ok((info.color_type.samples(), data))
}

/// 每 `n`×`n` 个像素取平均（右边、底边不足的按实际个数）。
fn shrink(w: u32, h: u32, rgba: Vec<u8>, n: u32) -> (u32, u32, Vec<u8>) {
    if n <= 1 {
        return (w, h, rgba);
    }
    let (nw, nh) = (w.div_ceil(n), h.div_ceil(n));
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh {
        for x in 0..nw {
            let (mut sum, mut count) = ([0u32; 4], 0);
            for sy in y * n..((y + 1) * n).min(h) {
                for sx in x * n..((x + 1) * n).min(w) {
                    let at = (sy as usize * w as usize + sx as usize) * 4;
                    for (s, v) in sum.iter_mut().zip(&rgba[at..at + 4]) {
                        *s += u32::from(*v);
                    }
                    count += 1;
                }
            }
            out.extend(sum.map(|s| (s / count) as u8));
        }
    }
    (nw, nh, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(format: ImageFormat, width: u32, height: u32, bytes: &[u8]) -> RawImage {
        RawImage {
            handle: 1,
            format,
            width,
            height,
            bytes: bytes.to_vec(),
        }
    }

    fn png_of(color: png::ColorType, depth: png::BitDepth, w: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, 1);
        e.set_color(color);
        e.set_depth(depth);
        if color == png::ColorType::Indexed {
            e.set_palette(vec![1, 2, 3, 200, 100, 50]);
            e.set_trns(vec![255, 0]);
        }
        e.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    #[test]
    fn every_format_becomes_premultiplied_rgba() {
        let ok = |r| decode(r, 8192).unwrap().rgba;
        assert_eq!(ok(raw(ImageFormat::Rgb, 1, 1, &[1, 2, 3])), [1, 2, 3, 255]);
        let half = ok(raw(ImageFormat::Rgba, 1, 1, &[200, 100, 0, 128]));
        assert_eq!(half, [100, 50, 0, 128]);
        use png::{BitDepth as D, ColorType as C};
        for (color, depth, data, want) in [
            (C::Rgb, D::Eight, &[9u8, 8, 7][..], [9, 8, 7, 255]),
            (C::Rgba, D::Eight, &[9, 8, 7, 0], [0, 0, 0, 0]),
            (C::Grayscale, D::Eight, &[40], [40, 40, 40, 255]),
            (C::Grayscale, D::One, &[0x80], [255, 255, 255, 255]),
            (C::GrayscaleAlpha, D::Eight, &[40, 255], [40, 40, 40, 255]),
            (C::Rgb, D::Sixteen, &[9, 0, 8, 0, 7, 0], [9, 8, 7, 255]),
            (C::Indexed, D::Eight, &[0], [1, 2, 3, 255]),
            (C::Indexed, D::Eight, &[1], [0, 0, 0, 0]),
        ] {
            let png = png_of(color, depth, 1, data);
            let got = ok(raw(ImageFormat::Png, 1, 1, &png));
            assert_eq!(got, want, "{color:?} {depth:?}");
        }
    }

    #[test]
    fn bad_images_are_errors() {
        let good = png_of(png::ColorType::Rgb, png::BitDepth::Eight, 2, &[1; 6]);
        let bad = |r| decode(r, 8192).is_err();
        assert!(bad(raw(ImageFormat::Png, 2, 1, &good[..good.len() / 2])));
        assert!(bad(raw(ImageFormat::Png, 3, 1, &good)));
        assert!(bad(raw(ImageFormat::Png, 2, 1, b"not a png")));
        assert!(bad(raw(ImageFormat::Rgb, 2, 1, &[0; 5])));
        assert!(bad(raw(ImageFormat::Rgb, 0, 1, &[])));
        assert!(bad(raw(ImageFormat::Rgb, u32::MAX, u32::MAX, &[])));
        assert!(bad(raw(ImageFormat::Missing, 1, 1, &[0; 4])));
    }

    #[test]
    fn oversized_images_shrink_by_a_whole_factor() {
        let d = decode(
            raw(
                ImageFormat::Rgb,
                5,
                1,
                &[10, 0, 0, 30, 0, 0, 50, 0, 0, 70, 0, 0, 90, 0, 0],
            ),
            4,
        );
        let d = d.unwrap();
        assert_eq!((d.width, d.height, d.source), (3, 1, (5, 1)));
        assert_eq!(d.rgba, [20, 0, 0, 255, 60, 0, 0, 255, 90, 0, 0, 255]);
    }
}
