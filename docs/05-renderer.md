# 05 渲染器：wgpu 终端与 diff 画布

状态：设计。画布自研：字形图集管理、塑形缓存、实例化 pass、WGSL shader、box drawing、宿主视图、IME 客户端、选区、滚动全部自己写。可以用的只有图形和系统 API 的薄封装（wgpu、`raw-window-handle`、`objc2-*`、`windows`、`gtk4-rs`）和字体 API。

## 1. 为什么用 wgpu，不直接写 Metal

决定见 [ADR-0004](decisions/ADR-0004-wgpu-canvas.md)。要点：

- 三平台同等后，直接写 Metal 还要再写 DX12（或 D3D11）和 Vulkan 两套后端、三套 shader，渲染器工作量接近三倍（估算）。wgpu 是图形 API 的薄封装，符合「底层图形 API 封装可以用」。
- 一套 WGSL shader 由 naga 翻译到 MSL、SPIR-V、HLSL；终端需要的实例化绘制和纹理图集都有（wgpu 能力，已确认为通用特性；具体 wgpu 版本在落地时锁定，待定）。
- wgpu 为三个平台的特殊入口都提供了不安全的 surface 创建变体：`SurfaceTargetUnsafe::{RawHandle, CoreAnimationLayer（Metal）, CompositionVisual / SurfaceHandle / SwapChainPanel（仅 DX12）}`（已确认，docs.rs 的 wgpu 文档）。
- 代价（设计中已计入）：① CAMetalLayer 的 `presentsWithTransaction` 这类细节 wgpu 不直接暴露，要自己设图层属性，必要时用 `as_hal` 拿底层对象，wgpu 会不会改回这些属性待 spike 验证；② 多一层抽象，延迟预算里留约 1 ms（估算）。
- Ghostty 走的是另一条路：每个平台一套原生后端（macOS Metal、Linux OpenGL），人手少时不划算（已确认，Ghostty 源码有 `src/renderer/Metal.zig` 等）。

## 2. 总体结构

渲染器**不认识窗口**。它只负责「把一份 `RenderGrid` 画到一张 `wgpu::Texture`」；怎么把这张纹理变成屏幕上的像素，是平台宿主视图的事。

```mermaid
flowchart LR
  G["RenderGrid<br/>（客户端镜像的可见区域）"] --> B["Batcher<br/>生成实例数据（只上传脏行）"]
  B --> P["wgpu 渲染<br/>bg pass + glyph pass"]
  F["FontBackend<br/>CoreText / DirectWrite / fontconfig+FreeType"] --> A["GlyphAtlas<br/>R8 + RGBA8"]
  A --> P
  P --> T["Texture"]
  T --> S1["macOS：CAMetalLayer swapchain"]
  T --> S2["Windows：HWND swapchain (DX12)"]
  T --> S3["Linux：dmabuf → GdkTexture<br/>兜底：回读 → GdkMemoryTexture"]
```

```rust
pub struct Renderer { /* device, queue, pipelines, atlas, instance buffers, 配置 */ }

pub struct FrameParams {
    pub size_px: (u32, u32),
    pub scale: f64,                    // 系统 DPI 缩放（可为分数）
    pub cell_px: (f32, f32),           // 由字体度量算出
    pub time: Instant,                 // 光标闪烁用
}

impl Renderer {
    pub fn new(gpu: &GpuContext, fonts: Box<dyn FontBackend>, cfg: RendererConfig) -> Self;
    /// 把 grid 画到 target。返回是否还需要下一帧（动画、光标闪烁）。
    pub fn render(&mut self, grid: &RenderGrid, params: &FrameParams, target: &wgpu::TextureView) -> NeedNextFrame;
    pub fn on_scale_changed(&mut self, scale: f64);       // 重建图集
    pub fn on_font_changed(&mut self, cfg: &FontConfig);
}

/// 上屏的抽象：每个平台一个实现（宿主视图里）
pub trait FrameSink {
    fn acquire(&mut self, size_px: (u32, u32), scale: f64) -> Result<FrameTarget>;
    fn present(&mut self, frame: FrameTarget);
    fn request_redraw_callback(&mut self, cb: Box<dyn FnMut(FrameTiming)>); // 对齐显示节奏
}
```

## 3. 管线：两个实例化 pass

1. **背景 pass**：每个 cell 一个实例（只对「背景色不同于默认」或选区/光标/OSC 133 竖条的 cell 生成），画一个四边形；
2. **字形 pass**：每个可见字形一个实例，采样图集。

