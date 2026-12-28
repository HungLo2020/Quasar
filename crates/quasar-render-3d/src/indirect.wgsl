// Light from the surroundings: the sky or a room mirrored in smooth things
// and softly lighting rough ones, and light that bounced off the scene. Ends
// `lighting.wgsl`, after `octahedron.wgsl`.
@group(0) @binding(24) var surroundings: texture_2d_array<f32>;
@group(0) @binding(25) var surroundings_sampler: sampler;
@group(0) @binding(26) var bounced_light: texture_2d<f32>;
@group(0) @binding(27) var bounced_distance: texture_2d<f32>;
// The last frame, and how far away everything in it was in the alpha.
@group(0) @binding(28) var last_frame: texture_2d<f32>;

// Sharp at level 0, rougher up to level 4; level 5 is what a matte surface
// facing `dir` gets.
fn surroundings_level(dir:vec3<f32>,layer:i32,level:i32)->vec4<f32> {
    let size=f32(textureDimensions(surroundings).x>>u32(level));
    return textureSampleLevel(surroundings,surroundings_sampler,octa_at(dir,size)/size,layer,f32(level));
}
fn surroundings_mirrored(dir:vec3<f32>,layer:i32,roughness:f32)->vec3<f32> {
    let level=clamp(roughness,0.,1.)*4.;let low=i32(level);
    let a=surroundings_level(dir,layer,low).rgb;
    if low>=4 {return a;}
    return mix(a,surroundings_level(dir,layer,low+1).rgb,level-f32(low));
}
fn sky_light(n:vec3<f32>)->vec3<f32> {return surroundings_level(n,0,5).rgb;}

// Light that bounced to `position` as the points of one level know it, and
// whether they know any.
fn bounced_in(level:i32,position:vec3<f32>,n:vec3<f32>,view:vec3<f32>)->vec4<f32> {
    let origin=lighting.bounce[1+level*2].xyz;let spacing=lighting.bounce[1+level*2].w;
    let dims=vec3<i32>(lighting.bounce[0].xyz);let turn=vec3<i32>(lighting.bounce[2+level*2].xyz);
    let place=position+(n*0.7+view*0.3)*spacing*0.25;
    let at=clamp((place-origin)/spacing,vec3<f32>(0.),vec3<f32>(dims)-1.001);
    let first=vec3<i32>(at);let part=at-vec3<f32>(first);
    let light_size=vec2<f32>(textureDimensions(bounced_light));
    let distance_size=vec2<f32>(textureDimensions(bounced_distance));
    var sum=vec3<f32>(0.);var total=0.;
    for(var i=0;i<8;i++) {
        let step=vec3<i32>(i&1,(i>>1u)&1,(i>>2u)&1);
        let cell=first+step;
        let slot=(cell+turn)%dims;
        let corner=vec2<f32>(f32(slot.x+slot.y*dims.x),f32(slot.z+level*dims.z));
        let probe=origin+vec3<f32>(cell)*spacing;
        let near=mix(1.-part,part,vec3<f32>(step));
        var weight=near.x*near.y*near.z;
        // One behind the surface knows little about its light.
        let facing=dot(safe_normal(probe-position),n)*0.5+0.5;
        weight*=facing*facing+0.05;
        // Nor does one behind a wall. Far away points can miss a room, and
        // then all of them together look better than the one that sees most.
        let to=(place-probe)/spacing;let far=length(to);
        let seen=textureSampleLevel(bounced_distance,surroundings_sampler,(corner*16.+octa_at(to/max(far,1e-4),16.))/distance_size,0.).xy;
        if far>seen.x {
            let spread=max(abs(seen.y-seen.x*seen.x),0.0004);
            let past=far-seen.x;let chance=spread/(spread+past*past);
            weight*=max(pow(chance,5.),select(0.005,0.00005,level==0));
        }
        let light=textureSampleLevel(bounced_light,surroundings_sampler,(corner*8.+octa_at(n,8.))/light_size,0.);
        // One inside of something knows nothing.
        weight*=light.a;
        sum+=sqrt(max(light.rgb,vec3<f32>(0.)))*weight;total+=weight;
    }
    if total<=1e-10 {return vec4<f32>(0.);}
    let mean=sum/total;
    return vec4<f32>(mean*mean,1.);
}
// How many steps inside the points of a level `position` is.
fn bounced_edge(level:i32,position:vec3<f32>)->f32 {
    let across=(position-lighting.bounce[1+level*2].xyz)/lighting.bounce[1+level*2].w;
    let edge=min(across,lighting.bounce[0].xyz-1.-across);
    return min(edge.x,min(edge.y,edge.z));
}
fn bounced_levels()->i32 {return i32(lighting.bounce[2].w);}
// Light that bounced to `position`, and how sure that is. Where the points
// close by end, those further apart go on.
fn bounced(position:vec3<f32>,n:vec3<f32>,view:vec3<f32>)->vec4<f32> {
    var sum=vec3<f32>(0.);var left=1.;
    for(var level=0;level<bounced_levels();level++) {
        let part=smoothstep(0.,1.,bounced_edge(level,position)+0.5);
        if part<=0. {continue;}
        let here=bounced_in(level,position,n,view);
        sum+=here.rgb*here.a*part*left;left*=1.-here.a*part;
        if left<0.004 {break;}
    }
    if left>=1. {return vec4<f32>(0.);}
    return vec4<f32>(sum/(1.-left),(1.-left)*lighting.bounce[0].w);
}

