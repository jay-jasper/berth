//! 终端图片的纹理（S4c 计划 3）：几个窗口共用一份，按句柄找。

use std::collections::{HashMap, HashSet};

use term_core::graphics::ImagePlacement;

use crate::batch::{Instance, KIND_COLOR, solid};
use crate::font::CellMetrics;
use crate::gpu::GpuContext;

/// 低于它的图画在单元格的背景下面（kitty 的约定：INT32_MIN / 2）。
const UNDER_BACKGROUND: i32 = i32::MIN / 2;
const PLACEHOLDER: [u8; 4] = [110, 110, 110, 255];
const PLACEHOLDER_INSIDE: [u8; 4] = [60, 60, 60, 255];

/// 解码好的图：预乘 alpha、sRGB 编码的 RGBA8。可能比原图小（缩到设备放得下）。
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    /// 原图的大小：放置的源矩形按它算。
    pub source: (u32, u32),
    pub rgba: Vec<u8>,
}

enum Slot {
    Texture {
        view: wgpu::TextureView,
        source: (u32, u32),
        /// 一个纹素是原图的几个像素（缩小过的大于 1）。
        texel: (f32, f32),
        bytes: u64,
        used: u64,
    },
    /// 解不开。
    Bad,
    /// 看得见的图已经占满了；它要这么多字节。
    Full(u64),
}

pub struct ImageTextures {
    slots: HashMap<u64, Slot>,
    bytes: u64,
    limit: u64,
    clock: u64,
}

impl ImageTextures {
    /// `limit`：纹理总共多少字节。
    pub fn new(limit: u64) -> ImageTextures {
        ImageTextures {
            slots: HashMap::new(),
            bytes: 0,
            limit,
            clock: 0,
        }
    }

    /// 处理过了（包括画成占位的）：不用再取。
    pub fn contains(&self, handle: u64) -> bool {
        self.slots.contains_key(&handle)
    }

    /// 有真的图可画。
    pub fn drawable(&self, handle: u64) -> bool {
        matches!(self.slots.get(&handle), Some(Slot::Texture { .. }))
    }

    /// 换了连接：句柄不再作数。
    pub fn clear(&mut self) {
        self.slots.clear();
        self.bytes = 0;
    }

    /// 因为放不下画成占位的，看不见了、或者现在放得下了就忘掉：会重新去取。
    pub fn forget_full(&mut self, visible: &HashSet<u64>) {
        let kept: u64 = self
            .slots
            .iter()
            .filter(|(h, _)| visible.contains(h))
            .map(|(_, s)| match s {
                Slot::Texture { bytes, .. } => *bytes,
                _ => 0,
            })
            .sum();
        let limit = self.limit;
        self.slots.retain(|h, s| match s {
            Slot::Full(bytes) => visible.contains(h) && kept + *bytes > limit,
            _ => true,
        });
    }

    /// 放进一张解码好的图（`None` = 解不开）。在这个线程上传；界面上用 [`prepare`] 在解码线程传好再 [`Self::insert_prepared`]。
    pub fn insert(
        &mut self,
        gpu: &GpuContext,
        handle: u64,
        image: Option<&DecodedImage>,
        visible: &HashSet<u64>,
    ) {
        let prepared = image.and_then(|i| prepare(&gpu.device, &gpu.queue, i));
        self.insert_prepared(handle, prepared, visible);
    }

    /// 放进一张传好的图（`None` = 不能用）。超了总量先丢最久没画的；`visible` 里的不丢，
    /// 否则丢了又取、取了又丢。
    pub fn insert_prepared(
        &mut self,
        handle: u64,
        image: Option<Prepared>,
        visible: &HashSet<u64>,
    ) {
        self.remove(handle);
        let Some(image) = image else {
            self.slots.insert(handle, Slot::Bad);
            return;
        };
        let bytes = image.bytes;
        while self.bytes + bytes > self.limit {
            let oldest = self
                .slots
                .iter()
                .filter_map(|(h, s)| match s {
                    Slot::Texture { used, .. } if !visible.contains(h) => Some((*used, *h)),
                    _ => None,
                })
                .min();
            let Some((_, oldest)) = oldest else {
                log::warn!("images on screen fill the texture budget; drawing a placeholder");
                self.slots.insert(handle, Slot::Full(bytes));
                return;
            };
            self.remove(oldest);
        }
        self.bytes += bytes;
        self.clock += 1;
        self.slots.insert(
            handle,
            Slot::Texture {
                view: image.view,
                source: image.source,
                texel: (
                    image.source.0 as f32 / image.width as f32,
                    image.source.1 as f32 / image.height as f32,
                ),
                bytes,
                used: self.clock,
            },
        );
    }

    fn remove(&mut self, handle: u64) {
        if let Some(Slot::Texture { bytes, .. }) = self.slots.remove(&handle) {
            self.bytes -= bytes;
        }
    }

    pub(crate) fn view(&self, handle: u64) -> Option<&wgpu::TextureView> {
        match self.slots.get(&handle) {
            Some(Slot::Texture { view, .. }) => Some(view),
            _ => None,
        }
    }
}

/// 每一层缩一半（向下取整，至少 1）的 mipmap：2×2 平均（预乘 alpha 下平均是对的）。不含第 0 层。
pub fn mip_chain(width: u32, height: u32, rgba: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut out: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let (mut w, mut h) = (width, height);
    while w > 1 || h > 1 {
        let prev: &[u8] = out.last().map_or(rgba, |l| &l.2);
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = Vec::with_capacity(nw as usize * nh as usize * 4);
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0u32; 4];
                let mut count = 0;
                for sy in (y * 2)..(y * 2 + 2).min(h) {
                    for sx in (x * 2)..(x * 2 + 2).min(w) {
                        let at = (sy as usize * w as usize + sx as usize) * 4;
                        for (s, v) in sum.iter_mut().zip(&prev[at..at + 4]) {
                            *s += u32::from(*v);
                        }
                        count += 1;
                    }
                }
                next.extend(sum.map(|s| ((s + count / 2) / count) as u8));
            }
        }
        out.push((nw, nh, next));
        (w, h) = (nw, nh);
    }
    out
}

