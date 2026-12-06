# ADR-0004 画布用 wgpu 自研

- 状态：待验证（决定已做，Linux 的 surface 交接方式与 Metal 图层属性细节依赖 spike）
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人

## 背景

三平台同等后，渲染后端需要覆盖 Metal、DX12/Vulkan。直接写 Metal 还要再写 DX12（或 D3D11）与 Vulkan 两套后端、三套 shader，渲染器工作量接近三倍（估算）。允许使用的是「底层系统和图形 API 封装」。

## 决定

渲染器（实例化 pass、WGSL shader、图集、字形、box drawing、选区、滚动）自研，图形 API 层用 wgpu（Metal / Vulkan / DX12）。渲染器只画到一张 `wgpu::Texture`，平台宿主视图（NSView / 子 HWND / GtkWidget）负责上屏。

## 理由

- 一套 WGSL shader 覆盖三个后端；wgpu 为各平台提供了入口：`SurfaceTargetUnsafe::CoreAnimationLayer`（Metal）、`CompositionVisual`（DX12）、`RawHandle`（已确认）。
- 符合「图形 API 封装可以用」的划线；渲染逻辑仍然全部自研。

## 后果（含代价）

- CAMetalLayer 的 `presentsWithTransaction` 等细节 wgpu 不直接暴露，需要自己设图层属性或用 `as_hal`；wgpu 是否会改写这些属性待 spike 验证。
- 多一层抽象，延迟预算留约 1 ms（估算）。
- Linux 上 GTK4 不给控件原生窗口，无法直连 surface：P0 先用离屏渲染 + 回读成 `GdkMemoryTexture` 交付；P2 再评估 dmabuf 纹理与 `GtkGLArea` + wgpu GL 后端两条路线（[05](../05-renderer.md)）。
- 没有可用 GPU 的环境（虚拟机、远程桌面）要自动回退到软件后端（Windows WARP、Linux llvmpipe 或 wgpu GL 后端）。
- 需要锁定 wgpu 版本并跟进其 API 变化。

## 考虑过的备选

- 直接 Metal + 以后加后端（上一版的建议）：三平台同等后不再成立。
- 每平台原生后端（Ghostty 的路线：macOS Metal、Linux OpenGL，已确认）：人手少时不划算。
- 用 nsh 的 Canvas/Shader/GPU view：延迟、吞吐、Linux 回读都不满足（[06](../06-shell-nsh.md)）。

相关：[05](../05-renderer.md)、[06](../06-shell-nsh.md)