// What the rooms `position` is in show in the direction `dir`: color and how
// much it covers of what is outside.
fn rooms_mirrored(position:vec3<f32>,dir:vec3<f32>,roughness:f32)->vec4<f32> {
    var color=vec3<f32>(0.);var covered=0.;
    for(var i=0;i<i32(lighting.roomInfo.x);i++) {
        if covered>0.995 {break;}
        let room=lighting.rooms[i];
        let p=vec4<f32>(position,1.);
        let place=vec3<f32>(dot(room.inside[0],p),dot(room.inside[1],p),dot(room.inside[2],p));
        let deep=1.+(1.-abs(place))*room.fade.xyz;
        let part=clamp(min(deep.x,min(deep.y,deep.z)),0.,1.)*room.fade.w*(1.-covered);
        if part<=0. {continue;}
        let at=clamp(place,vec3<f32>(-1.),vec3<f32>(1.));
        // Where the way hits the walls, as seen from the middle.
        let way=vec3<f32>(dot(room.inside[0].xyz,dir),dot(room.inside[1].xyz,dir),dot(room.inside[2].xyz,dir));
        let exits=(octa_sign3(way)-at)/select(way,vec3<f32>(1e-6),abs(way)<vec3<f32>(1e-6));
        let far=max(min(abs(exits.x),min(abs(exits.y),abs(exits.z))),0.);
        let toward=safe_normal(position+dir*far-room.place.xyz);
        // Rough reflections don't care which wall.
        let turned=safe_normal(mix(toward,dir,roughness*roughness));
        color+=surroundings_mirrored(turned,i32(room.place.w),roughness)*part;
        covered+=part;
    }
    return vec4<f32>(color,covered);
}
// What the last frame shows in the direction `dir` from `position`, and how
// sure that is.
fn screen_mirrored(position:vec3<f32>,n:vec3<f32>,dir:vec3<f32>,view:vec3<f32>,roughness:f32)->vec4<f32> {
    let nothing=vec4<f32>(0.);
    // What faces away from the camera, and so what rays towards it hit, was
    // not seen.
    let toward=1.-smoothstep(0.,0.5,dot(dir,view));
    let wanted=lighting.roomInfo.y*toward*(1.-smoothstep(0.3,0.5,roughness));
    if wanted<=0. {return nothing;}
    let from_here=lighting.seen*vec4<f32>(position,1.);
    if from_here.w<=0. {return nothing;}
    let start=from_here+lighting.seen*vec4<f32>(n*(from_here.w*0.004+0.002),0.);
    let along=lighting.seen*vec4<f32>(dir,0.);
    // Up to just in front of the camera.
    var far=lighting.roomInfo.w;
    if along.w<0. {far=min(far,start.w*0.95/-along.w);}
    let end=start+along*far;
    let a=start.xyz/start.w;let b=end.xyz/end.w;
    var line=b.xy-a.xy;
    // Up to the edge of the picture.
    let exits=(octa_sign3(vec3<f32>(line,1.)).xy-a.xy)/select(line,vec2<f32>(1e-6),abs(line)<vec2<f32>(1e-6));
    let whole=clamp(min(exits.x,exits.y),0.,1.);
    let size=vec2<f32>(textureDimensions(last_frame));
    let steps=min(lighting.roomInfo.z,max(ceil(length(line*whole*size*0.5)),1.));
    let near_w=1./start.w;let far_w=1./end.w;
    var before=0.;var before_away=start.w;var before_seen=0.;
    for(var i=1.;i<=steps;i+=1.) {
        var here=whole*i/steps;
        var away=1./mix(near_w,far_w,here);
        var seen=last_away(a.xy+line*here,size);
        let deep=0.05+seen*0.04;
        let gap=before_seen-before_away;
        let hit=seen<=max(away,before_away)&&seen+deep>=min(away,before_away);
        // It would have met what it was in front of, but that is so small that
        // the next place is past it.
        let small=!hit&&i>1.&&gap>=0.&&gap<min(away-before_away,deep);
        if hit||small {
            if hit {
                var low=before;
                for(var k=0;k<5;k++) {
                    let middle=(low+here)*0.5;
                    let w=1./mix(near_w,far_w,middle);
                    if last_away(a.xy+line*middle,size)<=w {here=middle;} else {low=middle;}
                }
            } else {here=before;}
            away=1./mix(near_w,far_w,here);
            seen=last_away(a.xy+line*here,size);
            if small||abs(away-seen)<deep {
                let at=a.xy+line*here;
                let edge=1.-abs(at);
                let sure=smoothstep(0.,0.15,min(edge.x,edge.y));
                // The part of the picture that a rough surface mirrors.
                let place=position+dir*(far*here*away/end.w);
                let wide=distance(place,position)*roughness*roughness*size.y/away;
                let level=min(log2(max(wide,1.)),f32(textureNumLevels(last_frame)-1u));
                let uv=at*vec2<f32>(0.5,-0.5)+0.5;
                let sharp=textureSampleLevel(last_frame,surroundings_sampler,uv,floor(level)).rgb;
                let soft=textureSampleLevel(last_frame,surroundings_sampler,uv,ceil(level)).rgb;
                let color=mix(sharp,soft,fract(level));
                return vec4<f32>(color,sure*wanted);
            }
        }
        before=here;before_away=away;before_seen=seen;
    }
    return nothing;
}
fn last_away(at:vec2<f32>,size:vec2<f32>)->f32 {
    let pixel=clamp((at*vec2<f32>(0.5,-0.5)+0.5)*size,vec2<f32>(0.),size-1.);
    return textureLoad(last_frame,vec2<i32>(pixel),0).a;
}
fn octa_sign3(v:vec3<f32>)->vec3<f32> {return select(vec3<f32>(-1.),vec3<f32>(1.),v>=vec3<f32>(0.));}

