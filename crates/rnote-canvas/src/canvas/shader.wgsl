struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var tex_sampler: sampler;
/// What was drawn before the paper.
@group(1) @binding(0) var below: texture_2d<f32>;

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.pos = vec4<f32>(in.pos, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

fn premultiplied_gamma(in: VertexOut) -> vec4<f32> {
    return textureSample(tex, tex_sampler, in.uv) * in.color;
}

fn linear_from_gamma(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

@fragment
fn fs_gamma_framebuffer(in: VertexOut) -> @location(0) vec4<f32> {
    return premultiplied_gamma(in);
}

@fragment
fn fs_linear_framebuffer(in: VertexOut) -> @location(0) vec4<f32> {
    let c = premultiplied_gamma(in);
    if c.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(linear_from_gamma(c.rgb / c.a) * c.a, c.a);
}

fn gamma_from_linear(rgb: vec3<f32>) -> vec3<f32> {
    let cutoff = rgb < vec3<f32>(0.0031308);
    let lower = rgb * vec3<f32>(12.92);
    let higher = vec3<f32>(1.055) * pow(rgb, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(higher, lower, cutoff);
}

/// Has to match `on_paper` of the engine, which exports use.
fn on_paper(color: vec3<f32>, in: VertexOut) -> vec3<f32> {
    let tile = textureSample(tex, tex_sampler, in.uv).rgb;
    let strength = in.color.a;
    let hollow = 0.5 * tile.r * strength;
    let highlight = 0.5 * tile.g * strength;
    let dark = max(1.0 - 3.3 * dot(color, vec3<f32>(0.299, 0.587, 0.114)), 0.0);
    return color * (1.0 - hollow - highlight)
        + hollow * vec3<f32>(0.25, 0.2, 0.14)
        + highlight * vec3<f32>(0.99, 0.97, 0.93)
        + (tile.b - 0.5) * dark * strength;
}

@fragment
fn fs_paper_gamma_framebuffer(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureLoad(below, vec2<i32>(in.pos.xy), 0);
    return vec4<f32>(on_paper(color.rgb, in), color.a);
}

@fragment
fn fs_paper_linear_framebuffer(in: VertexOut) -> @location(0) vec4<f32> {
    let color = textureLoad(below, vec2<i32>(in.pos.xy), 0);
    let paper = on_paper(gamma_from_linear(color.rgb), in);
    return vec4<f32>(linear_from_gamma(clamp(paper, vec3<f32>(0.0), vec3<f32>(1.0))), color.a);
}
