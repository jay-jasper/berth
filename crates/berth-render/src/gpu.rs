//! GPU 上下文：按平台的后端顺序找适配器，必要时回退到软件适配器（WARP、llvmpipe / lavapipe）。

#[derive(Clone, Debug)]
pub struct GpuOptions {
    /// 依次尝试的后端组合。
    pub backend_order: Vec<wgpu::Backends>,
    /// 硬件适配器都找不到时，是否再用 `force_fallback_adapter` 找一遍软件适配器。
    pub allow_software: bool,
}

impl GpuOptions {
    /// macOS 用 Metal；Windows 用 DX12；Linux 先 GL 再 Vulkan（照 nsh：Mesa 上 GL 回读快得多）。
    pub fn platform_default() -> GpuOptions {
        let backend_order = if cfg!(target_os = "macos") {
            vec![wgpu::Backends::METAL]
        } else if cfg!(target_os = "windows") {
            vec![wgpu::Backends::DX12]
        } else {
            vec![wgpu::Backends::GL, wgpu::Backends::VULKAN]
        };
        GpuOptions {
            backend_order,
            allow_software: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GpuInfo {
    pub backend: wgpu::Backend,
    pub name: String,
    pub software: bool,
}

pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: GpuInfo,
}

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("no GPU adapter; tried {tried:?} (software allowed: {allow_software})")]
    NoAdapter {
        tried: Vec<wgpu::Backends>,
        allow_software: bool,
    },
    #[error("device request failed on {backend:?}: {message}")]
    Device {
        backend: wgpu::Backend,
        message: String,
    },
    #[error("surface: {0}")]
    Surface(String),
}

impl GpuContext {
    pub fn new(opts: &GpuOptions) -> Result<GpuContext, GpuError> {
        let mut tried = Vec::new();
        let mut last_err = None;
        let passes: &[bool] = if opts.allow_software {
            &[false, true]
        } else {
            &[false]
        };
        for &force_fallback_adapter in passes {
            for &backends in &opts.backend_order {
                if !force_fallback_adapter {
                    tried.push(backends);
                }
                let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                    backends,
                    ..wgpu::InstanceDescriptor::new_without_display_handle()
                });
                let request = instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter,
                    compatible_surface: None,
                });
                let Ok(adapter) = pollster::block_on(request) else {
                    continue;
                };
                if let Some(e) = &last_err {
                    log::warn!("gpu: falling back to {backends:?} after: {e}");
                }
                match Self::open(instance, adapter) {
                    Ok(ctx) => {
                        if ctx.info.software || force_fallback_adapter {
                            log::warn!(
                                "gpu: using software adapter {} ({:?}); rendering will be slow",
                                ctx.info.name,
                                ctx.info.backend
                            );
                        }
                        return Ok(ctx);
                    }
                    Err(e) => {
                        log::warn!("gpu: {e}; trying next adapter");
                        last_err = Some(e);
                    }
                }
            }
        }
        Err(last_err.unwrap_or(GpuError::NoAdapter {
            tried,
            allow_software: opts.allow_software,
        }))
    }

    fn open(instance: wgpu::Instance, adapter: wgpu::Adapter) -> Result<GpuContext, GpuError> {
        let info = adapter.get_info();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| GpuError::Device {
                    backend: info.backend,
                    message: e.to_string(),
                })?;
        device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| {
            log::error!("wgpu: {e}");
        }));
        Ok(GpuContext {
            info: GpuInfo {
                backend: info.backend,
                name: info.name,
                software: info.device_type == wgpu::DeviceType::Cpu,
            },
            instance,
            adapter,
            device,
            queue,
        })
    }
}
