// Light from around without a picture of the surroundings: the same from
// every side. Ends `lighting.wgsl`; `indirect.wgsl` is the other ending.
fn light_around(base:vec3<f32>,n:vec3<f32>,geometric_normal:vec3<f32>,position:vec3<f32>,view:vec3<f32>,shading:f32,specular:vec4<f32>,open:f32)->vec3<f32> {
    if shading>3.5 {
        let nv=max(dot(n,view),1e-3);
        return (base*(1.-kept_out(specular,nv))+mirrored_part(specular,nv))*lighting.ambient.rgb*open;
    }
    return base*lighting.ambient.rgb*open;
}
