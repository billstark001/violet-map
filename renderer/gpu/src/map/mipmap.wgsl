@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var linear_filter: sampler;

struct Quad {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vertex(@builtin(vertex_index) i: u32) -> Quad {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Quad(vec4f(uv * vec2f(2.0,-2.0) + vec2f(-1.0,1.0),0.0,1.0),uv);
}

@fragment
fn fragment(v: Quad) -> @location(0) vec4f {
    return textureSampleLevel(image,linear_filter,v.uv,0.0);
}
