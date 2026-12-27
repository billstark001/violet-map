// The first triangle covers the background. Star quads are instanced in
// direction space, independent of the terrain draw distance and world origin.
struct Sky {
    clip: mat4x4<f32>,
    inverse: mat4x4<f32>,
    top: vec4<f32>,
    horizon: vec4<f32>,
    sun: vec4<f32>,
};
@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var sun_image: texture_2d<f32>;
@group(0) @binding(2) var moon_image: texture_2d<f32>;

struct Vertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) ray: vec3<f32>,
    @location(1) @interpolate(flat) star: u32
}

fn hash(i: u32) -> u32 {
    let a = (i ^ (i >> 15u)) * 2246822507u;
    let b = (a ^ (a >> 13u)) * 3266489909u;
    return b ^ (b >> 16u);
}

@vertex fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> Vertex {
    if instance == 0u {
        let xy = array(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.))[i];
        let p = vec4(xy, 0., 1.);
        return Vertex(p,(sky.inverse * p).xyz,0u);
    }
    let seed = hash(1337u + instance);
    let y = 0.16 + f32(seed) * (0.84 / 4294967295.);
    let angle = f32(hash(seed)) * (6.2831853 / 4294967295.);
    let r = sqrt(max(0., 1.-y*y));
    let dir = vec3(cos(angle)*r,y,sin(angle)*r);
    let offset = array(vec2(-1.,-1.),vec2(1.,-1.),vec2(1.,1.),vec2(-1.,-1.),vec2(1.,1.),vec2(-1.,1.))[i];
    let center = sky.clip * vec4(dir, 1.);
    return Vertex(center + vec4(offset * sky.top.w * center.w, 0., 0.), dir, 1u);
}

// Rotate the texture's +Z normal onto the inward facing plane at 850 blocks.
fn body(image: texture_2d<f32>, direction:vec3<f32>, ray:vec3<f32>, size:f32) -> vec3<f32> {
    let facing = dot(ray,direction);
    if facing < 0.98 {return vec3(0.);}
    let p = (ray/facing - direction) * (850./size);
    let uv = vec2(0.5) + (p.xy + direction.xy * p.z / (1. - direction.z)) * vec2(1.,-1.);
    if any(uv < vec2(0.)) || any(uv >= vec2(1.)) {return vec3(0.);}
    let t=textureLoad(image,vec2<i32>(uv*vec2<f32>(textureDimensions(image))),0);
    return t.rgb * t.a;
}

@fragment fn fragment(v: Vertex) -> @location(0) vec4<f32> {
    let day = sky.horizon.w;
    let night = saturate((0.55-day)/0.55);
    if v.star != 0u {return vec4(0.867,0.902,1.,night*0.85);}
    let dir = normalize(v.ray);
    let vertical = smoothstep(-0.08,0.58,dir.y);
    let sun = sky.sun.xyz;
    let sunset = max(0., 1.-abs(sun.y)/0.34)*min(1.,day*1.6);
    let glow = pow(max(dot(dir,sun),0.),18.)*sunset;
    let edge = (1.-vertical)*smoothstep(-0.12,0.24,dir.y)*sunset;
    var rgb=mix(sky.horizon.rgb,sky.top.rgb,vertical);
    rgb=mix(rgb,vec3(1.,0.48,0.16),clamp(glow*0.75+edge*0.38,0.,0.78));
    rgb=mix(rgb,vec3(0.012,0.016,0.035),night*0.86);
    rgb+=body(sun_image,sun,dir,180.)*saturate(day*1.2);
    rgb+=body(moon_image,-sun,dir,120.)*(night*0.8);
    return vec4(rgb,1.);
}