```rust
#[repr(C)] #[derive(Clone, Copy, Pod, Zeroable)]
pub struct BgInstance { pub cell: [u16; 2], pub span: u16, pub color: u32 }          // 连续同色 cell 可合并为 span
#[repr(C)] #[derive(Clone, Copy, Pod, Zeroable)]
pub struct GlyphInstance {
    pub cell: [u16; 2],
    pub atlas_uv: [u16; 4],          // 图集内矩形
    pub bearing: [i16; 2],
    pub fg: u32,
    pub flags: u16,                  // 彩色 emoji / 下划线样式 / 删除线 / 是否被选区反色
    pub underline_color: u32,
}
```

- 只上传脏行的实例（行脏位来自 [08](08-protocol-transport.md) 的 delta）；GPU 端缓冲环形，三重缓冲（macOS）或 `desired_maximum_frame_latency` 控制的缓冲深度。
- **按需渲染**：收到 ScreenDelta、光标闪烁定时器、选区变化、滚动动画才画；空闲 0 帧。
- 下划线、删除线、上划线、波浪线在字形 pass 的片元里按 cell 内坐标计算（SGR 4:3 的曲线；下划线颜色用 `underline_color`）。

WGSL 片段（示意，设计）：

```wgsl
struct Glyph {
  @location(0) cell: vec2<u32>,
  @location(1) uv: vec4<u32>,
  @location(2) fg: u32,
  @location(3) flags: u32,
};
@group(0) @binding(0) var atlas_gray: texture_2d<f32>;
@group(0) @binding(1) var atlas_color: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

@fragment
fn fs_glyph(in: VsOut) -> @location(0) vec4<f32> {
  if ((in.flags & FLAG_COLOR) != 0u) {
    return textureSample(atlas_color, samp, in.uv);            // 彩色 emoji，预乘 alpha
  }
  let a = textureSample(atlas_gray, samp, in.uv).r;             // 灰度覆盖率
  return vec4<f32>(unpack_color(in.fg).rgb * a, a);
}
```

## 4. 字体

`FontBackend` 是三平台唯一的差异点（字体发现、回退、光栅化、度量）。**塑形三平台统一用 rustybuzz**（HarfBuzz 的 Rust 移植，属「单一算法」类库，可用）。

```rust
pub trait FontBackend: Send {
    fn resolve(&mut self, family: &FontQuery) -> Result<FontId>;
    fn fallback_for(&mut self, base: FontId, cp: char, style: FontStyle) -> Option<FontId>; // CJK、Nerd Font、emoji
    fn metrics(&self, id: FontId, px: f32) -> FontMetrics;                                   // 决定 cell 尺寸
    fn rasterize(&mut self, req: &GlyphRequest) -> Result<RasterGlyph>;                      // 灰度 R8 或彩色 RGBA8
    fn font_bytes(&self, id: FontId) -> Option<Arc<[u8]>>;                                   // 交给 rustybuzz
}
```

| 平台 | 发现与回退 | 光栅化 |
|---|---|---|
| macOS | CoreText：发现、回退链（CJK、Nerd Font、彩色 emoji） | CoreText，灰度抗锯齿 |
| Windows | DirectWrite：`IDWriteFontFallback` 回退 | `IDWriteGlyphRunAnalysis`；彩色 emoji 走 COLR 字体 |
| Linux | fontconfig 发现和回退 | v1 用 FreeType（遵循 fontconfig 的 hinting 设置）；纯 Rust 的 swash 以后再评估 |

- **只做灰度抗锯齿（R8 图集）。** 原方案「R8 单通道纹理做亚像素 AA」是错的：亚像素 AA 需要 RGB 三通道的覆盖率，而且 macOS 从 10.14 起系统已关掉亚像素 AA（已确认）。Windows ClearType 和 Linux 子像素渲染在首版不做，可作为后续选项（设计）。
> **已落地（2026-12-21，`berth-render/src/shape.rs`，[规格](superpowers/specs/2026-12-21-daily-polish-design.md) A）**：只有一格几个码点、或相邻几格其实是一个图形时才塑形，
> 几个字形合成一张位图进图集；单码点照走按码点查。后端给的是字体文件的路径（映射，不读进内存），不是 `font_bytes`。选字体按整簇选。
> 深灰的「彩色」符号（`✔️`）换成按文字颜色画；只占一格、右边有字的用文字样式。真斜体有就用，没有的切斜。塑形每帧最多花 8 ms，
> 没轮到的先画第一个码点，下一帧接着补；图集到了设备上限还装不下的字不画。连字、Linux 的彩色 emoji 没有做。

