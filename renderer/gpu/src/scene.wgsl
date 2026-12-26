// Native offscreen scenes and the standalone WebGPU viewer.
struct Camera {
    view_proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    lighting: vec4<f32>, // ambient, sky darkening, animation tick, reserved
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var atlas: texture_2d<f32>;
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
    // The streaming mesh format packs ordinary atlas coordinates and tiled rects into UNORM16.
    let rect = floor(frame * 65535.0 + 0.5) / 65535.0;
    let mapped = floor(mix(frame.xy, frame.zw, uv) * 65535.0 + 0.5) / 65535.0;
    return SceneVertex(camera.view_proj * vec4<f32>(position, 1.0), color,
                       select(mapped, uv, flags.x != 0u), light, rect, flags);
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
    let texel = sample_sprite(v);
    if (texel.a <= 0.01) { discard; }
    return lit(v, texel);
}

@fragment
fn fs_composite(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return composite(vec2i(p.xy));
}
