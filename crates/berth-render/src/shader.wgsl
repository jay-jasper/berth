struct Globals {
    viewport: vec2<f32>,
    atlas: vec2<f32>,
    srgb: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var gray_atlas: texture_2d<f32>;
@group(0) @binding(2) var color_atlas: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct Inst {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) kind: u32,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
    // 圆角矩形：宽、高、半径（像素）。
    @location(3) @interpolate(flat) shape: vec3<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VsOut {
    let corner = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
    var px = inst.rect.xy + corner * inst.rect.zw;
    // 斜体（种类的 0x100 位）：上边往右、下边往左各挪高度的 1/8。
    if ((inst.kind & 0x100u) != 0u) {
        px.x += (0.5 - corner.y) * inst.rect.w * 0.25;
    }
    var o: VsOut;
    o.pos = vec4<f32>(px.x / g.viewport.x * 2.0 - 1.0, 1.0 - px.y / g.viewport.y * 2.0, 0.0, 1.0);
    o.uv = (inst.uv.xy + corner * (inst.uv.zw - inst.uv.xy)) / g.atlas;
    o.color = inst.color;
    o.kind = inst.kind & 0xffu;
    o.shape = vec3<f32>(inst.rect.zw, f32(inst.kind >> 16u));
    if (o.kind == 3u) {
        // 圆角矩形：uv 是矩形里的像素位置。
        o.uv = corner * inst.rect.zw;
    }
    return o;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

@fragment
fn fs(i: VsOut) -> @location(0) vec4<f32> {
    // 导数要在分支之前取（统一的控制流）：缩小的图按它选 mipmap 层。
    let duv_dx = dpdx(i.uv);
    let duv_dy = dpdy(i.uv);
    var rgb = i.color.rgb;
    if (g.srgb == 1u) {
        rgb = to_linear(rgb);
    }
    if (i.kind == 0u) {
        return vec4<f32>(rgb * i.color.a, i.color.a);
    }
    if (i.kind == 3u) {
        let half = i.shape.xy * 0.5;
        let r = min(i.shape.z, min(half.x, half.y));
        let q = abs(i.uv - half) - half + vec2<f32>(r, r);
        let d = length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
        let a = clamp(0.5 - d, 0.0, 1.0) * i.color.a;
        return vec4<f32>(rgb * a, a);
    }
    if (i.kind == 1u) {
        let a = textureSampleLevel(gray_atlas, samp, i.uv, 0.0).r * i.color.a;
        return vec4<f32>(rgb * a, a);
    }
    var c = textureSampleGrad(color_atlas, samp, i.uv, duv_dx, duv_dy);
    if (g.srgb == 1u && c.a > 0.0) {
        c = vec4<f32>(to_linear(c.rgb / c.a) * c.a, c.a);
    }
    return c;
}
