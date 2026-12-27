// Overlay shading feeds the same depth and optical-thickness passes as terrain.
struct Frame {
    viewport_light:vec4f,
    sky:vec4f,
}
struct Instance {
    model:mat4x4f,
    normal:mat4x4f,
    color:vec4f,
    mode:vec4f,
    pbr:vec4f,
    emission:vec4f,
    uv:vec4f,
    other:vec4f,
}
@group(1) @binding(0) var<uniform> frame:Frame;
@group(1) @binding(1) var<uniform> item:Instance;
@group(1) @binding(2) var albedo:texture_2d<f32>;
@group(1) @binding(3) var color_sampler:sampler;
@group(1) @binding(4) var metallic_roughness:texture_2d<f32>;
@group(1) @binding(5) var mr_sampler:sampler;
@group(1) @binding(6) var bump:texture_2d<f32>;
@group(1) @binding(7) var normal_sampler:sampler;
@group(1) @binding(8) var occlusion:texture_2d<f32>;
@group(1) @binding(9) var ao_sampler:sampler;
@group(1) @binding(10) var emissive:texture_2d<f32>;
@group(1) @binding(11) var glow_sampler:sampler;
@group(1) @binding(12) var<storage,read> extra_uv:array<vec4f>;

struct SceneVertex {
    @builtin(position) @invariant clip:vec4f,
    @location(0) position:vec3f,
    @location(1) normal:vec3f,
    @location(2) uv:vec4f,
    @location(3) color:vec4f,
    @location(4) tangent:vec4f,
    @location(5) @interpolate(linear) line:vec3f,
    @location(6) uv23:vec4f,
}
fn billboard(v:vec3f)->vec3f {
    let axes=transpose(camera.view_proj);
    let right=normalize(axes[0].xyz);
    let up=normalize(axes[1].xyz);
    return mat3x3f(right,up,cross(right,up))*v;
}

