// The camera and the optical-thickness passes are shared with overlays.
// The texture group can switch from the shared atlas to one top map tile.
@group(0) @binding(10) var<storage, read> sprites: array<vec4f>;
@group(0) @binding(11) var mask_image: texture_2d<f32>;
@group(0) @binding(12) var mask_sampler: sampler;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

struct SceneVertex {
    @builtin(position) @invariant clip: vec4f,
    @location(0) tint: vec4f,
    @location(1) uv: vec2f,
    @location(3) @interpolate(flat) rect: vec4f,
    @location(4) @interpolate(flat) flags: vec2u,
    @location(5) relative: vec3f,
    @location(6) mask_uv: vec2f,
}

@vertex
fn vs_scene(@location(0) packed: vec4u, @location(1) raw_uv: vec2u,
            @location(2) rect: vec4f, @location(3) tint: vec4f,
            @location(4) light: vec2f, @location(5) flags: vec2u,
            @location(6) origin: vec3f) -> SceneVertex {
    let normalized = vec3f(packed.xyz) / 65535.0;
    var local = normalized * 18.0 - 1.0;
    if (flags.x >= 2u) {
        let side = select(16.0, 512.0, flags.x == 3u);
        local = normalized * vec3f(side, 4096.0, side) - vec3f(0.0, 2048.0, 0.0);
    }
    let relative = (origin - camera.eye.xyz) + local;
    let mask_uv = ((origin.xz - camera.mask_rect.xy) + local.xz) * camera.mask_rect.zw;
    var uv = vec2f(raw_uv);
    if (flags.x != 1u) {
        uv /= 65535.0;
        if (packed.w != 0u) {
            let header = vec2u(sprites[packed.w].xy);
            if (header.y > 1u) {
                let base = sprites[header.x];
                let frame = sprites[header.x + camera.tick % header.y];
                let local_uv = saturate((uv - base.xy) / max(base.zw - base.xy, vec2f(0.00001)));
                uv = mix(frame.xy, frame.zw, local_uv);
            }
        }
    }
    return SceneVertex(camera.view_proj * vec4f(relative,1.0), vec4f(tint.rgb * vertex_light(light),tint.a), uv, rect, flags, relative, mask_uv);
}

fn sample_sprite(v: SceneVertex) -> vec4f {
    // Compute UV gradients before fract to avoid a high mip level at tile seams.
    let scale = select(vec2f(1.0), v.rect.zw - v.rect.xy, v.flags.x == 1u);
    let dx = dpdx(v.uv) * scale;
    let dy = dpdy(v.uv) * scale;
    if (v.flags.x == 2u || (v.flags.x == 3u && v.flags.y == 1u)) { return vec4f(1.0); }
    var uv = v.uv;
    if (v.flags.x == 1u) {
        let tile = clamp(fract(uv), vec2f(0.001), vec2f(0.999));
        uv = mix(v.rect.xy, v.rect.zw, tile);
    }
    let dims = vec2f(textureDimensions(atlas));
    if (textureNumLevels(atlas) > 1u) {
        return textureSampleGrad(atlas, atlas_sampler, uv, dx, dy);
    }
    let pixel = clamp(vec2i(uv*dims), vec2i(0), vec2i(dims)-1);
    return textureLoad(atlas, pixel, 0);
}

fn lit(v: SceneVertex, texel: vec4f) -> vec4f {
    var rgb = texel.rgb * v.tint.rgb;
    if (camera.mask_rect.z > 0.0 && all(v.mask_uv >= vec2f(0.0)) && all(v.mask_uv <= vec2f(1.0))) {
        let m = textureSampleLevel(mask_image, mask_sampler, v.mask_uv, 0.0);
        rgb = rgb * (1.0 - m.a) + m.rgb;
    }
    let cylindrical = max(length(v.relative.xz), abs(v.relative.y));
    let distances = vec2f(length(v.relative), cylindrical);
    let starts = vec2f(camera.environment.x, camera.fog.w);
    let ends = camera.environment.yw;
    // Disabled bands arrive as an empty interval, including in top views.
    let fog = select(vec2f(0.0), saturate((distances - starts) / max(ends - starts, vec2f(0.0001))), ends > starts);
    if (camera.debug_sources != 0u) {
        if (max(fog.x, fog.y) >= 1.0) { return vec4f(0.0, 0.0, 0.0, texel.a); }
        var source = vec3f(0.0, 1.0, 0.0); // Full
        if (v.flags.x == 2u) {
            source = select(vec3f(1.0, 0.0, 0.0), vec3f(1.0, 1.0, 0.0), v.flags.y == 4u);
            if (v.flags.y == 2u) { source = vec3f(0.0, 1.0, 1.0); }
        }
        if (v.flags.x == 3u) { source = vec3f(1.0, 0.0, 1.0); }
        return vec4f(source, texel.a);
    }
    return vec4f(mix(rgb, camera.fog.rgb, max(fog.x, fog.y)), texel.a);
}

@fragment
fn fs_opaque(v: SceneVertex) -> @location(0) vec4f {
    let texel = sample_sprite(v);
    // A coarse prefetch tile can straddle the planned radius even with both fog bands off.
    if (v.flags.x == 3u && camera.environment.z > 0.0 && length(v.relative.xz) > camera.environment.z) { discard; }
    let threshold = select(select(0.001, 0.5, v.flags.x == 0u && v.flags.y != 0u), 0.05, v.flags.x == 3u);
    if (texel.a <= threshold) { discard; }
    return lit(v, texel);
}

fn glass_surface(v: SceneVertex) -> vec4f {
    let texel = sample_sprite(v);
    if (texel.a <= 0.01) { discard; }
    return lit(v, texel);
}

@fragment
fn fs_composite(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let pixel = min(vec2i(p.xy * (camera.viewport.zw / camera.viewport.xy)), vec2i(camera.viewport.zw)-1);
    if (camera.eye.w == 0.0) { return textureLoad(bins1, pixel, 0); }
    return composite(pixel);
}
