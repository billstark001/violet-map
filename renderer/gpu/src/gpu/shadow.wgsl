@group(1) @binding(1) var shadow_map: texture_depth_2d;
@group(1) @binding(2) var shadow_filter: sampler_comparison;

struct Caster {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) rect: vec4f,
    @location(2) @interpolate(flat) flags: vec2u,
}

@vertex
fn vs_shadow(@location(0) packed: vec4u, @location(2) uv: vec2f, @location(3) origin: vec3f,
             @location(5) flags: vec2u) -> Caster {
    let position = world_position(packed.xyz, origin);
    let sprite = sprite_at(packed.w, uv, flags.x);
    return Caster(daylight.light_proj * vec4f(position, 1.0), sprite.uv, sprite.rect, flags);
}

@fragment
fn fs_shadow(v: Caster) {
    _ = opaque_texel(v.uv, v.rect, v.flags);
}

fn sun_visibility(position: vec3f, n: vec3f, cosine: f32) -> f32 {
    if (cosine <= 0.0) { return 0.0; }
    // Scale the receiver offset with the footprint of the projected atlas.
    let offset = daylight.settings.x * (0.19 + 0.55 * (1.0 - cosine));
    let p = daylight.light_proj * vec4f(position + n * offset, 1.0);
    let uv = p.xy * vec2f(0.5, -0.5) + 0.5;
    if (any(uv <= vec2f(0.0)) || any(uv >= vec2f(1.0)) || p.z < 0.0 || p.z > 1.0) { return 1.0; }
    if (daylight.settings.z < 0.5) {
        return textureSampleCompareLevel(shadow_map, shadow_filter, uv, p.z);
    }
    let d = vec2f(0.85, 0.35) * daylight.settings.y;
    let e = vec2f(-d.y, d.x);
    return 0.25 * (textureSampleCompareLevel(shadow_map, shadow_filter, uv + d, p.z)
                 + textureSampleCompareLevel(shadow_map, shadow_filter, uv - d, p.z)
                 + textureSampleCompareLevel(shadow_map, shadow_filter, uv + e, p.z)
                 + textureSampleCompareLevel(shadow_map, shadow_filter, uv - e, p.z));
}
