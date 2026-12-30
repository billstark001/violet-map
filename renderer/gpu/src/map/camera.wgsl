struct Camera {
    view_proj: mat4x4<f32>, // eye-relative, includes the sub-block residual
    inv_proj: mat4x4<f32>,
    tick: u32,
    debug_sources: u32,
    eye: vec4f,             // xyz, nonzero if transparent draws are present
    fog: vec4f,             // rgb, near
    environment: vec4f,     // environmental start/end, tile radius, edge fog end
    viewport: vec4f,        // canvas width & height, bounded OIT width & height
    mask_rect: vec4f,       // XZ origin, reciprocal width & depth
}
@group(0) @binding(0) var<uniform> camera: Camera;
