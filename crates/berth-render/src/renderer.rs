//! 渲染器：把 `RenderGrid` 画进一个 `FrameTarget`（docs/05 第 2 节，P0a 形态）。
//!
//! 一条管线：先清成主题背景色，再按「背景矩形 → 字形矩形」画实例（见 `batch`），一次 draw。
//! 有终端图片时分成几次，图片按层插在中间（见 `images`），只换绑定组。
//! 图集写满时整张清空，重建本帧一次。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use term_core::graphics::ImagePlacement;
use term_core::{MAX_COLS, MAX_ROWS, RenderGrid};

use crate::atlas::GlyphAtlas;
use crate::batch::{
    Decor, GlyphLookup, Instance, PlacedGlyph, PreeditOverlay, Sections, build_instances_decor,
    solid,
};
use crate::font::{
    CellMetrics, FontBackend, FontError, FontFile, FontId, FontQuery, FontStyle, GlyphFormat,
    GlyphId,
};
use crate::gpu::GpuContext;
use crate::images::{Draw, ImageTextures, Layers, build_images};
use crate::palette::Theme;
use crate::shape::{Shaper, compose, shrink, tinted};
use crate::sink::FrameTarget;
use crate::sprite::sprite;

/// 没有焦点的一栏盖上多浓的背景色：约三成。
const DIM_ALPHA: u8 = 77;

/// 没选中的栏压暗多少（0–0.6）→ 盖上去的背景色的不透明度。
pub fn dim_alpha(dim: f32) -> u8 {
    if dim.is_nan() {
        return DIM_ALPHA;
    }
    (dim.clamp(0.0, 0.6) * 255.0).round() as u8
}

#[derive(Clone, Debug)]
pub struct RendererConfig {
    pub families: Vec<String>,
    pub size_pt: f32,
    pub theme: Theme,
    pub atlas_size: u32,
    /// 行高倍数（1.0–1.6）。
    pub line_height: f32,
    /// 没选中的栏压暗多少（0–0.6）。
    pub dim: f32,
}

