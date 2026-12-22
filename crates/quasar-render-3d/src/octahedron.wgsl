// All directions on one square, for pictures of surroundings. The outermost
// pixels of each square repeat what lies past its edges, so that blending
// between pixels works everywhere.
fn octa_sign(v:vec2<f32>)->vec2<f32> {return select(vec2<f32>(-1.),vec2<f32>(1.),v>=vec2<f32>(0.));}
// The place of a direction, from -1 to 1. Up is in the middle.
fn octa_place(dir:vec3<f32>)->vec2<f32> {
    let d=dir/(abs(dir.x)+abs(dir.y)+abs(dir.z));
    if d.y>=0. {return d.xz;}
    return (1.-abs(d.zx))*octa_sign(d.xz);
}
// The way there without its length made 1.
fn octa_way(place:vec2<f32>)->vec3<f32> {
    var p=place;
    if abs(p.x)>1. {p=vec2<f32>(sign(p.x)*2.-p.x,-p.y);}
    if abs(p.y)>1. {p=vec2<f32>(-p.x,sign(p.y)*2.-p.y);}
    let y=1.-abs(p.x)-abs(p.y);
    if y>=0. {return vec3<f32>(p.x,y,p.y);}
    let q=(1.-abs(p.yx))*octa_sign(p);
    return vec3<f32>(q.x,y,q.y);
}
// The place of a point of a square of `size` pixels; pixels have their middle
// at a half.
fn octa_pixel(pixel:vec2<f32>,size:f32)->vec2<f32> {return (pixel-1.)/(size-2.)*2.-1.;}
// Where in such a square, in pixels, a direction is.
fn octa_at(dir:vec3<f32>,size:f32)->vec2<f32> {return (octa_place(dir)*0.5+0.5)*(size-2.)+1.;}
