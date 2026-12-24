@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var glow: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var<uniform> params: vec4<f32>;

struct Point { @builtin(position) pos:vec4<f32>, @location(0) uv:vec2<f32> };
@vertex
fn vs_main(@builtin(vertex_index) i:u32)->Point {
    let xy=vec2<f32>(f32(i&1u),f32(i>>1u))*2.;
    return Point(vec4<f32>(xy*2.-1.,0.,1.),vec2<f32>(xy.x,1.-xy.y));
}

fn read_color(uv:vec2<f32>)->vec3<f32>{
    return textureSampleLevel(image,linear_sampler,uv,0.).rgb;
}

@fragment
fn fs_bright(p:Point)->@location(0) vec4<f32>{
    let d=vec2<f32>(1.5)/vec2<f32>(textureDimensions(image));
    let b=(read_color(p.uv+d)+read_color(p.uv-d)+read_color(p.uv+vec2<f32>(d.x,-d.y))+read_color(p.uv+vec2<f32>(-d.x,d.y)))*0.25;
    return vec4<f32>(min(max(b-1.05,vec3<f32>(0.)),vec3<f32>(6.)),1.);
}

// 程序画风的画面带着权重，见 look.wgsl 的 faux_keep。
fn read_look(uv:vec2<f32>)->vec3<f32>{
    let c=textureSampleLevel(image,linear_sampler,uv,0.);
    return c.rgb/max(c.a,1e-6);
}

@fragment
fn fs_bright_look(p:Point)->@location(0) vec4<f32>{
    let d=vec2<f32>(1.5)/vec2<f32>(textureDimensions(image));
    let b=(read_look(p.uv+d)+read_look(p.uv-d)+read_look(p.uv+vec2<f32>(d.x,-d.y))+read_look(p.uv+vec2<f32>(-d.x,d.y)))*0.25;
    return vec4<f32>(min(max(b-1.05,vec3<f32>(0.)),vec3<f32>(6.)),1.);
}

// 程序画风在低分辨率上就把泛光摊开，全分辨率调色时只取一次。
@fragment
fn fs_spread(p:Point)->@location(0) vec4<f32>{
    let d=1./(vec2<f32>(textureDimensions(image))*6.);
    var bloom=vec3<f32>(0.);
    for(var j=0;j<12;j++) {
        let a=f32(j)*2.4;
        bloom+=read_color(p.uv+vec2<f32>(cos(a),sin(a))*(1.8+f32(j)*1.7)*d);
    }
    return vec4<f32>(bloom/12.,1.);
}

fn z_at(p:vec2<i32>)->f32 {
    let z=textureLoad(depth,clamp(p,vec2<i32>(0),vec2<i32>(textureDimensions(depth))-1),0);
    return 0.1/(1.0-z*0.9998047);
}

fn luma(rgb:vec3<f32>)->f32 {return dot(rgb,vec3<f32>(0.21,0.72,0.07));}

@fragment
fn fs_grade(p:Point)->@location(0) vec4<f32>{
    let uv=p.uv;
    var c=read_color(uv);
    if params.y<0. { return vec4<f32>(c,1.); }
    let size=vec2<f32>(textureDimensions(image));
    let d=1./size;
    let x=vec2<f32>(d.x,0.);
    let y=vec2<f32>(0.,d.y);
    // 对比度高的边缘沿切向采样，避免模糊 HUD。
    let a=read_color(uv-x);
    let b=read_color(uv+x);
    let e=read_color(uv-y);
    let f=read_color(uv+y);
    let grad=vec2<f32>(luma(a-b),luma(e-f));
    if length(grad)>0.08 {
        let along=normalize(vec2<f32>(-grad.y,grad.x))*d*0.68;
        c=mix(c,(read_color(uv-along)+read_color(uv+along))*0.5,0.57);
    }
    if params.y>0.5 {
        let pixel=vec2<i32>(uv*size);
        let z=z_at(pixel);
        var ao=0.;
        if z<95. {
            let reach=clamp(size.y*0.13/z,2.,13.);
            for(var i=0;i<6;i++) {
                let t=f32(i)*2.4;
                let delta=vec2<i32>(round(vec2<f32>(cos(t),sin(t))*reach*(0.31+0.12*f32(i))));
                let diff=z-z_at(pixel+delta);
                ao+=smoothstep(0.025,0.21,diff)*(1.-smoothstep(0.37,1.8,diff));
            }
            c*=1.-0.064*ao;
        }
        var bloom=vec3<f32>(0.);
        for(var j=0;j<12;j++) {
            let a=f32(j)*2.4;
            let offset=vec2<f32>(cos(a),sin(a))*(1.8+f32(j)*1.7);
            bloom+=textureSampleLevel(glow,linear_sampler,uv+offset*d,0.).rgb;
        }
        c+=bloom*(params.w/12.);
    }
    let v=c*params.z;
    let mapped=(v*(2.51*v+0.03))/(v*(2.43*v+0.59)+0.14);
    return vec4<f32>(sqrt(clamp(mapped,vec3<f32>(0.),vec3<f32>(1.))),1.);
}