@vertex fn vs_overlay(@builtin(vertex_index) index:u32,@location(0) pos:vec3f,@location(1) n:vec3f,@location(2) uv:vec2f,
                     @location(3) color:vec4f,@location(4) uv1:vec2f,@location(5) tangent:vec4f)->SceneVertex{
    let origin=item.model[3].xyz-camera.eye.xyz;
    let basis=mat3x3f(item.model[0].xyz,item.model[1].xyz,item.model[2].xyz);
    var local=basis*pos;
    var normal=(item.normal*vec4f(n,0.0)).xyz;
    if item.mode.z>0.0 {
        local=billboard(basis*(pos-vec3f(item.other.zw,0.0)));
        normal=billboard(normal);
    }
    var v:SceneVertex;
    v.position=origin+local;
    v.normal=normal;
    v.color=color;
    v.uv=vec4f(uv,uv1);
    if item.mode.x==0.0 && (any(item.uv>=vec4f(2.0)) || item.other.x>=2.0) {
        v.uv23=extra_uv[index];
    }
    v.tangent=vec4f(basis*tangent.xyz,tangent.w*item.other.y);
    v.clip=camera.view_proj*vec4f(v.position,1.0);
    if item.mode.x!=0.0 {
        // Each segment is a screen-aligned capsule. Clip the centerline against
        // the near plane before perspective division to avoid inverted ribbons.
        var a=v.clip;
        var b=camera.view_proj*vec4f(origin+n,1.0);
        if a.z<0.0 && b.z<0.0 { v.clip=vec4f(0.0,0.0,-1.0,1.0); return v; }
        if a.z<0.0 { a=mix(a,b,-a.z/(b.z-a.z)); }
        if b.z<0.0 { b=mix(b,a,-b.z/(a.z-b.z)); }
        let dims=frame.viewport_light.xy;
        let delta=(b.xy/b.w-a.xy/a.w)*dims*0.5;
        let span=length(delta);
        let dir=select(vec2f(1.0,0.0),delta/max(span,0.00001),span>0.00001);
        let center=mix(a,b,uv.x);
        let unit=dims.y*0.5/abs(camera.inv_proj[1].y*center.w);
        let radius=max(0.0001,abs(item.mode.x)*0.5*select(1.0,unit,item.mode.x>0.0));
        let end=uv.x*2.0-1.0;
        let offset=(end*dir+uv.y*vec2f(-dir.y,dir.x))*radius*2.0/dims;
        v.clip=vec4f(center.xy+offset*center.w,center.zw);
        v.line=vec3f(uv.x*span/radius+end,uv.y,span/radius);
    }
    return v;
}
fn coords(v:SceneVertex, uv_set:f32)->vec2f {
    let pair=select(v.uv,v.uv23,uv_set>=2.0);
    return select(pair.xy,pair.zw,uv_set==1.0 || uv_set==3.0);
}
fn linear_space(c:vec3f)->vec3f {
    return select(c/12.92,pow((c+0.055)/1.055,vec3f(2.4)),c>vec3f(0.04045));
}
fn display_space(c:vec3f)->vec3f {
    return select(c*12.92,1.055*pow(max(c,vec3f(0.0)),vec3f(1.0/2.4))-0.055,c>vec3f(0.0031308));
}
fn glass_surface(v:SceneVertex)->vec4f{
    if item.mode.x!=0.0 {
        let delta=vec2f(v.line.x-clamp(v.line.x,0.0,v.line.z),v.line.y);
        if dot(delta,delta)>1.0 { discard; }
        if item.other.x < -1.5 {return item.color;}
        let rgba=v.color*item.color;
        return vec4f(display_space(rgba.rgb),rgba.a);
    }
    // Solid walls use display-space colors; image planes and GLB colors are
    // multiplied and lit in linear space before compositing.
    if item.other.x < -1.5 { return item.color; }
    let texel=textureSample(albedo,color_sampler,coords(v,item.uv.x));
    let base=vec4f(linear_space(texel.rgb),texel.a)*item.color*v.color;
    let dx=dpdx(v.position);
    let dy=dpdy(v.position);
    let geometric=cross(dy,dx);
    let has_normal=dot(v.normal,v.normal)>0.000001;
    var normal=normalize(select(geometric,v.normal,has_normal));
    let forward=dot(normal,geometric)>=0.0;
    let alpha=select(base.a,1.0,item.pbr.x>=0.0);
    var rgb=base.rgb;
    if item.mode.y>0.0 {
        let mr=textureSample(metallic_roughness,mr_sampler,coords(v,item.uv.y));
        let metallic=item.pbr.y*mr.b;
        let rough=max(0.045,item.pbr.z*mr.g);
        let ao=mix(1.0,textureSample(occlusion,ao_sampler,coords(v,item.uv.w)).r,item.emission.w);
        let glow=item.emission.rgb*linear_space(textureSample(emissive,glow_sampler,coords(v,item.other.x)).rgb);
        if item.uv.z>=0.0 {
            let st=coords(v,item.uv.z);
            let map=textureSample(bump,normal_sampler,st).xyz*2.0-1.0;
            var tangent=v.tangent.xyz;
            var bitangent=cross(normal,tangent)*v.tangent.w;
            let sx=dpdx(st);
            let sy=dpdy(st);
            if v.tangent.w==0.0 {
                let sign_uv=sign(sx.x*sy.y-sx.y*sy.x);
                tangent=(dx*sy.y-dy*sx.y)*sign_uv;
                bitangent=(dy*sx.x-dx*sy.x)*sign_uv;
            }
            if dot(tangent,tangent)>0.0000001 && dot(bitangent,bitangent)>0.0000001 {
                normal=normalize(mat3x3f(normalize(tangent),normalize(bitangent),normal)*vec3f(map.xy*item.pbr.w,map.z));
            }
        }
        normal=select(-normal,normal,forward);
        let sun=normalize(vec3f(0.4,1.0,0.25));
        let eye=normalize(-v.position);
        let half_dir=normalize(eye+sun);
        let nl=saturate(dot(normal,sun));
        let nv=max(0.0001,dot(normal,eye));
        let nh=saturate(dot(normal,half_dir));
        let vh=saturate(dot(eye,half_dir));
        let f0=mix(vec3f(0.04),base.rgb,metallic);
        let fresnel=f0+(1.0-f0)*pow(1.0-vh,5.0);
        let a2=rough*rough*rough*rough;
        let d=nh*nh*(a2-1.0)+1.0;
        let distribution=a2/max(0.000001,3.141593*d*d);
        let visibility=0.5/max(0.000001,nl*sqrt(nv*nv*(1.0-a2)+a2)+nv*sqrt(nl*nl*(1.0-a2)+a2));
        let diffuse=base.rgb*(1.0-metallic)/3.141593;
        let hemisphere=mix(vec3f(0.2462,0.2462,0.3185),frame.sky.rgb,0.5*normal.y+0.5);
        rgb=glow+diffuse*hemisphere*frame.viewport_light.z*ao
           +nl*frame.viewport_light.w*(diffuse+distribution*visibility*fresnel);
    }
    if base.a<item.pbr.x || (item.mode.w>0.0 && !forward) { discard; }
    return vec4f(display_space(rgb),alpha);
}
@fragment fn fs_opaque(v:SceneVertex)->@location(0) vec4f { return glass_surface(v); }
