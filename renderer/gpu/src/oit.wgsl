// Shared 16-sample optical thickness integral. Materials supply SceneVertex
// and glass_surface. All inputs and the output use display-space RGB.
@group(0) @binding(2) var opaque_depth: texture_depth_2d;
@group(0) @binding(4) var bins0: texture_2d<f32>;
@group(0) @binding(5) var bins1: texture_2d<f32>;
@group(0) @binding(6) var bins2: texture_2d<f32>;
@group(0) @binding(7) var bins3: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(xy * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

fn visible_surface(v: SceneVertex) -> vec4f {
    let surface = glass_surface(v);
    if (surface.a <= 0.0 || v.clip.z > textureLoad(opaque_depth, vec2i(v.clip.xy), 0)) { discard; }
    return surface;
}

fn view_depth(z: f32) -> f32 {
    // Both projections already use WebGPU's [0, 1] depth interval.
    let v = camera.inv_proj * vec4<f32>(0.0, 0.0, z, 1.0);
    return -v.z / v.w;
}

fn optical_thickness(alpha: f32) -> f32 {
    return -log(max(1.0 - alpha, 0.000001));
}

@fragment
fn fs_bounds(v: SceneVertex) -> @location(0) vec4<f32> {
    let p = v.clip;
    let alpha = visible_surface(v).a;
    return record_bounds(p, alpha);
}

fn bin_position(p: vec4<f32>) -> f32 {
    let bounds = read_bounds(p);
    if (p.z > -bounds.z) { discard; }
    let visible_far = min(bounds.y, view_depth(-bounds.z));
    let span = max(visible_far + bounds.x, 0.00001);
    return clamp((view_depth(p.z) + bounds.x) / span, 0.0, 1.0) * 15.0;
}

struct Bins {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) c: vec4<f32>,
    @location(3) d: vec4<f32>,
}

@fragment
fn fs_bins(v: SceneVertex) -> Bins {
    let p = v.clip;
    let alpha = visible_surface(v).a;
    let x = vec4<f32>(bin_position(p));
    let thickness = optical_thickness(alpha);
    return Bins(
        thickness * saturate(vec4<f32>(1.0, 2.0, 3.0, 4.0) - x),
        thickness * saturate(vec4<f32>(5.0, 6.0, 7.0, 8.0) - x),
        thickness * saturate(vec4<f32>(9.0, 10.0, 11.0, 12.0) - x),
        thickness * saturate(vec4<f32>(13.0, 14.0, 15.0, 16.0) - x),
    );
}

fn prefix_at(index: i32, pixel: vec2<i32>) -> f32 {
    if (index < 0) { return 0.0; }
    if (index < 4) { return textureLoad(bins0, pixel, 0)[index]; }
    if (index < 8) { return textureLoad(bins1, pixel, 0)[index - 4]; }
    if (index < 12) { return textureLoad(bins2, pixel, 0)[index - 8]; }
    return textureLoad(bins3, pixel, 0)[index - 12];
}

@fragment
fn fs_color(v: SceneVertex) -> @location(0) vec4<f32> {
    let p = v.clip;
    let surface = visible_surface(v);
    let x = bin_position(p);
    let index = i32(floor(x));
    let f = fract(x);
    let pixel = vec2<i32>(p.xy);
    // Subtract this fragment's ramp before interpolating the prefix in front of it.
    let a = prefix_at(index - 1, pixel);
    let b = prefix_at(index, pixel) - optical_thickness(surface.a) * (1.0 - f);
    let transmission = exp(-max(mix(a, b, f), 0.0));
    return vec4<f32>(surface.rgb * surface.a, surface.a) * transmission;
}

// The composite phase reuses the first two bin slots for the accumulation
// and opaque views. The fourth still contains total optical thickness.
fn composite(pixel: vec2i) -> vec4f {
    let base = textureLoad(bins1, pixel, 0);
    let sum = textureLoad(bins0, pixel, 0);
    let transmission = exp(-textureLoad(bins3, pixel, 0).a);
    let coverage = 1.0 - transmission;
    var transparent_color = vec3<f32>(0.0);
    if (sum.a > 0.000001) {
        transparent_color = sum.rgb * (coverage / sum.a);
    }
    return base * transmission + vec4<f32>(transparent_color, coverage);
}