impl RendererConfig {
    /// 14 pt、默认主题、1024² 的图集。
    pub fn with_families(families: Vec<String>) -> RendererConfig {
        RendererConfig {
            families,
            size_pt: 14.0,
            theme: Theme::default(),
            atlas_size: 1024,
            line_height: 1.0,
            dim: 0.3,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    viewport: [f32; 2],
    atlas: [f32; 2],
    srgb: u32,
    pad: [u32; 3],
}

struct Fonts {
    backend: Box<dyn FontBackend>,
    base: FontId,
    /// 粗体、斜体、粗斜体；后两个旁边记着是不是真的斜体（没有的用正体切斜）。
    bold: FontId,
    italic: (FontId, bool),
    bold_italic: (FontId, bool),
    shaper: Shaper,
    size_px: f32,
    cell: CellMetrics,
}

impl Fonts {
    fn resolve(
        backend: Box<dyn FontBackend>,
        cfg: &RendererConfig,
        scale: f64,
    ) -> Result<Fonts, FontError> {
        let mut fonts = Fonts {
            backend,
            base: FontId(0),
            bold: FontId(0),
            italic: (FontId(0), false),
            bold_italic: (FontId(0), false),
            shaper: Shaper::default(),
            size_px: 0.0,
            cell: CellMetrics {
                width: 1,
                height: 1,
                baseline: 0,
            },
        };
        fonts.rescale(cfg, scale)?;
        Ok(fonts)
    }

    fn rescale(&mut self, cfg: &RendererConfig, scale: f64) -> Result<(), FontError> {
        let query = FontQuery {
            families: cfg.families.clone(),
            size_px: cfg.size_pt * scale as f32,
        };
        self.base = self.backend.resolve(&query)?;
        self.size_px = query.size_px;
        self.bold = self.backend.styled(self.base, FontStyle::Bold);
        let italic = self.backend.styled(self.base, FontStyle::Italic);
        self.italic = (italic, italic != self.base);
        let both = self.backend.styled(self.base, FontStyle::BoldItalic);
        // 没有粗斜体：宁可要真的粗体、切斜，不要细的斜体。
        self.bold_italic = match both != self.base && both != self.bold && both != italic {
            true => (both, true),
            false => (self.bold, false),
        };
        self.cell =
            crate::font::with_line_height(self.backend.metrics(self.base).cell(), cfg.line_height);
        Ok(())
    }
}

impl Fonts {
    fn styled(&self, style: FontStyle) -> (FontId, bool) {
        match style {
            FontStyle::Regular => (self.base, false),
            FontStyle::Bold => (self.bold, false),
            FontStyle::Italic => self.italic,
            FontStyle::BoldItalic => self.bold_italic,
        }
    }
}

/// 字形缓存：单个码点按 `char` 查（每格每帧不分配）；簇和几格合起来的按文字、样式、是否合起来查。
#[derive(Default)]
struct GlyphCache {
    chars: HashMap<(char, FontStyle), Option<PlacedGlyph>>,
    texts: HashMap<(String, FontStyle, bool), Option<PlacedGlyph>>,
}

impl GlyphCache {
    fn len(&self) -> usize {
        self.chars.len() + self.texts.len()
    }

    fn clear(&mut self) {
        self.chars.clear();
        self.texts.clear();
    }

    /// 忘掉「没有这个字形」的记录。
    fn forget_missing(&mut self) {
        self.chars.retain(|_, g| g.is_some());
        self.texts.retain(|_, g| g.is_some());
    }
}

/// 字形查找：sprite → 本字体 → 回退字体；结果进缓存，写满图集时记下标志（不缓存）。
struct Lookup<'a> {
    fonts: &'a mut Fonts,
    atlas: &'a mut GlyphAtlas,
    cache: &'a mut GlyphCache,
    queue: &'a wgpu::Queue,
    overflow: bool,
    give_up: bool,
    /// 塑形到这时为止；过了的先画第一个码点（`late`），下一帧接着补。
    deadline: Instant,
    late: bool,
}

/// 一张位图，和它是不是真的斜体。
type Raster = (crate::font::RasterGlyph, bool);

impl Lookup<'_> {
    /// 单个码点。
    fn raster(&mut self, c: char, style: FontStyle) -> Option<Raster> {
        if let Some(s) = sprite(c, self.fonts.cell) {
            return Some((s, false));
        }
        let f = &mut *self.fonts;
        let (font, slanted) = f.styled(style);
        let (font, index, slanted) = match f.backend.glyph_index(font, c) {
            Some(i) => (font, i, slanted),
            None => {
                // 按样式字体找回退：粗体的中文也要粗的；格子尺寸仍按 base 算。
                let fb = f.backend.fallback_for(font, c)?;
                (fb, f.backend.glyph_index(fb, c)?, false)
            }
        };
        match f.backend.rasterize(GlyphId { font, index }) {
            Ok(r) => Some((r, slanted)),
            Err(e) => {
                log::debug!("rasterize {c:?}: {e}");
                None
            }
        }
    }

