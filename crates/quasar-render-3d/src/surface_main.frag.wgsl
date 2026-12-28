@fragment fn main(@location(0) uv:vec2<f32>,@location(1) position:vec3<f32>,@location(2) world_normal:vec3<f32>,@location(3) vertex_color:vec4<f32>,@location(7) @interpolate(flat) instance:u32,@builtin(front_facing) front:bool)->@location(0) vec4<f32> {
    let draw=instanceData.items[instance];
    let normal=plain_normal(world_normal,draw,front);
    return shown_surface(draw,material_surface(draw,uv,position,normal,vertex_color),position,normal);
}
