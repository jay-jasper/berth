//! 字形图集：架子（shelf）装箱。每个矩形四周留 1 像素间隙，避免采样时串到邻居。

#[derive(Clone, Copy, Debug)]
struct Shelf {
    /// 架子顶边。
    y: u32,
    /// 架子高度（含上方 1 像素间隙）。
    height: u32,
    /// 已用到的最右像素（不含间隙）。
    end_x: u32,
}

pub struct ShelfPacker {
    width: u32,
    height: u32,
    shelves: Vec<Shelf>,
}

impl ShelfPacker {
    pub fn new(width: u32, height: u32) -> ShelfPacker {
        ShelfPacker {
            width,
            height,
            shelves: Vec::new(),
        }
    }

    /// 放一个 w×h 的矩形（四周各留 1 像素间隙）；返回左上角。放不下返回 None。
    ///
    /// 复用已有架子的条件：高度放得下，且不低于架子高度的一半（矮矩形不占高架子，避免浪费）。
    pub fn insert(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 {
            return Some((0, 0));
        }
        let need = h + 1;
        let (width, height) = (self.width, self.height);
        for shelf in &mut self.shelves {
            let x = shelf.end_x + 1;
            if need <= shelf.height && need * 2 > shelf.height && x + w < width {
                shelf.end_x = x + w;
                return Some((x, shelf.y + 1));
            }
        }
        let y = self.shelves.last().map_or(0, |s| s.y + s.height);
        if y + need >= height || 1 + w >= width {
            return None;
        }
        self.shelves.push(Shelf {
            y,
            height: need,
            end_x: 1 + w,
        });
        Some((1, y + 1))
    }

    pub fn clear(&mut self) {
        self.shelves.clear();
    }
}

use crate::font::{GlyphFormat, RasterGlyph};

/// 两张字形图集：R8 灰度覆盖率与 RGBA8 彩色（预乘、sRGB 编码）。写满时由渲染器整张清空重建。
pub struct GlyphAtlas {
    size: u32,
    gray: wgpu::Texture,
    color: wgpu::Texture,
    gray_view: wgpu::TextureView,
    color_view: wgpu::TextureView,
    gray_pack: ShelfPacker,
    color_pack: ShelfPacker,
}

fn atlas_texture(device: &wgpu::Device, size: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("berth glyph atlas"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

impl GlyphAtlas {
    pub fn new(device: &wgpu::Device, size: u32) -> GlyphAtlas {
        let gray = atlas_texture(device, size, wgpu::TextureFormat::R8Unorm);
        let color = atlas_texture(device, size, wgpu::TextureFormat::Rgba8Unorm);
        GlyphAtlas {
            size,
            gray_view: gray.create_view(&wgpu::TextureViewDescriptor::default()),
            color_view: color.create_view(&wgpu::TextureViewDescriptor::default()),
            gray,
            color,
            gray_pack: ShelfPacker::new(size, size),
            color_pack: ShelfPacker::new(size, size),
        }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn gray_view(&self) -> &wgpu::TextureView {
        &self.gray_view
    }

    pub fn color_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// 放进图集并上传；返回纹素矩形 (x0, y0, x1, y1)。放不下返回 None。
    pub fn insert(&mut self, queue: &wgpu::Queue, glyph: &RasterGlyph) -> Option<[f32; 4]> {
        let (pack, texture, bpp) = match glyph.format {
            GlyphFormat::Gray => (&mut self.gray_pack, &self.gray, 1),
            GlyphFormat::Color => (&mut self.color_pack, &self.color, 4),
        };
        let (x, y) = pack.insert(glyph.width, glyph.height)?;
        if glyph.width > 0 && glyph.height > 0 {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &glyph.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(glyph.width * bpp),
                    rows_per_image: Some(glyph.height),
                },
                wgpu::Extent3d {
                    width: glyph.width,
                    height: glyph.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        Some([
            x as f32,
            y as f32,
            (x + glyph.width) as f32,
            (y + glyph.height) as f32,
        ])
    }

    pub fn clear(&mut self) {
        self.gray_pack.clear();
        self.color_pack.clear();
    }

    /// 换成 `size × size` 的新纹理（内容清空）；调用方要重建引用旧纹理视图的 bind group。
    pub fn resize(&mut self, device: &wgpu::Device, size: u32) {
        *self = GlyphAtlas::new(device, size);
    }
}