/// 建好、传好的纹理（可以在解码线程上做：wgpu 的设备与队列可以跨线程用）。
pub struct Prepared {
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    source: (u32, u32),
    bytes: u64,
}

/// 核对、生成 mipmap、上传。`None` = 这张图不能用（尺寸不对、超过设备上限）。
pub fn prepare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &DecodedImage,
) -> Option<Prepared> {
    let base = u64::from(image.width) * u64::from(image.height) * 4;
    let max = device.limits().max_texture_dimension_2d;
    if image.width == 0
        || image.height == 0
        || image.width.max(image.height) > max
        || image.rgba.len() as u64 != base
    {
        return None;
    }
    let mips = mip_chain(image.width, image.height, &image.rgba);
    let size = wgpu::Extent3d {
        width: image.width,
        height: image.height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("berth image"),
        size,
        mip_level_count: 1 + mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let levels = std::iter::once((image.width, image.height, image.rgba.as_slice()))
        .chain(mips.iter().map(|(w, h, p)| (*w, *h, p.as_slice())));
    let mut bytes = 0;
    for (level, (w, h, pixels)) in levels.enumerate() {
        bytes += pixels.len() as u64;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    Some(Prepared {
        view: texture.create_view(&Default::default()),
        width: image.width,
        height: image.height,
        source: image.source,
        bytes,
    })
}

/// 一次 draw：`count` 个实例，用哪张图的纹理（`None` = 字形图集）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Draw {
    pub image: Option<u64>,
    pub first: u32,
    pub count: u32,
}

/// 三层图片各自的 draw：背景下面、文字下面、最上面。
pub(crate) type Layers = [Vec<Draw>; 3];

/// 只画图的一部分又放大时，线性采样会混进旁边的像素：两头各收半个纹素。
/// `start` / `len`：源矩形在这个方向上的起点与长度；`whole`：整张图；`drawn`：画成多少像素。
fn inset(start: f32, len: f32, whole: f32, drawn: f32, texel: f32) -> (f32, f32) {
    if len >= whole || drawn <= len / texel {
        return (start, len);
    }
    let cut = (texel / 2.0).min(len / 2.0);
    (start + cut, len - 2.0 * cut)
}

/// 把放置变成实例（追加到 `out`）。`placements` 已经按画的顺序排好；裁到 `cols`×`rows` 的网格里。
/// 还没取到的图不画。`atlas` 是着色器拿来除纹理坐标的图集边长。
pub(crate) fn build_images(
    placements: &[ImagePlacement],
    textures: &mut ImageTextures,
    (cols, rows): (u16, u16),
    cell: CellMetrics,
    atlas: f32,
    out: &mut Vec<Instance>,
) -> Layers {
    let mut layers = Layers::default();
    textures.clock += 1;
    let clock = textures.clock;
    let (cw, ch) = (cell.width as f32, cell.height as f32);
    let bounds = (f32::from(cols) * cw, f32::from(rows) * ch);
    for p in placements {
        let Some(slot) = textures.slots.get_mut(&p.handle) else {
            continue;
        };
        // 四条边对齐到像素：一比一的图不糊，挨着的图之间没有缝。
        let x0 = ((f32::from(p.col) + p.x) * cw).round();
        let y0 = ((p.row as f32 + p.y) * ch).round();
        let x1 = ((f32::from(p.col) + p.x + p.width) * cw).round();
        let y1 = ((p.row as f32 + p.y + p.height) * ch).round();
        let (cx0, cy0) = (x0.max(0.0), y0.max(0.0));
        let (cx1, cy1) = (x1.min(bounds.0), y1.min(bounds.1));
        let (w, h) = (cx1 - cx0, cy1 - cy0);
        if !(w > 0.0 && h > 0.0) {
            continue;
        }
        let first = out.len() as u32;
        let image = match slot {
            Slot::Texture {
                source,
                texel,
                used,
                ..
            } => {
                *used = clock;
                let [sx, sy, sw, sh] = p.source.map(|v| v as f32);
                let (iw, ih) = (source.0 as f32, source.1 as f32);
                let (sx, sw) = inset(sx, sw, iw, x1 - x0, texel.0);
                let (sy, sh) = inset(sy, sh, ih, y1 - y0, texel.1);
                let u = |x: f32| (sx + sw * (x - x0) / (x1 - x0)) / iw * atlas;
                let v = |y: f32| (sy + sh * (y - y0) / (y1 - y0)) / ih * atlas;
                out.push(Instance {
                    rect: [cx0, cy0, w, h],
                    uv: [u(cx0), v(cy0), u(cx1), v(cy1)],
                    color: [255; 4],
                    kind: KIND_COLOR,
                });
                Some(p.handle)
            }
            Slot::Bad | Slot::Full(_) => {
                out.push(solid(cx0, cy0, w, h, PLACEHOLDER));
                if w > 2.0 && h > 2.0 {
                    let inside = PLACEHOLDER_INSIDE;
                    out.push(solid(cx0 + 1.0, cy0 + 1.0, w - 2.0, h - 2.0, inside));
                }
                None
            }
        };
        let layer = match p.z {
            z if z < UNDER_BACKGROUND => 0,
            z if z < 0 => 1,
            _ => 2,
        };
        layers[layer].push(Draw {
            image,
            first,
            count: out.len() as u32 - first,
        });
    }
    layers
}