- 纯 ASCII 跳过塑形，直接按码点查图集；其余按 `(font, style, text run)` 做 LRU 缓存；连字首版关闭（设计）。
- 字体回退对 CJK、emoji 和 Nerd Font 是最影响观感的部分，三平台各做一份回退测试集（[11](11-testing-perf.md)）。

## 5. 字形图集

- 两张图集：R8 灰度、RGBA8 彩色（emoji）。装箱用 shelf 或 `etagere`（单一算法，可用）。
- 满了就整张重建（重新光栅化当前可见字形）；DPI 变化时也重建。
- 图集键：`(font_id, glyph_id, size_px, 样式变体, 亚像素位置=无)`。
- 参考：Ghostty `src/font/Atlas.zig`、Alacritty `alacritty/src/renderer/text/atlas.rs`（只读，已确认存在）。

### box drawing 与 sprite

- 线段、块元素、阴影、圆角：在 fragment shader 里按 cell 内坐标算解析几何，缩放时保持锐利（设计）；Ghostty 的做法是在 CPU 上程序化光栅化放进图集（sprite font，`src/font/sprite/draw/box.zig`，已确认），实现更简单。**折中（设计）**：首版先全部走 CPU sprite 进图集（与 Ghostty 一致，风险最低），shader 解析几何作为之后的优化。
- 盲文和 Legacy Computing 这类复杂字形一律走 CPU sprite。

### 5.1 终端图片（S4c 计划 3，`berth-render/src/images.rs`）

每张图一个 RGBA8 纹理（预乘、sRGB 编码），按句柄存，几个窗口共用，合计 256 MiB；超了先丢最久没画的，屏幕上看得见的不丢，
都看得见还放不下的画成占位框。字节由 `berth-ui-model` 的 `ImageLoader` 一块一块取（同时最多两张），后台线程解码
（`berth-app/src/images.rs`），边长超过设备纹理上限的按整数倍缩小。换连接时全部作废：句柄只在一个 daemon 进程里不重复。

画的时候复用网格的管线，只换绑定组（纹理与线性采样器）。顺序：`z < -2³⁰` 的图、单元格背景、`z < 0` 的图、光标与文字与线、
其余的图、预编辑。没有图片时仍是一次 draw。已知限制：没有 mipmap，大幅缩小时有锯齿；在 UI 线程上传，最大的图会顿一下。

## 6. 三平台 surface、DPI、帧节奏

宿主视图的完整嵌入方式见 [06](06-shell-nsh.md)，这里只讲渲染相关部分。

| 项 | macOS | Windows | Linux |
|---|---|---|---|
| wgpu 后端 | Metal | DX12（Vulkan 备选） | Vulkan |
| surface | 自研 NSView，`makeBackingLayer` 返回 CAMetalLayer，交给 wgpu `CoreAnimationLayer`（或 AppKit 的 raw-window-handle） | 子 HWND 走 raw-window-handle 的 Win32 句柄建 surface；将来 DComp 路线用 `CompositionVisual`（仅 DX12） | **没有 surface**：GTK4 不给单个控件原生窗口。**P0–P1：** wgpu 离屏渲染到纹理，回读成 `GdkMemoryTexture`，在控件的 `snapshot()` 里画（nsh 自己的 GPU view 就是这么做的）。**P2 评估两条优化路线：** ① 导出 dmabuf，用 `GdkDmabufTextureBuilder`（GTK 4.14）包成 `GdkTexture`，外面套 `GtkGraphicsOffload`（只在 Wayland 生效）；② `GtkGLArea` + wgpu 的 GL 后端直接画进 GTK 的 GL 帧缓冲（wgpu GL 后端成熟度待验证） |
| DPI | `viewDidChangeBackingProperties` 读 `backingScaleFactor`，设 `contentsScale` | Per-Monitor V2；`WM_DPICHANGED_AFTERPARENT` + `GetDpiForWindow`（宿主进程清单是否已是 Per-Monitor V2 待查） | `gdk_surface_get_scale`（分数缩放，GTK 4.12+）；按实际倍率光栅化，不要按整数倍渲染再缩小 |
| 帧节奏 | `NSView.displayLink(target:selector:)`（macOS 14+，对齐 ProMotion，空闲暂停） | DXGI flip 模型；`desired_maximum_frame_latency = 1`；按需 present | `add_tick_callback`（GdkFrameClock）；新纹理在下一个 frame clock 合成，比另两个平台多一层 GTK 合成 |
| 拖动改大小 | live resize 期间打开 `presentsWithTransaction`，避免拉伸；nsh 的布局按批次提交，容器 frame 可能比窗口晚一帧（待验证） | 子窗口 `WM_SIZE` 里同步重配 swapchain；闪黑与否待验证 | 控件 `size_allocate` 里重建纹理，用旧纹理拉伸过渡（待验证） |

