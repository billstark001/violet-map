struct SceneVertex {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) tint: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) flags: vec2<u32>,
}

fn make_vertex(position: vec3f, color: vec4f, light: vec2f, sprite: Sprite, flags: vec2u) -> SceneVertex {
    return SceneVertex(camera.view_proj * vec4<f32>(position, 1.0), vec4f(color.rgb * vertex_light(light), color.a),
                       sprite.uv, sprite.rect, flags);
}

fn lit(v: SceneVertex, texel: vec4<f32>, translucent: bool) -> vec4<f32> {
    return texel * v.tint;
}
