//! 离屏渲染 + 回读（照 nsh 的 GPU view）：Linux 用它上屏，测试用它检查像素。

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::gpu::GpuContext;

pub const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// 回读缓冲每行的字节数：`width * 4` 向上对齐到 `COPY_BYTES_PER_ROW_ALIGNMENT`（256）。
pub fn padded_stride(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

#[derive(Clone, Debug)]
pub struct CpuFrame {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixels: Vec<u8>,
}

impl CpuFrame {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.stride + x * 4) as usize;
        [
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ]
    }
}

const IDLE: u8 = 0;
const MAPPING: u8 = 1;
const MAPPED: u8 = 2;
const FAILED: u8 = 3;

struct Slot {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    serial: u64,
}

pub struct Readback {
    size: (u32, u32),
    stride: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    slots: [Slot; 2],
    serial: u64,
}

fn readback_buffer(gpu: &GpuContext, size: u64) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("berth readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

impl Readback {
    pub fn new(gpu: &GpuContext, size_px: (u32, u32)) -> Readback {
        let (width, height) = (size_px.0.max(1), size_px.1.max(1));
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("berth offscreen"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OFFSCREEN_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let stride = padded_stride(width);
        let slot = || Slot {
            buffer: readback_buffer(gpu, stride as u64 * height as u64),
            state: Arc::new(AtomicU8::new(IDLE)),
            serial: 0,
        };
        Readback {
            size: (width, height),
            stride,
            _texture: texture,
            view,
            slots: [slot(), slot()],
            serial: 0,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// 是否有已提交、尚未交出的帧（任一缓冲在映射中或已映射）。
    pub fn in_flight(&self) -> bool {
        self.slots
            .iter()
            .any(|s| matches!(s.state.load(Ordering::Acquire), MAPPING | MAPPED))
    }

    /// 把纹理拷进一个空闲的回读缓冲并提交；两个缓冲都忙时返回 false（这一帧丢弃）。
    pub fn submit(&mut self, gpu: &GpuContext, mut encoder: wgpu::CommandEncoder) -> bool {
        let Some(index) = self
            .slots
            .iter()
            .position(|s| matches!(s.state.load(Ordering::Acquire), IDLE | FAILED))
        else {
            return false;
        };
        let (width, height) = self.size;
        let slot = &mut self.slots[index];
        if slot.state.load(Ordering::Acquire) == FAILED {
            // 映射失败的缓冲没映射上，unmap 会报校验错误；换一块新的。
            slot.buffer = readback_buffer(gpu, slot.buffer.size());
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self._texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &slot.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit([encoder.finish()]);
        self.serial += 1;
        slot.serial = self.serial;
        slot.state.store(MAPPING, Ordering::Release);
        let state = slot.state.clone();
        slot.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                state.store(
                    if result.is_ok() { MAPPED } else { FAILED },
                    Ordering::Release,
                );
            });
        true
    }

    /// 轮询一次设备，交出序号最新的已映射帧；更旧的已映射缓冲一并释放。
    pub fn take_frame(&mut self, gpu: &GpuContext) -> Option<CpuFrame> {
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        let newest = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state.load(Ordering::Acquire) == MAPPED)
            .max_by_key(|(_, s)| s.serial)
            .map(|(i, s)| (i, s.serial))?;
        let (index, serial) = newest;
        let pixels = self.slots[index]
            .buffer
            .slice(..)
            .get_mapped_range()
            .to_vec();
        for slot in &mut self.slots {
            if slot.state.load(Ordering::Acquire) == MAPPED && slot.serial <= serial {
                slot.buffer.unmap();
                slot.state.store(IDLE, Ordering::Release);
            }
        }
        Some(CpuFrame {
            width: self.size.0,
            height: self.size.1,
            stride: self.stride,
            pixels,
        })
    }

    /// 测试用：提交并等到这一帧读回。
    pub fn read_blocking(&mut self, gpu: &GpuContext, encoder: wgpu::CommandEncoder) -> CpuFrame {
        assert!(self.submit(gpu, encoder), "both readback buffers busy");
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll");
        self.take_frame(gpu).expect("mapped frame")
    }
}

/// 回读上屏的 `FrameSink`（Linux）。约定：调用方先把画面提交进 `acquire` 给的离屏纹理，再 `present`；
/// `present` 只把纹理拷进回读缓冲。之后在宿主的帧回调里反复 `take_frame` 取出像素交给 GTK。
pub struct ReadbackSink {
    gpu: std::rc::Rc<GpuContext>,
    readback: Option<Readback>,
    callback: crate::sink::CallbackSlot,
    needs_redraw: bool,
    presented: u64,
    target: ((u32, u32), f64),
}

impl ReadbackSink {
    pub fn new(gpu: std::rc::Rc<GpuContext>) -> ReadbackSink {
        ReadbackSink {
            gpu,
            readback: None,
            callback: Default::default(),
            needs_redraw: false,
            presented: 0,
            target: ((0, 0), 1.0),
        }
    }

    /// 宿主视图在需要一帧时调用。
    pub fn fire_redraw(&mut self) {
        self.needs_redraw = false;
        if let Some((mut cb, timing)) = self.callback.take() {
            cb(self, timing);
            self.callback.restore(cb);
        }
    }

    /// 是否还有已提交、尚未交出的帧。
    pub fn pending(&self) -> bool {
        self.readback.as_ref().is_some_and(Readback::in_flight)
    }

    /// 上一次 `present` 因两个回读缓冲都忙而丢了帧：宿主在交出一帧之后应再要一帧。
    pub fn needs_redraw(&self) -> bool {
        self.needs_redraw
    }

    /// 交出最新读回的一帧（没有则 `None`）。
    pub fn take_frame(&mut self) -> Option<CpuFrame> {
        let frame = self.readback.as_mut()?.take_frame(&self.gpu)?;
        self.presented += 1;
        Some(frame)
    }
}

impl crate::sink::FrameSink for ReadbackSink {
    fn acquire(
        &mut self,
        size_px: (u32, u32),
        _scale: f64,
    ) -> Result<crate::sink::FrameTarget, crate::sink::FrameError> {
        use crate::sink::{FrameError, FrameTarget, SkipReason, surface_size};
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        let Some(size) = surface_size(size_px, max) else {
            return Err(FrameError::Skipped(SkipReason::ZeroSize));
        };
        if self.readback.as_ref().map(Readback::size) != Some(size) {
            self.readback = Some(Readback::new(&self.gpu, size));
        }
        let rb = self.readback.as_ref().expect("readback just made");
        Ok(FrameTarget::offscreen(
            rb.view().clone(),
            size,
            OFFSCREEN_FORMAT,
        ))
    }

    fn present(&mut self, _frame: crate::sink::FrameTarget) {
        let Some(rb) = self.readback.as_mut() else {
            return;
        };
        let encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("berth readback copy"),
            });
        if !rb.submit(&self.gpu, encoder) {
            log::debug!("readback buffers busy; frame dropped, will redraw");
            self.needs_redraw = true;
        }
    }

    fn request_redraw_callback(&mut self, cb: crate::sink::RedrawCallback) {
        self.callback.set(cb);
    }

    fn request_redraw(&mut self) {
        self.fire_redraw();
    }

    fn presented(&self) -> u64 {
        self.presented
    }

    fn set_target_size(&mut self, size_px: (u32, u32), scale: f64) {
        self.target = (size_px, scale);
    }

    fn target_size(&self) -> ((u32, u32), f64) {
        self.target
    }
}

/// 测试用：把任意 4 字节像素格式的纹理整张读回。
pub fn read_texture(gpu: &GpuContext, texture: &wgpu::Texture, size_px: (u32, u32)) -> CpuFrame {
    let (width, height) = size_px;
    let stride = padded_stride(width);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("berth read_texture"),
        size: stride as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("device poll");
    let pixels = buffer.slice(..).get_mapped_range().to_vec();
    CpuFrame {
        width,
        height,
        stride,
        pixels,
    }
}