fn light_around(base:vec3<f32>,n:vec3<f32>,geometric_normal:vec3<f32>,position:vec3<f32>,view:vec3<f32>,shading:f32,specular:vec4<f32>,open:f32)->vec3<f32> {
    if lighting.indirect.x<0.5 {
        if shading>3.5 {
            let nv=max(dot(n,view),1e-3);
            return (base*(1.-kept_out(specular,nv))+mirrored_part(specular,nv))*lighting.ambient.rgb*open;
        }
        return base*lighting.ambient.rgb*open;
    }
    let sky=sky_light(n)*lighting.indirect.y;
    var soft=sky;var outside=1.;
    if lighting.bounce[0].w>0. {
        let here=bounced(position,n,view);
        soft=mix(sky,here.rgb,here.a);
        // Where little sky light arrives, the sky is not mirrored either.
        outside=mix(1.,clamp(brightness(here.rgb)/max(brightness(sky),1e-4),0.,1.),here.a);
    }
    if shading<3.5 {return base*soft*open;}
    let nv=max(dot(n,view),1e-3);let roughness=clamp(specular.a,0.,1.);
    var dir=reflect(-view,n);
    // A rough surface mirrors more of what is above it.
    dir=safe_normal(mix(dir,n,roughness*roughness*roughness*roughness*0.5));
    var shown=surroundings_mirrored(dir,0,roughness)*outside+soft*(1.-outside);
    if lighting.roomInfo.x>0.5 {
        let room=rooms_mirrored(position,dir,roughness);
        shown=mix(shown,room.rgb/max(room.a,1e-4),room.a);
    }
    if lighting.roomInfo.y>0. {
        let seen=screen_mirrored(position,geometric_normal,dir,view,roughness);
        shown=mix(shown,seen.rgb,seen.a);
    }
    let mirrored=mirrored_part(specular,nv);
    // Not out of the ground, nor out of deep creases.
    let above=clamp(1.+dot(dir,geometric_normal)*4.,0.,1.);
    let crease=clamp(pow(nv+open,exp2(-16.*roughness-1.))-1.+open,0.,1.);
    return base*(1.-kept_out(specular,nv))*soft*open+mirrored*shown*lighting.indirect.z*crease*above;
}
