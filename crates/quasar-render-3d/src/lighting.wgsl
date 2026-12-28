// Shared Quasar 3D lighting: light and shadow records, their reserved
// bindings (group 0: 3 = lights, 5 = shadow depth array, 6 = shadow
// records, 21 = comparison sampler) and the forward shading loop. Included
// by render-3d's lit/surface shader and by other renderers (voxels) so every
// pass lights identically.
//
// `Lights.info`: x = light count, y = encode sRGB, z = clustered, w = 1 when
// colors that people chose (`chosen_color`) are decoded to linear light.
// `indirect`: x = 1 when light comes from the surroundings instead of
// `ambient`, y its strength, z that of reflections, w = 1 when solid things
// write how much of their light is ambient as alpha (`solid_alpha`).
// What reads those is in `indirect_none.wgsl` or `indirect.wgsl`.
// `fog`: rgb colour, a = enabled; `fogRange`: x start, y end (metres from the
// eye), z distance fog on. `fogHeight`: x base height, y density, z falloff,
// w scattering. `toon`: x bands, y softness, z rim, w shaft steps.
// Light records: `coneAttenuation` x/y inner/outer cone cosines, z falloff
// (0 smooth, 1 inverse square, 2 + e curve exponent e), w cookie bits.
// Clustered lighting splits space around the eye into a world-aligned
// grid (`clusterOrigin.xyz` minimum corner, `.w` cell size; `clusterDims.xyz`
// cells, `.w` first record holding cluster words). Cluster words are u32s
// packed 16 per `Light` record after the real lights: word 0 = global
// (directional) light count G, words 1..=G their indices, then per cell a
// (start word, count) pair, then the index lists. Fragments outside the grid
// shade every light, so clustering never changes how surfaces are lit. Fog
// that scatters light only asks the lights of the fragment's cell.
struct Light { positionKind: vec4<f32>, directionRange: vec4<f32>, colorIntensity: vec4<f32>, coneAttenuation: vec4<f32> }
// A box with a picture of its surroundings: rows of the matrix into the box
// (-1 to 1), where the picture was taken (w: its layer), and one over how far
// outside of the sides it fades out (w: strength).
struct Room { inside: array<vec4<f32>, 3>, place: vec4<f32>, fade: vec4<f32> }
struct Lights { ambient: vec4<f32>, eye: vec4<f32>, info: vec4<f32>, fog: vec4<f32>, fogRange: vec4<f32>, fogHeight: vec4<f32>, fogSunward: vec4<f32>, fogAhead: vec4<f32>, toon: vec4<f32>, clusterOrigin: vec4<f32>, clusterDims: vec4<f32>, indirect: vec4<f32>, bounce: array<vec4<f32>, 9>, roomInfo: vec4<f32>, rooms: array<Room, 8>, seen: mat4x4<f32>, lights: array<Light> }
// `settings`: x the light, y the layer, z bias, w bias along the normal.
// `sampling`: x size of a texel in the map, y how many the filter reaches, z
// strength, w = 1 for the smooth filter. `place`: xy the corner of the map in
// the layer, z its size there, w (of the record with a light's number) which
// map is the light's first, from 1. The others follow it.
struct Shadow { viewProjection: mat4x4<f32>, settings: vec4<f32>, sampling: vec4<f32>, place: vec4<f32> }
struct Shadows { info: vec4<f32>, maps: array<Shadow> }
@group(0) @binding(3) var<storage,read> lighting: Lights;
@group(0) @binding(5) var shadow_image: texture_depth_2d_array;
@group(0) @binding(21) var shadow_sampler: sampler_comparison;
@group(0) @binding(6) var<storage,read> shadows: Shadows;
fn safe_normal(v:vec3<f32>) -> vec3<f32> {
    let scale=max(max(abs(v.x),abs(v.y)),abs(v.z)); let scaled=v/max(scale,1e-30);
    return scaled*inverseSqrt(max(dot(scaled,scaled),1e-12));
}
fn decode_srgb(c:vec3<f32>)->vec3<f32> {return mix(c/12.92,pow((c+0.055)/1.055,vec3<f32>(2.4)),step(vec3<f32>(0.04045),c));}
fn encode_srgb(value:vec3<f32>)->vec3<f32> {let c=max(value,vec3<f32>(0.));return mix(c*12.92,1.055*pow(c,vec3<f32>(1./2.4))-0.055,step(vec3<f32>(0.0031308),c));}
// A color as someone chose it on a screen, as light.
fn decodes_colors()->bool {return lighting.info.w>0.5;}
// Brighter ones than a screen has keep how much brighter they are.
fn chosen_color(c:vec3<f32>)->vec3<f32> {
    if !decodes_colors() {return c;}
    let most=max(max(c.r,c.g),max(c.b,1.));return decode_srgb(max(c,vec3<f32>(0.))/most)*most;
}
// How much of the light of the last `lit_surface` was ambient.
var<private> ambient_share: f32 = 1.;
// The alpha of a solid thing.
fn solid_alpha()->f32 {if lighting.indirect.w<0.5 {return 1.;}return ambient_share;}
fn brightness(c:vec3<f32>)->f32 {return dot(c,vec3<f32>(0.2126,0.7152,0.0722));}
// How much of light from everywhere a surface mirrors: factors of its
// reflectance and of white (Karis, "Physically Based Shading on Mobile").
fn mirrored_share(roughness:f32,n_dot_v:f32)->vec2<f32> {
    let r=roughness*vec4<f32>(-1.,-0.0275,-0.572,0.022)+vec4<f32>(1.,0.0425,1.04,-0.04);
    let a=min(r.x*r.x,exp2(-9.28*n_dot_v))*r.x+r.y;
    return vec2<f32>(-1.04,1.04)*a+r.zw;
}
// The part of light from all around that is mirrored.
fn mirrored_part(specular:vec4<f32>,n_dot_v:f32)->vec3<f32> {
    let share=mirrored_share(clamp(specular.a,0.,1.),n_dot_v);
    // What a rough surface sends to itself comes out later.
    return (specular.rgb*share.x+share.y)*(1.+specular.rgb*(1./max(share.x+share.y,0.1)-1.));
}
// The part that never gets to the color below: what a plastic mirrors.
fn kept_out(specular:vec4<f32>,n_dot_v:f32)->vec3<f32> {
    return mirrored_part(vec4<f32>(min(specular.rgb,vec3<f32>(0.08)),specular.a),n_dot_v);
}
// GGX highlight for `specular` = reflectance at right angles and roughness,
// in units where a white matte surface facing the light gives 1.
fn glossy(n:vec3<f32>,l:vec3<f32>,view:vec3<f32>,specular:vec4<f32>)->array<vec3<f32>,2> {
    let h=safe_normal(l+view);let nl=clamp(dot(n,l),0.,1.);let nv=max(dot(n,view),1e-3);
    let nh=clamp(dot(n,h),0.,1.);let lh=clamp(dot(l,h),0.,1.);
    let roughness=clamp(specular.a,0.045,1.);let a=roughness*roughness;let a2=a*a;
    let d=nh*nh*(a2-1.)+1.;let spread=a2/(d*d);
    let shade=0.5/max(nl*sqrt(nv*nv*(1.-a2)+a2)+nv*sqrt(nl*nl*(1.-a2)+a2),1e-5);
    let glance=pow(1.-lh,5.)*clamp(50.*specular.g,0.,1.);
    let f=mix(specular.rgb,vec3<f32>(1.),glance);
    let lost=mix(min(specular.rgb,vec3<f32>(0.08)),vec3<f32>(1.),glance);
    let share=mirrored_share(roughness,nv);
    let again=1.+specular.rgb*(1./max(share.x+share.y,0.1)-1.);
    return array<vec3<f32>,2>(f*spread*shade*nl*again,lost);
}
// The weights of four texels in a row for a place between the middle two (a
// cubic B-spline), which has no steps or corners.
fn spline(t:f32)->vec4<f32> {
    let u=1.-t;let t2=t*t;let t3=t2*t;
    return vec4<f32>(u*u*u,3.*t3-6.*t2+4.,3.*(t+t2-t3)+1.,t3)/6.;
}
fn smooth_shadow(coord:vec2<f32>,layer:i32,depth:f32)->f32 {
    let size=vec2<f32>(textureDimensions(shadow_image));
    let place=coord*size-0.5;let base=floor(place);
    let x=spline(place.x-base.x);let y=spline(place.y-base.y);
    let a=base/size;let b=(base+2.)/size;
    // A gather gives the texels at (0,1), (1,1), (1,0), (0,0).
    let k00=textureGatherCompare(shadow_image,shadow_sampler,a,layer,depth);
    let k10=textureGatherCompare(shadow_image,shadow_sampler,vec2<f32>(b.x,a.y),layer,depth);
    let k01=textureGatherCompare(shadow_image,shadow_sampler,vec2<f32>(a.x,b.y),layer,depth);
    let k11=textureGatherCompare(shadow_image,shadow_sampler,b,layer,depth);
    return dot(k00,x.xyyx*y.yyxx)+dot(k10,x.zwwz*y.yyxx)+dot(k01,x.xyyx*y.wwzz)+dot(k11,x.zwwz*y.wwzz);
}
fn shadow_visibility(light_index:i32,n:vec3<f32>,position:vec3<f32>,receives:bool)->f32 {
    let count=i32(shadows.info.x);
    if !receives || count==0 || light_index>=i32(arrayLength(&shadows.maps)) {return 1.;}
    let first=i32(shadows.maps[light_index].place.w)-1;
    if first<0 {return 1.;}
    for(var j=first;j<count;j++) {
        let map=shadows.maps[j];if i32(map.settings.x)!=light_index {return 1.;}
        let projected=map.viewProjection*vec4<f32>(position+n*map.settings.w,1.);
        if projected.w<=0. {continue;}
        let p=projected.xyz/projected.w;var coord=p.xy*0.5+0.5;coord.y=1.-coord.y;
        // A light may have several maps (cascades, cube faces): the first one
        // that covers the point and its filter kernel decides.
        let margin=vec2<f32>(map.sampling.x*map.sampling.y);
        if p.z<0. || p.z>1. || any(coord<margin) || any(coord>1.-margin) {continue;}
        coord=map.place.xy+coord*map.place.z;
        if map.sampling.w>0.5 {return mix(1.,smooth_shadow(coord,i32(map.settings.y),p.z-map.settings.z),map.sampling.z);}
        var sum=0.;var weight=0.;let radius=i32(map.sampling.y);
        for(var y=-radius;y<=radius;y++) {for(var x=-radius;x<=radius;x++) {
            let tap=coord+vec2<f32>(f32(x),f32(y))*map.sampling.x*map.place.z;
            sum+=textureSampleCompareLevel(shadow_image,shadow_sampler,tap,i32(map.settings.y),p.z-map.settings.z);
            weight+=1.;
        }}
        return mix(1.,sum/weight,map.sampling.z);
    }
    return 1.;
}
fn light_word(index:u32)->u32 {
    let record=lighting.lights[u32(lighting.clusterDims.w)+index/16u];
    let k=index%16u;
    var v=record.positionKind;
    if k>=12u {v=record.coneAttenuation;} else if k>=8u {v=record.colorIntensity;} else if k>=4u {v=record.directionRange;}
    return bitcast<u32>(v[k%4u]);
}
// Cookie multiplier for a spot light: `ray` runs from the light to the
// point, `axis` is the spot direction and `cos_outer` the cone edge.
fn cookie_hash(p:vec2<f32>)->f32 {let h=sin(dot(p,vec2<f32>(127.1,311.7)))*43758.547;return h-floor(h);}
fn light_cookie(packed:u32,ray:vec3<f32>,axis:vec3<f32>,cos_outer:f32)->f32 {
    let along=dot(ray,axis);if along<=1e-3 {return 1.;}
    var helper=vec3<f32>(0.,1.,0.);if abs(axis.y)>0.99 {helper=vec3<f32>(1.,0.,0.);}
    let u=safe_normal(cross(axis,helper));let v=cross(axis,u);
    let tan_outer=sqrt(max(1.-cos_outer*cos_outer,1e-6))/max(cos_outer,1e-3);
    var uv=vec2<f32>(dot(ray,u),dot(ray,v))/(along*tan_outer);
    let count=f32((packed>>4u)&255u);let contrast=f32((packed>>12u)&255u)/255.;
    let angle=f32(packed>>20u)/4096.*6.2831853;let c=cos(angle);let s=sin(angle);
    uv=vec2<f32>(uv.x*c-uv.y*s,uv.x*s+uv.y*c);
    var pattern=1.;let kind=packed&15u;
    if kind==1u {pattern=0.5+0.5*cos(length(uv)*count*6.2831853);}
    else if kind==2u {pattern=0.5+0.5*cos(uv.x*count*3.1415927);}
    else if kind==3u {pattern=0.5+0.5*cos(atan2(uv.y,uv.x)*count);}
    else {let p=uv*count;let i=floor(p);let f=p-i;let w=f*f*(3.-2.*f);
        let a=cookie_hash(i);let b=cookie_hash(i+vec2<f32>(1.,0.));let cc=cookie_hash(i+vec2<f32>(0.,1.));let d=cookie_hash(i+vec2<f32>(1.,1.));
        let top=mix(a,b,w.x);pattern=mix(top,mix(cc,d,w.x),w.y);}
    return 1.-contrast+contrast*pattern;
}
// Distance, cone and cookie attenuation of positional light `light` at
// `position` (0 outside its range); `l` receives the unit direction to it.
fn light_attenuation(light:Light,position:vec3<f32>,l:ptr<function,vec3<f32>>)->f32 {
    let delta=light.positionKind.xyz-position;let distance_squared=dot(delta,delta);let range=light.directionRange.w;
    *l=safe_normal(delta);
    var attenuation=0.;
    let falloff=light.coneAttenuation.z;
    if falloff>1.5 {
        attenuation=pow(max(1.-sqrt(distance_squared)/range,0.),falloff-2.);
        if distance_squared>=range*range {attenuation=0.;}
    } else {
        let window=max(1.-distance_squared/(range*range),0.);attenuation=window*window;
        if falloff>0.5 {attenuation/=max(distance_squared,0.01);}
    }
    if attenuation<=0. {return 0.;}
    if light.positionKind.w>1.5 {
        attenuation*=smoothstep(light.coneAttenuation.y,light.coneAttenuation.x,dot(-*l,light.directionRange.xyz));
        let packed=bitcast<u32>(light.coneAttenuation.w);
        if packed!=0u && attenuation>0. {attenuation*=light_cookie(packed,-*l,light.directionRange.xyz,light.coneAttenuation.y);}
    }
    return attenuation;
}
// Toon band of a light amount in [0, 1].
fn toon_band(x:f32)->f32 {
    let bands=max(lighting.toon.x,1.);let scaled=clamp(x,0.,1.)*bands;let base=floor(scaled);
    let soft=max(lighting.toon.y,1e-3)*0.5;
    return min((base+smoothstep(0.5-soft,0.5+soft,scaled-base))/bands,1.);
}
// One light's contribution; `view` is the unit direction to the eye.
fn light_response(i:i32,base:vec3<f32>,n:vec3<f32>,geometric_normal:vec3<f32>,position:vec3<f32>,view:vec3<f32>,shading:f32,specular:vec4<f32>,receives:bool)->vec3<f32> {
    let light=lighting.lights[i];var l=-light.directionRange.xyz;var attenuation=1.;
    if light.positionKind.w>0.5 {
        attenuation=light_attenuation(light,position,&l);
        if attenuation<=0. {return vec3<f32>(0.);}
    }
    let diffuse=max(dot(n,l),0.);
    let radiance=light.colorIntensity.rgb*light.colorIntensity.a;
    if shading>2.5 && shading<3.5 {
        // Toon: quantise the light reaching the surface (diffuse, falloff
        // and shadow together) so shadows fall on band edges too.
        let amount=diffuse*attenuation*shadow_visibility(i,geometric_normal,position,receives);
        var response=base*toon_band(amount)*radiance;
        if diffuse>0. && specular.a>1. {
            let highlight=pow(max(dot(n,safe_normal(l+view)),0.),specular.a);
            response+=specular.rgb*step(0.5,highlight*amount)*radiance;
        }
        return response;
    }
    if shading>3.5 {
        if diffuse<=0. {return vec3<f32>(0.);}
        let shine=glossy(n,l,view,specular);
        return (base*(1.-shine[1])*diffuse+shine[0])*radiance*attenuation*shadow_visibility(i,geometric_normal,position,receives);
    }
    var response=base*diffuse;
    if shading>1.5 && diffuse>0. {response+=specular.rgb*pow(max(dot(n,safe_normal(l+view)),0.),specular.a);}
    return response*radiance*attenuation*shadow_visibility(i,geometric_normal,position,receives);
}
// Forward shading of `base` at `position` with shading normal `n` and
// geometric normal `geometric_normal` (for shadow bias). `shading`: 0 unlit,
// 1 diffuse, 2 Blinn-Phong, 3 toon, 4 realistic; `specular` = rgb +
// shininess, or for 4 reflectance + roughness, with `base` only what is matte.
fn lit_color(base:vec3<f32>,n:vec3<f32>,geometric_normal:vec3<f32>,position:vec3<f32>,shading:f32,specular:vec4<f32>,receives:bool)->vec3<f32> {
    return lit_surface(base,n,geometric_normal,position,shading,specular,receives,1.);
}
// `lit_color` where only the part `open` of light from around arrives.
fn lit_surface(base:vec3<f32>,n:vec3<f32>,geometric_normal:vec3<f32>,position:vec3<f32>,shading:f32,specular:vec4<f32>,receives:bool,open:f32)->vec3<f32> {
    ambient_share=0.;
    if shading<=0.5 {return base;}
    let view=safe_normal(lighting.eye.xyz-position);
    let around=light_around(base,n,geometric_normal,position,view,shading,specular,open);
    let result=around+direct_light(base,n,geometric_normal,position,view,shading,specular,receives);
    ambient_share=clamp(brightness(around)/max(brightness(result),1e-5),0.,1.);
    return result;
}
// What all lights add up to.
fn direct_light(base:vec3<f32>,n:vec3<f32>,geometric_normal:vec3<f32>,position:vec3<f32>,view:vec3<f32>,shading:f32,specular:vec4<f32>,receives:bool)->vec3<f32> {
    var result=vec3<f32>(0.);
    if shading>2.5 && shading<3.5 && lighting.toon.z>0. {
        result+=base*lighting.toon.z*smoothstep(0.55,0.8,1.-max(dot(n,view),0.));
    }
    if lighting.info.z>0.5 {
        let dims=vec3<i32>(lighting.clusterDims.xyz);
        let cell=vec3<i32>(floor((position-lighting.clusterOrigin.xyz)/lighting.clusterOrigin.w));
        if all(cell>=vec3<i32>(0)) && all(cell<dims) {
            let globals=light_word(0u);
            for(var j=0u;j<globals;j++) {result+=light_response(i32(light_word(1u+j)),base,n,geometric_normal,position,view,shading,specular,receives);}
            let entry=1u+globals+2u*u32(cell.x+dims.x*(cell.y+dims.y*cell.z));
            let start=light_word(entry);let count=light_word(entry+1u);
            for(var j=0u;j<count;j++) {result+=light_response(i32(light_word(start+j)),base,n,geometric_normal,position,view,shading,specular,receives);}
            return result;
        }
    }
    for(var i=0;i<i32(lighting.info.x);i++) {result+=light_response(i,base,n,geometric_normal,position,view,shading,specular,receives);}
    return result;
}
// Fraction of the view ray from the eye to `position` hidden by fog:
// distance fog and analytic exponential height fog.
fn fog_amount(position:vec3<f32>)->f32 {
    var keep=1.;
    let delta=position-lighting.eye.xyz;let distance=length(delta);
    if lighting.fogRange.z>0.5 {
        keep*=1.-clamp((distance-lighting.fogRange.x)/max(lighting.fogRange.y-lighting.fogRange.x,1e-3),0.,1.);
    }
    let density=lighting.fogHeight.y;
    if density>0. {
        let k=lighting.fogHeight.z;
        let at_eye=density*exp(clamp(-k*(lighting.eye.y-lighting.fogHeight.x),-80.,80.));
        let rise=k*delta.y;
        var depth=distance*at_eye;
        if abs(rise)>1e-4 {depth=distance*at_eye*(1.-exp(clamp(-rise,-80.,80.)))/rise;}
        keep*=exp(-max(depth,0.));
    }
    return 1.-keep;
}
// Fog density (extinction per metre) at `point`: distance fog spreads its
// fade evenly between start and end, height fog falls off with height.
fn fog_density(point:vec3<f32>)->f32 {
    var density=0.;
    if lighting.fogRange.z>0.5 {
        let distance=length(point-lighting.eye.xyz);
        if distance>=lighting.fogRange.x && distance<=lighting.fogRange.y {
            density+=1./max(lighting.fogRange.y-lighting.fogRange.x,1e-3);
        }
    }
    if lighting.fogHeight.y>0. {
        density+=lighting.fogHeight.y*exp(clamp(-lighting.fogHeight.z*(point.y-lighting.fogHeight.x),-80.,80.));
    }
    return density;
}
// Single scattering of light `i` towards the eye along the ray to
// `position`, with an isotropic phase function (1/4pi). Positional lights
// are sampled where the ray crosses their range; directional lights use the
// ray's optical depth, or shadow-marched density when shafts are on.
fn scatter_light(i:i32,position:vec3<f32>,dither:f32,optical_depth:f32)->vec3<f32> {
    let phase=0.0795775;
    let light=lighting.lights[i];
    let eye=lighting.eye.xyz;let delta=position-eye;let distance=length(delta);
    if distance<1e-4 {return vec3<f32>(0.);}
    let v=delta/distance;let radiance=light.colorIntensity.rgb*light.colorIntensity.a;
    if light.positionKind.w<0.5 {
        let steps=i32(lighting.toon.w);
        // In-scattering seen through the fog saturates at 1 - e^-depth.
        if steps<=0 {return radiance*phase*(1.-exp(-optical_depth));}
        let length=min(distance,200.);let step=length/f32(steps);
        var sum=0.;var seen=1.;
        for(var s=0;s<steps;s++) {
            let p=eye+v*((f32(s)+dither)*step);
            let density=fog_density(p)*step;
            sum+=shadow_visibility(i,vec3<f32>(0.),p,true)*seen*(1.-exp(-density));
            seen*=exp(-density);
        }
        return radiance*phase*sum;
    }
    // Clip the ray to the light's range sphere and sample it.
    let m=eye-light.positionKind.xyz;let b=dot(m,v);let range=light.directionRange.w;
    let h2=dot(m,m)-b*b;let s2=range*range-h2;
    if s2<=0. {return vec3<f32>(0.);}
    let s=sqrt(s2);let t0=max(-b-s,0.);let t1=min(-b+s,distance);
    if t1<=t0 {return vec3<f32>(0.);}
    var sum=0.;
    for(var k=0;k<6;k++) {
        let t=mix(t0,t1,(f32(k)+dither)/6.);
        let p=eye+v*t;var l=vec3<f32>(0.);
        // Fog between the eye and the sample dims what it scatters back.
        let seen=exp(-optical_depth*t/distance);
        sum+=light_attenuation(light,p,&l)*fog_density(p)*seen;
    }
    return radiance*phase*sum/6.*(t1-t0);
}
// The colour of distance and height fog at `position`: another one toward the
// sun, where there is one.
fn fog_color(position:vec3<f32>)->vec3<f32> {
    if lighting.fogSunward.w<=0. {return lighting.fog.rgb;}
    let toward=dot(safe_normal(position-lighting.eye.xyz),lighting.fogAhead.xyz);
    return mix(lighting.fog.rgb,lighting.fogSunward.rgb,pow(max(toward,0.),lighting.fogSunward.w));
}
// Fog over a lit colour (linear, before any sRGB encode).
fn apply_fog(color:vec3<f32>,position:vec3<f32>)->vec3<f32> {return blended_fog(color,position,1.);}
// `apply_fog` for a colour that is blended with what is behind it: only the
// part `own` of the fog's own light is added, since the rest is behind it
// already. 0 for light that is added, alpha for premultiplied colours.
fn blended_fog(color:vec3<f32>,position:vec3<f32>,own:f32)->vec3<f32> {
    if lighting.fog.a<0.5 {return color;}
    let f=fog_amount(position);ambient_share*=1.-f;
    var result=color*(1.-f)+fog_color(position)*f*own;
    let scattering=lighting.fogHeight.w;
    if scattering>0. && f>1e-4 && own>0. {
        let dither=fract(sin(dot(position,vec3<f32>(12.9898,78.233,37.719)))*43758.547);
        let depth=-log(max(1.-f,1e-6));
        var glow=vec3<f32>(0.);
        var clustered=false;
        if lighting.info.z>0.5 {
            let dims=vec3<i32>(lighting.clusterDims.xyz);
            let cell=vec3<i32>(floor((position-lighting.clusterOrigin.xyz)/lighting.clusterOrigin.w));
            if all(cell>=vec3<i32>(0)) && all(cell<dims) {
                clustered=true;
                let globals=light_word(0u);
                for(var j=0u;j<globals;j++) {glow+=scatter_light(i32(light_word(1u+j)),position,dither,depth);}
                let entry=1u+globals+2u*u32(cell.x+dims.x*(cell.y+dims.y*cell.z));
                let start=light_word(entry);let count=light_word(entry+1u);
                for(var j=0u;j<count;j++) {glow+=scatter_light(i32(light_word(start+j)),position,dither,depth);}
            }
        }
        if !clustered {
            for(var i=0;i<i32(lighting.info.x);i++) {glow+=scatter_light(i,position,dither,depth);}
        }
        result+=glow*scattering*own;
    }
    return result;
}
// Whether final colours are encoded to sRGB in the shader.
fn output_srgb()->bool {return lighting.info.y>0.5;}
