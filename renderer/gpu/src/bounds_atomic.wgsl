// Browser fallback for devices lacking float32-blendable. Use window depth
// [0, 1] for all extrema: u32 ordering stays monotonic even when orthographic
// view depth is negative. Complement minima so every word can clear to zero.
struct Extrema {
    near_bits: atomic<u32>,
    far_bits: atomic<u32>,
    opaque_bits: atomic<u32>,
}
@group(0) @binding(3) var<storage, read_write> extrema: array<Extrema>;

fn pixel_index(p: vec4f) -> u32 {
    return u32(p.x) + u32(p.y) * textureDimensions(opaque_depth).x;
}

fn record_bounds(p: vec4f, alpha: f32) -> vec4f {
    let i = pixel_index(p);
    let z = bitcast<u32>(abs(p.z));
    atomicMax(&extrema[i].near_bits, ~z);
    atomicMax(&extrema[i].far_bits, z);
    if (alpha >= 0.999999) {
        atomicMax(&extrema[i].opaque_bits, ~z);
    }
    return vec4f(0.0);
}

fn read_bounds(p: vec4f) -> vec4f {
    let i = pixel_index(p);
    let near_z = view_depth(bitcast<f32>(~atomicLoad(&extrema[i].near_bits)));
    let far_z = view_depth(bitcast<f32>(atomicLoad(&extrema[i].far_bits)));
    let opaque_z = bitcast<f32>(min(~atomicLoad(&extrema[i].opaque_bits), bitcast<u32>(1.0)));
    return vec4f(-near_z, far_z, -opaque_z, 0.0);
}
