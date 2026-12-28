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
// What was drawn so far, and how far away it is in the alpha.
@group(0) @binding(29) var behind_image: texture_2d<f32>;
@group(0) @binding(7) var<storage,read> instanceData: Instances;
// What is seen through a material `thickness` thick, bent by it and blurred
// where it is rough.
fn seen_through(position:vec3<f32>,n:vec3<f32>,draw:InstanceData,thickness:f32,reflectance:f32,roughness:f32)->vec3<f32> {
    let here=draw.viewProjection*vec4<f32>(position,1.);
    let root=sqrt(clamp(reflectance,0.,0.9));let index=(1.+root)/(1.-root);
    let bent=refract(-safe_normal(lighting.eye.xyz-position),n,1./index);
    let scale=(length(draw.model[0].xyz)+length(draw.model[1].xyz)+length(draw.model[2].xyz))/3.;
    let exit=draw.viewProjection*vec4<f32>(position+bent*thickness*scale,1.);
    let size=vec2<f32>(textureDimensions(behind_image));
    let straight=here.xy/here.w*vec2<f32>(0.5,-0.5)+0.5;
    var at=clamp(exit.xy/max(exit.w,1e-4)*vec2<f32>(0.5,-0.5)+0.5,vec2<f32>(0.),vec2<f32>(1.));
    // What is in front of it isn't seen through it.
    if textureLoad(behind_image,vec2<i32>(min(at*size,size-1.)),0).a<here.w {at=straight;}
    let level=roughness*clamp(index*2.-2.,0.,1.)*f32(textureNumLevels(behind_image)-1u);
    let low=floor(level);
    return mix(textureSampleLevel(behind_image,surroundings_sampler,at,low).rgb,
        textureSampleLevel(behind_image,surroundings_sampler,at,ceil(level)).rgb,level-low);
}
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
    // Bumps packed as two numbers: the third follows from them.
    if sampled.z<-0.99 {sampled.z=sqrt(max(1.-dot(sampled.xy,sampled.xy),0.));}
    sampled=vec3<f32>(sampled.xy*draw.normalMap.z,sampled.z);sampled.y*=draw.normalMap.w;
    return safe_normal(tangent*sampled.x+cross(n,tangent)*handedness*sampled.y+n*sampled.z);
}
// Its normal without bumps, toward the side that is seen.
fn plain_normal(world_normal:vec3<f32>,draw:InstanceData,front:bool)->vec3<f32> {
    let n=safe_normal(world_normal);
    return select(n,-n,(u32(draw.options.z)&2u)!=0u && !front);
}
// What the material says about a place.
fn material_surface(draw:InstanceData,uv:vec2<f32>,position:vec3<f32>,normal:vec3<f32>,vertex_color:vec4<f32>)->Surface {
    var texel=textureSample(image,image_sampler,uv);
    if draw.options.y>0.5 {texel=vec4<f32>(decode_srgb(texel.rgb),texel.a);}
    var base=texel*draw.tint*vertex_color;if (u32(draw.options.z)&4u)!=0u {base.a=1.;}
    var s:Surface;s.color=base.rgb;s.opacity=base.a;s.normal=normal;
    if draw.options.x>0.5 {s.normal=material_normal(normal,uv,position,draw);}
    s.glow=textureSample(emissive_image,image_sampler,uv).rgb;if draw.extra.y>0.5 {s.glow=decode_srgb(s.glow);}
    s.glow*=draw.emissiveCutoff.rgb;
    let finish=textureSample(finish_image,image_sampler,uv).rgb;
    let glass=unpack2x16float(bitcast<u32>(draw.extra.w));
    s.metal=draw.specularShininess.x*finish.b;s.roughness=max(draw.specularShininess.y*finish.g,0.);
    s.reflectance=draw.specularShininess.z;s.openness=mix(1.,finish.r,draw.specularShininess.w);
    s.thickness=glass.x;s.transmission=glass.y;
    return s;
}
// The color of a surface in the light of the scene. Its last numbers, from
// `metal` on, count for realistic materials.
fn shown_surface(draw:InstanceData,s:Surface,position:vec3<f32>,geometric_normal:vec3<f32>)->vec4<f32> {
    let n=s.normal;let receives=fract(draw.options.z/2.)*2.>=0.5;
    let turning=dpdx(n);let rising=dpdy(n);
    if s.opacity<draw.emissiveCutoff.a {discard;}
    var color=s.color;var specular=draw.specularShininess;var open=1.;
    var through=vec3<f32>(0.);var kept=1.;
    if draw.options.x>3.5 {
        // Bumps smaller than a pixel make it rougher instead of glittering.
        let bumps=min(0.5*(dot(turning,turning)+dot(rising,rising)),0.18);
        let roughness=sqrt(sqrt(min(pow(s.roughness,4.)+bumps,1.)));
        specular=vec4<f32>(mix(vec3<f32>(s.reflectance),color,s.metal),roughness);
        color*=1.-s.metal;open=s.openness;
        if s.transmission>0. {
            let nv=max(dot(n,safe_normal(lighting.eye.xyz-position)),1e-3);
            let part=color*s.transmission*(1.-kept_out(specular,nv));
            through=part*seen_through(position,n,draw,s.thickness,s.reflectance,s.roughness);
            kept=1.-brightness(part);color*=1.-s.transmission;
        }
    }
    var result=lit_surface(color,n,geometric_normal,position,draw.options.x,specular,receives,open);
    ambient_share*=brightness(result)/max(brightness(result+s.glow),1e-5);
    result+=s.glow;result=blended_fog(result,position,kept*select(1.,select(s.opacity,0.,draw.extra.z<1.5),draw.extra.z>0.5));
    // It has its own fog already.
    result+=through;if output_srgb() {result=encode_srgb(result);}
    // Solid things tell how much of their light is ambient.
    if draw.options.z>=8. && lighting.indirect.w>0.5 {return vec4<f32>(result,solid_alpha());}
    return vec4<f32>(result,s.opacity);
}