    /// 几个码点的一簇：找一个能画全它的字体，塑形，合成一张。`single`：必须是一个字形（几格合起来的，
    /// 字体不认识这个组合时会给出几个并排的，那就各格各画）。
    fn cluster(&mut self, text: &str, style: FontStyle, single: bool) -> Option<Raster> {
        // 同一个字体文件可能有好几个编号（每个回退的字各开一次）：按文件认，不重复试。
        let mut tried = Vec::new();
        // VS16 要彩色的：emoji 字体排前面。
        if text.contains('\u{fe0f}')
            && let Some(emoji) = self.fonts.backend.fallback_for(self.fonts.base, '😀')
            && let Some(g) = self.shaped(text, emoji, single, &mut tried)
        {
            return Some((g, false));
        }
        let (own, slanted) = self.fonts.styled(style);
        if let Some(g) = self.shaped(text, own, single, &mut tried) {
            return Some((g, slanted));
        }
        // 再按簇里各个字的回退字体试；变体选择符、ZWJ 自己不是字。找回退字体不便宜，用到才找。
        let ignorable = |c: char| matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}');
        for c in text.chars().filter(|c| !ignorable(*c)) {
            if let Some(font) = self.fonts.backend.fallback_for(own, c)
                && let Some(g) = self.shaped(text, font, single, &mut tried)
            {
                return Some((g, false));
            }
        }
        None
    }

    fn shaped(
        &mut self,
        text: &str,
        font: FontId,
        single: bool,
        tried: &mut Vec<FontFile>,
    ) -> Option<crate::font::RasterGlyph> {
        /// 一格最多画几个字形：叠一堆记号的（zalgo）只画前几个。
        const MAX_PARTS: usize = 6;
        let f = &mut *self.fonts;
        let file = f.backend.file(font)?;
        if tried.contains(&file) {
            return None;
        }
        let glyphs = f.shaper.shape(&file, f.size_px, text);
        tried.push(file);
        let mut parts = Vec::new();
        for g in glyphs?.iter() {
            let index = g.index;
            match f.backend.rasterize(GlyphId { font, index }) {
                Ok(r) if r.pixels.iter().any(|p| *p > 0) => parts.push((r, g.x, g.y)),
                Ok(_) => {}
                Err(e) => log::debug!("rasterize {text:?}: {e}"),
            }
            if single && parts.len() > 1 {
                return None;
            }
            if parts.len() == MAX_PARTS {
                break;
            }
        }
        let (h, base) = (f.cell.height as i32, f.cell.baseline as i32);
        let limit = (h - base + h / 2, base + h / 2, 4 * f.cell.width as i32);
        let whole = compose(&parts, limit)?;
        // 只对本来是文字符号、加了 VS16 的：黑心（🖤）这些本来就该是黑的。
        let symbol = text.contains('\u{fe0f}') && text.starts_with(|c| c < '\u{10000}');
        Some(if symbol { tinted(whole) } else { whole })
    }

    fn place(&mut self, raster: Option<Raster>) -> Result<Option<PlacedGlyph>, ()> {
        let Some((r, slanted)) = raster.filter(|(r, _)| r.width > 0 && r.height > 0) else {
            return Ok(None);
        };
        let cell = self.fonts.cell;
        let r = shrink(r, (2 * cell.width, cell.height));
        let Some(uv) = self.atlas.insert(self.queue, &r) else {
            // 图集到顶了、刚清过：这个字先不画，记下来，别每一帧都清空重来。
            if self.give_up {
                return Ok(None);
            }
            self.overflow = true;
            return Err(());
        };
        Ok(Some(PlacedGlyph {
            uv,
            left: r.left,
            top: r.top,
            width: r.width,
            height: r.height,
            color: r.format == GlyphFormat::Color,
            slanted,
        }))
    }

    fn cached(
        &mut self,
        text: &str,
        style: FontStyle,
        joined: bool,
        raster: impl FnOnce(&mut Self) -> Option<Raster>,
    ) -> Option<PlacedGlyph> {
        let mut chars = text.chars();
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) if !joined => Some(c),
            _ => None,
        };
        let hit = match single {
            Some(c) => self.cache.chars.get(&(c, style)),
            None => self.cache.texts.get(&(text.to_owned(), style, joined)),
        };
        if let Some(hit) = hit {
            return *hit;
        }
        // 已经写满、这一遍要重来：后面的不用白画。
        if self.overflow {
            return None;
        }
        let costly = joined || text.chars().nth(1).is_some();
        if costly && Instant::now() >= self.deadline {
            self.late = true;
            let mut first = text.chars();
            first.next();
            let first = &text[..text.len() - first.as_str().len()];
            return if joined {
                None
            } else {
                self.lookup(first, style)
            };
        }
        let raster = raster(self);
        let placed = self.place(raster).ok()?;
        match single {
            Some(c) => self.cache.chars.insert((c, style), placed),
            None => self
                .cache
                .texts
                .insert((text.to_owned(), style, joined), placed),
        };
        placed
    }
}

