//! 上屏的抽象（docs/05 第 2 节）：每个平台的宿主视图提供一个 `FrameSink`。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct FrameTiming {
    pub frame: u64,
    pub at: Instant,
}

/// 重画回调：在里面 `acquire` / 画 / `present`。回调归 sink 所有，调用时由 sink 把自己借给它。
pub type RedrawCallback = Box<dyn FnMut(&mut dyn FrameSink, FrameTiming)>;

pub trait FrameSink {
    fn acquire(&mut self, size_px: (u32, u32), scale: f64) -> Result<FrameTarget, FrameError>;
    fn present(&mut self, frame: FrameTarget);
    fn request_redraw_callback(&mut self, cb: RedrawCallback);
    fn request_redraw(&mut self);
    fn presented(&self) -> u64;
    /// 宿主视图在要一帧之前写入当前的像素尺寸与缩放；重画回调用 `target_size()` 取来传给 `acquire`。
    fn set_target_size(&mut self, size_px: (u32, u32), scale: f64);
    fn target_size(&self) -> ((u32, u32), f64);
}

enum TargetKind {
    Surface(wgpu::SurfaceTexture),
    Offscreen,
}

pub struct FrameTarget {
    pub view: wgpu::TextureView,
    pub size_px: (u32, u32),
    pub format: wgpu::TextureFormat,
    kind: TargetKind,
}

impl FrameTarget {
    pub fn from_surface(tex: wgpu::SurfaceTexture, size_px: (u32, u32)) -> FrameTarget {
        let format = tex.texture.format();
        let view = tex
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        FrameTarget {
            view,
            size_px,
            format,
            kind: TargetKind::Surface(tex),
        }
    }

    pub fn offscreen(
        view: wgpu::TextureView,
        size_px: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> FrameTarget {
        FrameTarget {
            view,
            size_px,
            format,
            kind: TargetKind::Offscreen,
        }
    }

    pub fn into_surface_texture(self) -> Option<wgpu::SurfaceTexture> {
        match self.kind {
            TargetKind::Surface(tex) => Some(tex),
            TargetKind::Offscreen => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    ZeroSize,
    Occluded,
    Timeout,
    Outdated,
    Busy,
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame skipped: {0:?}")]
    Skipped(SkipReason),
    #[error("surface lost")]
    Lost,
    #[error("gpu: {0}")]
    Gpu(String),
}

/// `wgpu::CurrentSurfaceTexture` 去掉载荷后的镜像，便于测试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceStatus {
    Success,
    Suboptimal,
    Timeout,
    Occluded,
    Outdated,
    Lost,
    Validation,
}

/// 能配置的 surface 尺寸：任一边为 0 时没有；两边各自钳到 `max_side`。
pub fn surface_size(size_px: (u32, u32), max_side: u32) -> Option<(u32, u32)> {
    let (w, h) = size_px;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w.min(max_side), h.min(max_side)))
}

pub fn map_surface_status(status: SurfaceStatus) -> Result<(), FrameError> {
    match status {
        SurfaceStatus::Success | SurfaceStatus::Suboptimal => Ok(()),
        SurfaceStatus::Occluded => Err(FrameError::Skipped(SkipReason::Occluded)),
        SurfaceStatus::Timeout => Err(FrameError::Skipped(SkipReason::Timeout)),
        SurfaceStatus::Outdated => Err(FrameError::Skipped(SkipReason::Outdated)),
        SurfaceStatus::Lost => Err(FrameError::Lost),
        SurfaceStatus::Validation => Err(FrameError::Gpu("validation".into())),
    }
}

/// 让宿主视图的事件处理与 `CanvasHost::frame_sink()` 共用同一个 sink：每个方法 `borrow_mut` 后转发。
pub struct SharedSink<S: FrameSink>(pub Rc<RefCell<S>>);

impl<S: FrameSink> FrameSink for SharedSink<S> {
    fn acquire(&mut self, size_px: (u32, u32), scale: f64) -> Result<FrameTarget, FrameError> {
        self.0.borrow_mut().acquire(size_px, scale)
    }
    fn present(&mut self, frame: FrameTarget) {
        self.0.borrow_mut().present(frame)
    }
    fn request_redraw_callback(&mut self, cb: RedrawCallback) {
        self.0.borrow_mut().request_redraw_callback(cb)
    }
    fn request_redraw(&mut self) {
        self.0.borrow_mut().request_redraw()
    }
    fn presented(&self) -> u64 {
        self.0.borrow().presented()
    }
    fn set_target_size(&mut self, size_px: (u32, u32), scale: f64) {
        self.0.borrow_mut().set_target_size(size_px, scale)
    }
    fn target_size(&self) -> ((u32, u32), f64) {
        self.0.borrow().target_size()
    }
}

/// 回调槽：调用前取出、调用后放回，回调里再请求重画时槽是空的，不会重入。
#[derive(Default)]
pub(crate) struct CallbackSlot {
    cb: Option<RedrawCallback>,
    frame: u64,
}

impl CallbackSlot {
    pub(crate) fn set(&mut self, cb: RedrawCallback) {
        self.cb = Some(cb);
    }

    pub(crate) fn take(&mut self) -> Option<(RedrawCallback, FrameTiming)> {
        let cb = self.cb.take()?;
        self.frame += 1;
        Some((
            cb,
            FrameTiming {
                frame: self.frame,
                at: Instant::now(),
            },
        ))
    }

    pub(crate) fn restore(&mut self, cb: RedrawCallback) {
        if self.cb.is_none() {
            self.cb = Some(cb);
        }
    }
}
