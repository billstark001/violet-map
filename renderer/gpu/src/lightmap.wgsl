@group(0) @binding(8) var lightmap: texture_2d<f32>;
@group(0) @binding(9) var lightmap_sampler: sampler;

// Recover LightCoordsUtil's 4.4 fixed point bytes from our [sky, block]
// UNORM mesh. The client reads them as RG8_UNORM, then adds half a texel.
fn vertex_light(light: vec2f) -> vec3f {
    let uv = round(light.yx * 240.0) / 255.0 + 0.5 / 16.0;
    return textureSampleLevel(lightmap, lightmap_sampler, min(uv, vec2f(15.5 / 16.0)), 0.0).rgb;
}