impl GlyphLookup for Lookup<'_> {
    fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph> {
        self.cached(text, style, false, |l| {
            let mut chars = text.chars();
            let first = chars.next()?;
            let whole = match chars.next() {
                Some(_) => l.cluster(text, style, false),
                None => None,
            };
            whole.or_else(|| l.raster(first, style))
        })
    }

    fn lookup_joined(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph> {
        self.cached(text, style, true, |l| l.cluster(text, style, true))
    }
}

pub struct Renderer {
    gpu: Rc<GpuContext>,
    cfg: RendererConfig,
    scale: f64,
    fonts: Fonts,
    atlas: GlyphAtlas,
    cache: GlyphCache,
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    uniform: wgpu::Buffer,
    bind_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// 图片要缩放，用线性的。
    image_sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    /// 图集已经长到设备上限仍装不下一帧时只警告一次。
    warned_full: bool,
    /// 见 `Lookup::give_up`；上次因为写满清空图集是什么时候。
    give_up: bool,
    cleared: Option<Instant>,
    /// 见 `Lookup::deadline`、`unfinished`。
    deadline: Instant,
    unfinished: bool,
    vertices: Option<(wgpu::Buffer, u64)>,
    instances: Vec<Instance>,
    sections: Sections,
    /// 这一帧的光标形状与整屏反显（`render_decor` 设）。
    decor: Decor,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    atlas: &GlyphAtlas,
    color: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("berth grid"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(atlas.gray_view()),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(color),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// sRGB 编码的分量（0–255）→ 线性。
fn srgb_to_linear(c: u8) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

impl Renderer {
    pub fn new(
        gpu: Rc<GpuContext>,
        fonts: Box<dyn FontBackend>,
        cfg: RendererConfig,
        scale: f64,
    ) -> Result<Renderer, FontError> {
        let fonts = Fonts::resolve(fonts, &cfg, scale)?;
        let device = &gpu.device;
        let atlas = GlyphAtlas::new(device, cfg.atlas_size);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("berth grid shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("berth grid"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("berth grid globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("berth atlas"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("berth image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let bind_group = bind_group(device, &bgl, &uniform, &atlas, atlas.color_view(), &sampler);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("berth grid"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        Ok(Renderer {
            cfg,
            scale,
            fonts,
            atlas,
            cache: GlyphCache::default(),
            module,
            layout,
            pipelines: HashMap::new(),
            uniform,
            bind_layout: bgl,
            sampler,
            image_sampler,
            bind_group,
            warned_full: false,
            give_up: false,
            cleared: None,
            deadline: Instant::now(),
            unfinished: false,
            vertices: None,
            instances: Vec::new(),
            sections: Sections::default(),
            decor: Decor::default(),
            gpu,
        })
    }

    /// 缩放变了才重新解析字体并清空图集；没变时什么也不做。
    /// 换主题（程序改了颜色时窗口每帧给一份盖过的）；没变就什么都不做。
    pub fn set_theme(&mut self, theme: &Theme) {
        if self.cfg.theme != *theme {
            self.cfg.theme = theme.clone();
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.cfg.theme
    }

    pub fn set_scale(&mut self, scale: f64) -> Result<(), FontError> {
        if (scale - self.scale).abs() < 1e-9 {
            return Ok(());
        }
        let result = self.fonts.rescale(&self.cfg, scale);
        if result.is_err() {
            // 回到原来的字体；缩放照新的记下，不每帧重试（同 set_chrome）。
            let _ = self.fonts.rescale(&self.cfg, self.scale);
        }
        self.scale = scale;
        self.atlas.clear();
        self.cache.clear();
        result
    }

    /// 换行高与压暗程度（外观）；行高变了重新算格子并清空图集。
    pub fn set_chrome(&mut self, line_height: f32, dim: f32) -> Result<(), FontError> {
        self.cfg.dim = dim;
        if (self.cfg.line_height - line_height).abs() < 1e-6 {
            return Ok(());
        }
        let cfg = RendererConfig {
            line_height,
            ..self.cfg.clone()
        };
        let result = self.fonts.rescale(&cfg, self.scale);
        if result.is_err() {
            // 回到原来的字体；行高照新的记下，不每帧重试。
            let _ = self.fonts.rescale(&self.cfg, self.scale);
        }
        self.cfg = cfg;
        self.atlas.clear();
        self.cache.clear();
        result
    }

    /// 换字体或字号；没变时什么都不做。出错时还是原来的。
    pub fn set_font(&mut self, families: &[String], size_pt: f32) -> Result<(), FontError> {
        if self.cfg.families == families && self.cfg.size_pt == size_pt {
            return Ok(());
        }
        let cfg = RendererConfig {
            families: families.to_vec(),
            size_pt,
            ..self.cfg.clone()
        };
        if let Err(e) = self.fonts.rescale(&cfg, self.scale) {
            self.fonts.rescale(&self.cfg, self.scale)?;
            return Err(e);
        }
        self.cfg = cfg;
        self.atlas.clear();
        self.cache.clear();
        Ok(())
    }

    pub fn cell(&self) -> CellMetrics {
        self.fonts.cell
    }

    /// 给定像素尺寸能放下的行列数：向下取整，至少 1×1，分别不超过 MAX_COLS / MAX_ROWS。
    pub fn grid_size(&self, size_px: (u32, u32)) -> (u16, u16) {
        let cell = self.fonts.cell;
        let cols = (size_px.0 / cell.width).clamp(1, u32::from(MAX_COLS));
        let rows = (size_px.1 / cell.height).clamp(1, u32::from(MAX_ROWS));
        (cols as u16, rows as u16)
    }

    fn pipeline(&mut self, format: wgpu::TextureFormat) -> &wgpu::RenderPipeline {
        let (device, module, layout) = (&self.gpu.device, &self.module, &self.layout);
        self.pipelines.entry(format).or_insert_with(|| {
            let attributes = wgpu::vertex_attr_array![
                0 => Float32x4,
                1 => Float32x4,
                2 => Unorm8x4,
                3 => Uint32
            ];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("berth grid"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: size_of::<Instance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &attributes,
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        })
    }

    /// 重建实例；返回图集是否写满过。
    fn build(&mut self, grid: &RenderGrid, overlay: Option<&PreeditOverlay>) -> bool {
        self.instances.clear();
        let mut lookup = Lookup {
            fonts: &mut self.fonts,
            atlas: &mut self.atlas,
            cache: &mut self.cache,
            queue: &self.gpu.queue,
            overflow: false,
            give_up: self.give_up,
            deadline: self.deadline,
            late: false,
        };
        let cell = lookup.fonts.cell;
        self.sections = build_instances_decor(
            grid,
            cell,
            &self.cfg.theme,
            self.decor.clone(),
            &mut lookup,
            overlay,
            &mut self.instances,
        );
        self.unfinished = lookup.late;
        lookup.overflow
    }

    fn build_what_fits(&mut self, grid: &RenderGrid, overlay: Option<&PreeditOverlay>) {
        self.give_up = true;
        self.build(grid, overlay);
        self.give_up = false;
    }

    /// 图集写满：先清空重建；一帧仍装不下就把图集翻倍（不超过设备上限）再建。到了上限还装不下的字不画，
    /// 隔一阵才再清空一次：不然内容不变也会每一帧都从头画一遍，窗口就卡住了。
    fn build_with_room(&mut self, grid: &RenderGrid, overlay: Option<&PreeditOverlay>) {
        const AGAIN: Duration = Duration::from_secs(2);
        /// 「没有这个字形」的记录不占图集，不会随清空丢掉：太多了就忘掉。
        const MAX_CACHED: usize = 100_000;
        if self.cache.len() > MAX_CACHED {
            self.cache.forget_missing();
        }
        /// 一帧最多花多久塑形。
        const SHAPING: Duration = Duration::from_millis(8);
        self.deadline = Instant::now() + SHAPING;
        if !self.build(grid, overlay) {
            return;
        }
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        let recent = self.cleared.is_some_and(|at| at.elapsed() < AGAIN);
        if self.atlas.size() >= max && recent {
            return self.build_what_fits(grid, overlay);
        }
        self.cleared = Some(Instant::now());
        self.atlas.clear();
        self.cache.clear();
        while self.build(grid, overlay) {
            let size = self.atlas.size();
            if size >= max {
                if !self.warned_full {
                    log::warn!(
                        "glyph atlas at the device limit ({max}²) cannot hold one frame; some glyphs are missing"
                    );
                    self.warned_full = true;
                }
                return self.build_what_fits(grid, overlay);
            }
            self.atlas.resize(&self.gpu.device, (size * 2).min(max));
            self.cache.clear();
            self.bind_group = bind_group(
                &self.gpu.device,
                &self.bind_layout,
                &self.uniform,
                &self.atlas,
                self.atlas.color_view(),
                &self.sampler,
            );
        }
    }

    /// 上一帧还有几个码点的字没来得及画全（先画了第一个码点）：调用方该再要一帧。
    pub fn unfinished(&self) -> bool {
        self.unfinished
    }

    /// 把网格画进 `target`（先清成主题背景色）；返回待提交的命令。
    pub fn render(&mut self, grid: &RenderGrid, target: &FrameTarget) -> wgpu::CommandBuffer {
        self.render_with(grid, None, target)
    }

    /// 同 `render`，另画输入法预编辑覆盖层。
    pub fn render_with(
        &mut self,
        grid: &RenderGrid,
        overlay: Option<&PreeditOverlay>,
        target: &FrameTarget,
    ) -> wgpu::CommandBuffer {
        self.render_decor(grid, overlay, Decor::default(), target)
    }

    /// 同 `render_with`，另给光标的形状与整屏反显。
    pub fn render_decor(
        &mut self,
        grid: &RenderGrid,
        overlay: Option<&PreeditOverlay>,
        decor: Decor,
        target: &FrameTarget,
    ) -> wgpu::CommandBuffer {
        self.render_images(grid, overlay, decor, None, target)
    }

    /// 同 `render_decor`，另画终端图片：`images` 是纹理与放置（按画的顺序排好）。
    pub fn render_images(
        &mut self,
        grid: &RenderGrid,
        overlay: Option<&PreeditOverlay>,
        decor: Decor,
        images: Option<(&mut ImageTextures, &[ImagePlacement])>,
        target: &FrameTarget,
    ) -> wgpu::CommandBuffer {
        self.decor = decor;
        self.build_with_room(grid, overlay);
        let text_end = self.instances.len() as u32;
        let mut bind_groups = HashMap::new();
        let mut layers = Layers::default();
        if let Some((textures, placements)) = images {
            layers = build_images(
                placements,
                textures,
                (grid.cols, grid.rows),
                self.fonts.cell,
                self.atlas.size() as f32,
                &mut self.instances,
            );
            for handle in layers.iter().flatten().filter_map(|d| d.image) {
                if let Some(view) = textures.view(handle) {
                    bind_groups.entry(handle).or_insert_with(|| {
                        bind_group(
                            &self.gpu.device,
                            &self.bind_layout,
                            &self.uniform,
                            &self.atlas,
                            view,
                            &self.image_sampler,
                        )
                    });
                }
            }
        }
        let mut draws = self.draws(layers, text_end);
        if self.decor.dimmed {
            // 最后画：文字与图片都盖住。盖的是背景色，深色、浅色主题都是往背景靠。
            let [r, g, b, _] = self.cfg.theme.bg;
            let (w, h) = (target.size_px.0 as f32, target.size_px.1 as f32);
            draws.push(Draw {
                image: None,
                first: self.instances.len() as u32,
                count: 1,
            });
            self.instances
                .push(solid(0.0, 0.0, w, h, [r, g, b, dim_alpha(self.cfg.dim)]));
        }
        let srgb = target.format.is_srgb();
        let globals = Globals {
            viewport: [target.size_px.0 as f32, target.size_px.1 as f32],
            atlas: [self.atlas.size() as f32; 2],
            srgb: u32::from(srgb),
            pad: [0; 3],
        };
        self.gpu
            .queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&globals));
        let bytes: &[u8] = bytemuck::cast_slice(&self.instances);
        if !bytes.is_empty() {
            let needed = bytes.len() as u64;
            if self.vertices.as_ref().is_none_or(|(_, cap)| *cap < needed) {
                let capacity = needed.next_power_of_two();
                let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("berth grid instances"),
                    size: capacity,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.vertices = Some((buffer, capacity));
            }
            let (buffer, _) = self.vertices.as_ref().expect("vertex buffer");
            self.gpu.queue.write_buffer(buffer, 0, bytes);
        }
        let bg = self.cfg.theme.bg;
        let channel = |c: u8| {
            if srgb {
                srgb_to_linear(c)
            } else {
                f64::from(c) / 255.0
            }
        };
        // 表面是预乘透明度的（窗口半透明时底色带透明度）：颜色先乘上透明度。
        let a = f64::from(self.cfg.theme.clear_alpha) / 255.0;
        let clear = wgpu::Color {
            r: channel(bg[0]) * a,
            g: channel(bg[1]) * a,
            b: channel(bg[2]) * a,
            a,
        };
        self.pipeline(target.format);
        let pipeline = &self.pipelines[&target.format];
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("berth grid"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("berth grid"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let (Some((buffer, _)), false) = (&self.vertices, draws.is_empty()) {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                for d in &draws {
                    let group = d.image.and_then(|h| bind_groups.get(&h));
                    pass.set_bind_group(0, group.unwrap_or(&self.bind_group), &[]);
                    pass.draw(0..4, d.first..d.first + d.count);
                }
            }
        }
        encoder.finish()
    }

    /// 一帧的 draw，按顺序：最底层的图、背景、文字下面的图、文字、上面的图、预编辑。没有图片时只有一次。
    fn draws(&self, [under, below, above]: Layers, end: u32) -> Vec<Draw> {
        let grid = |first: u32, last: u32| Draw {
            image: None,
            first,
            count: last - first,
        };
        let Sections { backgrounds, text } = self.sections;
        let mut out = under;
        out.push(grid(0, backgrounds));
        out.extend(below);
        out.push(grid(backgrounds, text));
        out.extend(above);
        out.push(grid(text, end));
        // 挨着的、同一张纹理的并成一次。
        out.retain(|d| d.count > 0);
        out.dedup_by(|b, a| {
            let joined = a.image == b.image && a.first + a.count == b.first;
            if joined {
                a.count += b.count;
            }
            joined
        });
        out
    }
}

#[cfg(test)]
mod dim_tests {
    #[test]
    fn dim_maps_to_alpha() {
        assert_eq!(super::dim_alpha(0.0), 0);
        assert_eq!(super::dim_alpha(0.3), 77);
        assert_eq!(super::dim_alpha(5.0), 153);
    }
}
