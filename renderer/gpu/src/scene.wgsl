// Native offscreen scenes and the standalone WebGPU viewer.
struct Camera {
    view_proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    tick: u32,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(10) var<storage,read> sprites: array<vec4<f32>>;

struct Sprite {
    uv: vec2f,
    rect: vec4f,
}

fn world_position(packed: vec3u, origin: vec3f) -> vec3f {
    // Match mesher::unpack_position. Adjacent sections must share the
    // same world plane even though 65535 is not divisible by 18.
    let local = vec3f(packed) / 65535.0 * 18.0 - 1.0;
    let start = select(local, vec3f(0.0), packed == vec3u(3641u));
    return origin + select(start, vec3f(16.0), packed == vec3u(61894u));
}

fn sprite_at(id: u32, uv: vec2f, tiled: u32) -> Sprite {
    let header = vec2<u32>(sprites[id].xy);
    let frame = sprites[header.x + camera.tick % header.y];
    // The streaming mesh format packs ordinary atlas coordinates and tiled rects into UNORM16.
    let rect = floor(frame * 65535.0 + 0.5) / 65535.0;
    let mapped = floor(mix(frame.xy, frame.zw, uv) * 65535.0 + 0.5) / 65535.0;
    return Sprite(select(mapped, uv, tiled != 0u), rect);
}

@vertex
fn vs_scene(@location(0) packed: vec4<u32>, @location(1) color: vec4<f32>,
            @location(2) uv: vec2<f32>, @location(3) origin: vec3<f32>,
            @location(4) light: vec2<f32>, @location(5) flags: vec2<u32>) -> SceneVertex {
    let position = world_position(packed.xyz, origin);
    let sprite = sprite_at(packed.w, uv, flags.x);
    return make_vertex(position, color, light, sprite, flags);
}

fn sample_sprite(uv: vec2f, rect: vec4f, tiled: u32) -> vec4<f32> {
    var coord = uv;
    if (tiled != 0u) {
        let tile = clamp(fract(coord), vec2<f32>(0.001), vec2<f32>(0.999));
        coord = mix(rect.xy, rect.zw, tile);
    }
    let dims = vec2<i32>(textureDimensions(atlas));
    let pixel = min(vec2<i32>(coord * vec2<f32>(dims)), dims - 1);
    return textureLoad(atlas, pixel, 0);
}

fn opaque_texel(uv: vec2f, rect: vec4f, flags: vec2u) -> vec4f {
    let texel = sample_sprite(uv, rect, flags.x);
    if (texel.a <= select(0.001, 0.5, flags.y != 0u)) { discard; }
    return texel;
}

@fragment
fn fs_opaque(v: SceneVertex) -> @location(0) vec4<f32> {
    let texel = opaque_texel(v.uv, v.rect, v.flags);
    return lit(v, texel, false);
}

fn glass_surface(v: SceneVertex) -> vec4<f32> {
    let texel = sample_sprite(v.uv, v.rect, v.flags.x);
    if (texel.a <= 0.01) { discard; }
    return lit(v, texel, true);
}

@fragment
fn fs_composite(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return composite(vec2i(p.xy));
}