wgpu 的 dmabuf 导出需要走 wgpu-hal 的 Vulkan 互操作（`VK_KHR_external_memory_fd`、`VK_EXT_image_drm_format_modifier`），并把 `vk::Format`/`wgpu::TextureFormat` 映射到 DRM fourcc、与 GTK 可用的 modifier 取交集；gtk4-rs issue #1278 里社区已有一份 wgpu → dmabuf → GtkPicture 的实现可供参考（已确认存在，质量与适用性待验证）。**这条路径整体是待验证项**，工作量也大（要直接写 Vulkan 互操作代码），所以不放进 P0：P0 先用回读交付，并在 GNOME Wayland、KDE Wayland、X11 和 NVIDIA 专有驱动上记录每帧拷贝耗时（2560×1600 每帧约 16 MB，估算）与按键延迟；P2 再按实测决定是否做 dmabuf 或 `GtkGLArea`。GraphicsOffload 只在 Linux + Wayland 生效，且有透明、非矩形裁剪、复杂变换等限制（已确认，GTK 文档）。

```rust
pub enum FrameDelivery {
    SwapchainMetal,        // macOS
    SwapchainDx12Hwnd,     // Windows v1
    ReadbackTexture,       // Linux P0–P1
    DmabufTexture,         // Linux P2 候选（待验证）
    GlAreaFramebuffer,     // Linux P2 候选（待验证）
}
```

**无 GPU 环境**（设计）：虚拟机、远程桌面、没有 Vulkan 驱动的 Linux 上，自动回退到软件后端——Windows 用 WARP，Linux 用 llvmpipe/lavapipe 或 wgpu 的 GL 后端；macOS 的 Metal 总是可用。`berth doctor` 报告当前后端以及是否为软件回退；软件后端下延迟目标不适用。

## 7. 延迟预算（口径）

只承诺**软件内部**指标：「按键事件到达宿主视图」到「对应帧提交给 GPU/合成器」。原方案的「输入到光子 < 8 ms」做不到（已确认）：第三方高速摄像实测 macOS 上最快的终端约 29 ms（lkhrs，2022，kitty 调优后）；显示器扫描和合成器本身要占一帧以上；daemon 架构还多一段往返（按键 → daemon → PTY 回显 → daemon → 客户端）。

目标（估算，P0/P2 实测后修订）：按键到帧提交 p99 — macOS 8 ms、Windows 10 ms、Linux 12 ms。拆分项（设计）：宿主事件处理 ≤ 0.5 ms；IPC 往返（客户端 ↔ daemon，加 daemon ↔ `berth-pty` 一跳）≤ 1 ms；daemon 输入编码、解析与 delta 生成 ≤ 1 ms；客户端 delta 应用与实例构建 ≤ 1 ms；渲染提交 ≤ 2 ms；wgpu 额外开销约 1 ms（估算）。

## 7.1 命令块与注意力的装饰（设计）

命令块（[ADR-0015](decisions/ADR-0015-command-blocks-row-marks.md)）与注意力（[16](16-attention.md)）只在画布上加几种装饰，不改管线：失败命令的左侧色条与书签标记走背景 pass（按 `RowSemantic` 生成实例）；sticky command header 是画布顶部的一行覆盖层，内容取自当前视口上方最近一条命令的输入行；正则过滤视图由客户端从 `RenderGrid` 与按需拉取的历史行里选出匹配行，重排成一个只读的临时网格再画；未读提示环画在 pane 边框（属于宿主视图之外的 nsh 装饰，Windows 上不受 airspace 影响）。

## 8. Review diff 画布

diff 正文复用同一套渲染器和图集：行号列、增删着色、行内高亮是 cell 属性；tree-sitter 语法高亮放后台线程，结果作为样式区间喂给网格。虚拟化只构建可见行的实例（参考 Zed `uniform_list.rs` 的思路，只读）。批注锚点和 hunk 高亮在网格坐标里计算。文件树、评论卡片、批注输入框属于外壳，用 nsh 控件（见 [09](09-ui-blocks.md)）。

## 9. 渲染测试

离屏渲染到纹理，与金样图做像素比对（CJK、emoji、box drawing、下划线样式）；Metal、DX12、Vulkan 三个后端分别存基准，允许小容差；CI 用软件后端（Linux lavapipe、Windows WARP）（[11](11-testing-perf.md)）。
