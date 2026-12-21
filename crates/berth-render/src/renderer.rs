//! 渲染器：把 `RenderGrid` 画进一个 `FrameTarget`（docs/05 第 2 节，P0a 形态）。
//!
//! 一条管线：先清成主题背景色，再按「背景矩形 → 字形矩形」画实例（见 `batch`），一次 draw。
//! 有终端图片时分成几次，图片按层插在中间（见 `images`），只换绑定组。
//! 图集写满时整张清空，重建本帧一次。

use std::collections::HashMap;
use std::rc::Rc;

use term_core::graphics::ImagePlacement;
use term_core::{MAX_COLS, MAX_ROWS, RenderGrid};

use crate::atlas::GlyphAtlas;
use crate::batch::{
    Decor, GlyphLookup, Instance, PlacedGlyph, PreeditOverlay, Sections, build_instances_decor,
    solid,
};
use crate::font::{
    CellMetrics, FontBackend, FontError, FontId, FontQuery, FontStyle, GlyphFormat, GlyphId,
};
use crate::gpu::GpuContext;
use crate::images::{Draw, ImageTextures, Layers, build_images};
use crate::palette::Theme;
use crate::sink::FrameTarget;
use crate::sprite::sprite;

/// 没有焦点的一栏盖上多浓的背景色：约三成。
const DIM_ALPHA: u8 = 77;

#[derive(Clone, Debug)]
pub struct RendererConfig {
    pub families: Vec<String>,
    pub size_pt: f32,
    pub theme: Theme,
    pub atlas_size: u32,
}

impl RendererConfig {
    /// 14 pt、默认主题、1024² 的图集。
    pub fn with_families(families: Vec<String>) -> RendererConfig {
        RendererConfig {
            families,
            size_pt: 14.0,
            theme: Theme::default(),
            atlas_size: 1024,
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
    bold: FontId,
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
        self.bold = self.backend.styled(self.base, FontStyle::Bold);
        self.cell = self.backend.metrics(self.base).cell();
        Ok(())
    }
}

type GlyphCache = HashMap<(String, FontStyle), Option<PlacedGlyph>>;

/// 字形查找：sprite → 本字体 → 回退字体；结果进缓存，写满图集时记下标志（不缓存）。
struct Lookup<'a> {
    fonts: &'a mut Fonts,
    atlas: &'a mut GlyphAtlas,
    cache: &'a mut GlyphCache,
    queue: &'a wgpu::Queue,
    overflow: bool,
}

impl Lookup<'_> {
    fn raster(&mut self, c: char, style: FontStyle) -> Option<crate::font::RasterGlyph> {
        if let Some(s) = sprite(c, self.fonts.cell) {
            return Some(s);
        }
        let f = &mut *self.fonts;
        let font = if style == FontStyle::Bold {
            f.bold
        } else {
            f.base
        };
        let (font, index) = match f.backend.glyph_index(font, c) {
            Some(i) => (font, i),
            None => {
                let fb = f.backend.fallback_for(f.base, c)?;
                (fb, f.backend.glyph_index(fb, c)?)
            }
        };
        match f.backend.rasterize(GlyphId { font, index }) {
            Ok(r) => Some(r),
            Err(e) => {
                log::debug!("rasterize {c:?}: {e}");
                None
            }
        }
    }
}

impl GlyphLookup for Lookup<'_> {
    fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph> {
        let key = (text.to_owned(), style);
        if let Some(hit) = self.cache.get(&key) {
            return *hit;
        }
        let c = text.chars().next()?;
        let placed = match self.raster(c, style) {
            Some(r) if r.width > 0 && r.height > 0 => match self.atlas.insert(self.queue, &r) {
                Some(uv) => Some(PlacedGlyph {
                    uv,
                    left: r.left,
                    top: r.top,
                    width: r.width,
                    height: r.height,
                    color: r.format == GlyphFormat::Color,
                }),
                None => {
                    self.overflow = true;
                    return None;
                }
            },
            _ => None,
        };
        self.cache.insert(key, placed);
        placed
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
            cache: HashMap::new(),
            module,
            layout,
            pipelines: HashMap::new(),
            uniform,
            bind_layout: bgl,
            sampler,
            image_sampler,
            bind_group,
            warned_full: false,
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
        self.fonts.rescale(&self.cfg, scale)?;
        self.scale = scale;
        self.atlas.clear();
        self.cache.clear();
        Ok(())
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
        lookup.overflow
    }

    /// 图集写满：先清空重建；一帧仍装不下就把图集翻倍（不超过设备上限）再建。
    fn build_with_room(&mut self, grid: &RenderGrid, overlay: Option<&PreeditOverlay>) {
        if !self.build(grid, overlay) {
            return;
        }
        self.atlas.clear();
        self.cache.clear();
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        while self.build(grid, overlay) {
            let size = self.atlas.size();
            if size >= max {
                if !self.warned_full {
                    log::warn!(
                        "glyph atlas at the device limit ({max}²) cannot hold one frame; some glyphs are missing"
                    );
                    self.warned_full = true;
                }
                return;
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
                .push(solid(0.0, 0.0, w, h, [r, g, b, DIM_ALPHA]));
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
        let clear = wgpu::Color {
            r: channel(bg[0]),
            g: channel(bg[1]),
            b: channel(bg[2]),
            a: f64::from(bg[3]) / 255.0,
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
