struct Daylight {
    light_proj: mat4x4f,
    direction: vec4f, // w is zero for a standalone surface function
    settings: vec4f,  // world units per shadow texel, inverse size, soft filter, reserved
}
@group(1) @binding(0) var<uniform> daylight: Daylight;

// User API. All RGB values crossing this boundary are in display space.
struct Surface {
    position: vec3f,
    normal: vec3f,
    texel: vec4f,
    tint: vec3f,
    light: vec2f,
    vanilla: vec3f,
    sun: vec3f,
    visibility: f32,
    daylight: vec3f,
    depth: f32,
    tick: u32,
    cutout: bool,
    translucent: bool,
}

struct SceneVertex {
    @builtin(position) @invariant clip: vec4f,
    @location(0) tint: vec4f,
    @location(1) uv: vec2f,
    @location(2) world: vec3f,
    @location(3) @interpolate(flat) rect: vec4f,
    @location(4) @interpolate(flat) flags: vec2u,
    @location(5) light: vec2f,
    @location(6) baked: vec3f,
}

fn make_vertex(position: vec3f, color: vec4f, light: vec2f, sprite: Sprite, flags: vec2u) -> SceneVertex {
    return SceneVertex(camera.view_proj * vec4f(position, 1.0), vec4f(color.rgb * vertex_light(light), color.a),
                       sprite.uv, position, sprite.rect, flags, light, color.rgb);
}

// Approximate linear diffuse lighting with a square/sqrt transfer. Avoid
// counting vanilla's axis shading a second time on sunlit walls. AO and
// biome tint are packed together, so retain both in the albedo estimate.
fn sunlit(v: SceneVertex, texel: vec3f, n: vec3f, direct: f32) -> vec3f {
    let axis = dot(n * n, vec3f(0.6, select(0.5, 1.0, n.y > 0.0), 0.8));
    let albedo = texel * min(v.baked / axis, vec3f(1.0));
    let open = mix(0.38, 1.0, v.light.x * v.light.x);
    let sky = vec3f(0.105, 0.166, 0.305) * open * (0.68 + 0.32 * n.y);
    let bounce = vec3f(0.144, 0.134, 0.116) * (1.0 - n.y) * open;
    let beam = vec3f(1.04, 0.93, 0.77) * direct;
    let lamplight = v.light.y * v.light.y * vec3f(1.0, 0.70, 0.47);
    return albedo * min(sqrt(sky + bounce + beam + lamplight), vec3f(1.15));
}

fn lit(v: SceneVertex, texel: vec4f, translucent: bool) -> vec4f {
    // WebGPU framebuffer Y grows down. Respect sloped roofs, stairs and
    // crossed vegetation quads without expanding the packed mesh format.
    let n = normalize(cross(dpdy(v.world), dpdx(v.world)));
    let vanilla = texel.rgb * v.tint.rgb;
    let sun = daylight.direction.xyz;
    var visibility = 1.0;
    var rgb = vanilla;
    if (daylight.direction.w > 0.0) {
        let cosine = max(dot(n, sun), 0.0);
        visibility = sun_visibility(v.world, n, cosine);
        rgb = sunlit(v, texel.rgb, n, cosine * visibility);
    }
    let surface = Surface(v.world, n, texel, v.baked, v.light, vanilla, sun, visibility,
                          rgb, view_depth(v.clip.z), camera.tick, v.flags.y != 0u, translucent);
    return vec4f(saturate(shade(surface)), texel.a * v.tint.a);
}
