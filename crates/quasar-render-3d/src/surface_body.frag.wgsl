// Forward lighting, normal mapping and explicit directional/spot shadows.
struct InstanceData {
    viewProjection: mat4x4<f32>, model: mat4x4<f32>, tint: vec4<f32>,
    specularShininess: vec4<f32>, emissiveCutoff: vec4<f32>, options: vec4<f32>, normalMap: vec4<f32>,
    extra: vec4<f32>,
}
struct Instances { items: array<InstanceData> }
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(16) var image_sampler: sampler;
@group(0) @binding(4) var normal_image: texture_2d<f32>;
@group(0) @binding(20) var normal_sampler: sampler;
@group(0) @binding(22) var emissive_image: texture_2d<f32>;
// Red: how open a place is; green: roughness; blue: metal.
@group(0) @binding(23) var finish_image: texture_2d<f32>;
@group(0) @binding(7) var<storage,read> instanceData: Instances;
fn material_normal(n:vec3<f32>,uv:vec2<f32>,position:vec3<f32>,draw:InstanceData)->vec3<f32> {
    if draw.options.w<0.5 || draw.normalMap.z<=0. {return n;}
    let mapped_uv=uv*draw.normalMap.xy;
    let dx=dpdx(mapped_uv);let dy=dpdy(mapped_uv);let px=dpdx(position);let py=dpdy(position);
    let determinant=dx.x*dy.y-dx.y*dy.x;
    if abs(determinant)<1e-10 {return n;}
    var tangent=(px*dy.y-py*dx.y)/determinant;let bitangent=(py*dx.x-px*dy.x)/determinant;
    tangent=safe_normal(tangent-n*dot(n,tangent));if dot(tangent,tangent)<0.1 {return n;}
    let handedness=select(1.,-1.,dot(cross(n,tangent),bitangent)<0.);
    var sampled=textureSample(normal_image,normal_sampler,mapped_uv).xyz*2.-1.;
    sampled=vec3<f32>(sampled.xy*draw.normalMap.z,sampled.z);sampled.y*=draw.normalMap.w;
    return safe_normal(tangent*sampled.x+cross(n,tangent)*handedness*sampled.y+n*sampled.z);
}
@fragment fn main(@location(0) uv:vec2<f32>,@location(1) position:vec3<f32>,@location(2) world_normal:vec3<f32>,@location(3) vertex_color:vec4<f32>,@location(7) @interpolate(flat) instance:u32,@builtin(front_facing) front:bool)->@location(0) vec4<f32> {
    let draw=instanceData.items[instance];var texel=textureSample(image,image_sampler,uv);
    if draw.options.y>0.5 {texel=vec4<f32>(decode_srgb(texel.rgb),texel.a);}
    var base=texel*draw.tint*vertex_color;if (u32(draw.options.z)&4u)!=0u {base.a=1.;}
    if base.a<draw.emissiveCutoff.a {discard;}
    var geometric_normal=safe_normal(world_normal);
    if (u32(draw.options.z)&2u)!=0u && !front {geometric_normal=-geometric_normal;}
    var n=geometric_normal;
    if draw.options.x>0.5 {n=material_normal(geometric_normal,uv,position,draw);}
    let receives=fract(draw.options.z/2.)*2.>=0.5;
    let finish=textureSample(finish_image,image_sampler,uv).rgb;
    let turning=dpdx(n);let rising=dpdy(n);
    var color=base.rgb;var specular=draw.specularShininess;var open=1.;
    if draw.options.x>3.5 {
        let metal=draw.specularShininess.x*finish.b;
        // Bumps smaller than a pixel make it rougher instead of glittering.
        let bumps=min(0.5*(dot(turning,turning)+dot(rising,rising)),0.18);
        let smooth_one=max(draw.specularShininess.y*finish.g,0.);
        let roughness=sqrt(sqrt(min(pow(smooth_one,4.)+bumps,1.)));
        specular=vec4<f32>(mix(vec3<f32>(draw.specularShininess.z),color,metal),roughness);
        color*=1.-metal;open=mix(1.,finish.r,draw.specularShininess.w);
    }
    var result=lit_surface(color,n,geometric_normal,position,draw.options.x,specular,receives,open);
    var glow=textureSample(emissive_image,image_sampler,uv).rgb;if draw.extra.y>0.5 {glow=decode_srgb(glow);}
    glow*=draw.emissiveCutoff.rgb;ambient_share*=brightness(result)/max(brightness(result+glow),1e-5);
    result+=glow;result=blended_fog(result,position,select(1.,select(base.a,0.,draw.extra.z<1.5),draw.extra.z>0.5));if output_srgb() {result=encode_srgb(result);}
    // Solid things tell how much of their light is ambient.
    if draw.options.z>=8. && lighting.indirect.w>0.5 {base.a=solid_alpha();}
    return vec4<f32>(result,base.a);
}
