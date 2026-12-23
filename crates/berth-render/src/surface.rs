//! 基于 `wgpu::Surface` 的 `FrameSink`（macOS 的 CAMetalLayer、Windows 的子 HWND）。

use std::rc::Rc;

use crate::gpu::{GpuContext, GpuError};
use crate::sink::{
    CallbackSlot, FrameError, FrameSink, FrameTarget, RedrawCallback, SkipReason, SurfaceStatus,
    map_surface_status, surface_size,
};

pub struct SurfaceSink {
    gpu: Rc<GpuContext>,
    surface: wgpu::Surface<'static>,
    config: Option<wgpu::SurfaceConfiguration>,
    needs_reconfigure: bool,
    callback: CallbackSlot,
    presented: u64,
    target: ((u32, u32), f64),
}

impl SurfaceSink {
    /// # Safety
    ///
    /// `target` 指向的图层 / 窗口在 `SurfaceSink` 被 drop 之前一直有效。
    pub unsafe fn new(
        gpu: Rc<GpuContext>,
        target: wgpu::SurfaceTargetUnsafe,
    ) -> Result<SurfaceSink, GpuError> {
        // SAFETY: 调用方保证 target 在 SurfaceSink 存活期间有效。
        let surface = unsafe { gpu.instance.create_surface_unsafe(target) }
            .map_err(|e| GpuError::Surface(e.to_string()))?;
        Ok(SurfaceSink {
            gpu,
            surface,
            config: None,
            needs_reconfigure: false,
            callback: CallbackSlot::default(),
            presented: 0,
            target: ((0, 0), 1.0),
        })
    }

    /// 宿主视图在需要一帧时调用（尺寸 / 缩放变化、暴露、输入）。
    pub fn fire_redraw(&mut self) {
        if let Some((mut cb, timing)) = self.callback.take() {
            cb(self, timing);
            self.callback.restore(cb);
        }
    }

    fn configure(&mut self, w: u32, h: u32) -> Result<(), FrameError> {
        let config = match self.config.take() {
            Some(mut c) => {
                c.width = w;
                c.height = h;
                c
            }
            None => {
                let mut c = self
                    .surface
                    .get_default_config(&self.gpu.adapter, w, h)
                    .ok_or_else(|| FrameError::Gpu("surface unsupported by adapter".into()))?;
                c.present_mode = wgpu::PresentMode::Fifo;
                c.desired_maximum_frame_latency = 1;
                // 预乘透明度的合成（窗口半透明时底色透出后面）；平台不支持就照默认（不透明）。
                let caps = self.surface.get_capabilities(&self.gpu.adapter);
                if caps
                    .alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    c.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
                }
                c
            }
        };
        self.surface.configure(&self.gpu.device, &config);
        self.config = Some(config);
        self.needs_reconfigure = false;
        Ok(())
    }
}

impl FrameSink for SurfaceSink {
    fn acquire(&mut self, size_px: (u32, u32), _scale: f64) -> Result<FrameTarget, FrameError> {
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        let Some((w, h)) = surface_size(size_px, max) else {
            return Err(FrameError::Skipped(SkipReason::ZeroSize));
        };
        let current = self.config.as_ref().map(|c| (c.width, c.height));
        if self.needs_reconfigure || current != Some((w, h)) {
            self.configure(w, h)?;
        }
        let (status, tex) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => (SurfaceStatus::Success, Some(t)),
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => (SurfaceStatus::Suboptimal, Some(t)),
            wgpu::CurrentSurfaceTexture::Timeout => (SurfaceStatus::Timeout, None),
            wgpu::CurrentSurfaceTexture::Occluded => (SurfaceStatus::Occluded, None),
            wgpu::CurrentSurfaceTexture::Outdated => (SurfaceStatus::Outdated, None),
            wgpu::CurrentSurfaceTexture::Lost => (SurfaceStatus::Lost, None),
            wgpu::CurrentSurfaceTexture::Validation => (SurfaceStatus::Validation, None),
        };
        if matches!(
            status,
            SurfaceStatus::Suboptimal | SurfaceStatus::Outdated | SurfaceStatus::Lost
        ) {
            self.needs_reconfigure = true;
        }
        map_surface_status(status)?;
        let tex = tex.ok_or_else(|| FrameError::Gpu("no texture".into()))?;
        Ok(FrameTarget::from_surface(tex, (w, h)))
    }

    fn present(&mut self, frame: FrameTarget) {
        if let Some(tex) = frame.into_surface_texture() {
            tex.present();
            self.presented += 1;
        }
    }

    fn request_redraw_callback(&mut self, cb: RedrawCallback) {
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
