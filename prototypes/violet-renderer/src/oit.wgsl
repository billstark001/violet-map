// Same 16-sample optical thickness integral as packages/web/src/render/oitShaders.ts.
// All color targets use display-space RGB.
struct Camera {
    view_proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    lighting: vec4<f32>, // ambient, sky darkening, animation tick, reserved
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var opaque_depth: texture_depth_2d;
@group(0) @binding(3) var depth_bounds: texture_2d<f32>;
@group(0) @binding(4) var bins0: texture_2d<f32>;
@group(0) @binding(5) var bins1: texture_2d<f32>;
@group(0) @binding(6) var bins2: texture_2d<f32>;
@group(0) @binding(7) var bins3: texture_2d<f32>;
@group(0) @binding(8) var accumulation: texture_2d<f32>;
@group(0) @binding(9) var opaque_color: texture_2d<f32>;

@group(0) @binding(10) var<storage,read> sprites: array<vec4<f32>>;

struct SceneVertex {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) tint: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) light: vec2<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) flags: vec2<u32>,
}

@vertex
fn vs_scene(@location(0) packed: vec4<u32>, @location(1) color: vec4<f32>,
            @location(2) uv: vec2<f32>, @location(3) origin: vec3<f32>,
            @location(4) light: vec2<f32>, @location(5) flags: vec2<u32>) -> SceneVertex {
    let position = origin + (vec3<f32>(packed.xyz) / 65535.0 * 18.0 - 1.0);
    let header = vec2<u32>(sprites[packed.w].xy);
    let frame = sprites[header.x + u32(camera.lighting.z) % header.y];
    // WebGL packs ordinary atlas coordinates and tiled rects into UNORM16.
    let rect = floor(frame * 65535.0 + 0.5) / 65535.0;
    let mapped = floor(mix(frame.xy, frame.zw, uv) * 65535.0 + 0.5) / 65535.0;
    return SceneVertex(camera.view_proj * vec4<f32>(position, 1.0), color,
                       select(mapped, uv, flags.x != 0u), light, rect, flags);
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(xy * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

fn sample_sprite(v: SceneVertex) -> vec4<f32> {
    var coord = v.uv;
    if (v.flags.x != 0u) {
        let tile = clamp(fract(coord), vec2<f32>(0.001), vec2<f32>(0.999));
        coord = mix(v.rect.xy, v.rect.zw, tile);
    }
    let dims = vec2<i32>(textureDimensions(atlas));
    let pixel = min(vec2<i32>(coord * vec2<f32>(dims)), dims - 1);
    return textureLoad(atlas, pixel, 0);
}

fn lit(v: SceneVertex, texel: vec4<f32>) -> vec4<f32> {
    let light = max(v.light.y, v.light.x * camera.lighting.y);
    let brightness = mix(camera.lighting.x, 1.0, light);
    return vec4<f32>(texel.rgb * v.tint.rgb * brightness, texel.a * v.tint.a);
}

@fragment
fn fs_opaque(v: SceneVertex) -> @location(0) vec4<f32> {
    let texel = sample_sprite(v);
    if (texel.a <= select(0.001, 0.5, v.flags.y != 0u)) { discard; }
    return lit(v, texel);
}

fn glass_surface(v: SceneVertex) -> vec4<f32> {
    if (v.clip.z > textureLoad(opaque_depth, vec2<i32>(v.clip.xy), 0)) { discard; }
    let texel = sample_sprite(v);
    if (texel.a <= 0.01) { discard; }
    return lit(v, texel);
}

fn view_depth(z: f32) -> f32 {
    // Both projections already use WebGPU's [0, 1] depth interval.
    let v = camera.inv_proj * vec4<f32>(0.0, 0.0, z, 1.0);
    return -v.z / v.w;
}

fn optical_thickness(alpha: f32) -> f32 {
    return -log(max(1.0 - alpha, 0.000001));
}

// MAX blending over (-1e20, 0, -1, 0) records the nearest and farthest
// transparent surfaces and the nearest fully opaque fragment in this layer.
@fragment
fn fs_bounds(v: SceneVertex) -> @location(0) vec4<f32> {
    let p = v.clip;
    let alpha = glass_surface(v).a;
    let depth = view_depth(p.z);
    return vec4<f32>(-depth, depth, select(-1.0, -p.z, alpha >= 0.999999), 0.0);
}

fn bin_position(p: vec4<f32>) -> f32 {
    let bounds = textureLoad(depth_bounds, vec2<i32>(p.xy), 0);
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
    let alpha = glass_surface(v).a;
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
    let surface = glass_surface(v);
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

@fragment
fn fs_composite(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(p.xy);
    let base = textureLoad(opaque_color, pixel, 0);
    let sum = textureLoad(accumulation, pixel, 0);
    let transmission = exp(-textureLoad(bins3, pixel, 0).a);
    let coverage = 1.0 - transmission;
    var transparent_color = vec3<f32>(0.0);
    if (sum.a > 0.000001) {
        transparent_color = sum.rgb * (coverage / sum.a);
    }
    return base * transmission + vec4<f32>(transparent_color, coverage);
}
