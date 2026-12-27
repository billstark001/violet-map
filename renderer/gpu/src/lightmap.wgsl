@group(0) @binding(8) var lightmap: texture_2d<f32>;
@group(0) @binding(9) var lightmap_sampler: sampler;

// The mesh encodes [sky, block] as level / 15. Sample at texel centers,
// preserving the fractional levels from smooth lighting on partial faces.
fn vertex_light(light: vec2f) -> vec3f {
    return textureSampleLevel(lightmap, lightmap_sampler, (light.yx * 15.0 + 0.5) / 16.0, 0.0).rgb;
}
