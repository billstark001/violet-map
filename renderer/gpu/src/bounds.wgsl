// MAX blending over (-1e20, -1e20, -1, 0) records the nearest and farthest
// transparent surfaces and the nearest fully opaque fragment in this layer.
@group(0) @binding(3) var depth_bounds: texture_2d<f32>;

fn record_bounds(p: vec4f, alpha: f32) -> vec4f {
    let depth = view_depth(p.z);
    return vec4f(-depth, depth, select(-1.0, -p.z, alpha >= 0.999999), 0.0);
}

fn read_bounds(p: vec4f) -> vec4f {
    return textureLoad(depth_bounds, vec2i(p.xy), 0);
}
