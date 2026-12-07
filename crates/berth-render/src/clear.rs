//! 清屏：P0a 的画面只有纯色。

use crate::gpu::GpuContext;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// 编码一个只有清屏的 render pass；不提交。
pub fn encode_clear(
    gpu: &GpuContext,
    view: &wgpu::TextureView,
    color: Rgba,
) -> wgpu::CommandEncoder {
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("berth clear"),
        });
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("berth clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: color.r,
                    g: color.g,
                    b: color.b,
                    a: color.a,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    encoder
}
