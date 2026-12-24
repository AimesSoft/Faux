// 内置画风。画面参数、贴图与曲面的顶点入口在 geometry.wgsl。
struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) world: vec3<f32>,
    @location(4) material: f32,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = faux.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.uv = v.uv;
    out.color = v.color;
    out.world = v.pos;
    out.material = 0.;
    return out;
}

@vertex
fn vs_chunk(@location(0) origin: vec4<i32>, @location(1) span:vec4<u32>,
            @location(2) tint:vec4<f32>, @builtin(vertex_index) vertex:u32) -> VertexOut {
    let axis = origin.w / 2;
    var order = array<u32,6>(0u,1u,2u,2u,1u,3u);
    let corner = order[vertex];
    let uv = vec2<f32>(f32(corner & 1u),f32(corner >> 1u));
    let a = uv.x * f32(span.x);
    let b = uv.y * f32(span.y);
    var n = vec3<f32>(0,1,0);
    var delta = vec3<f32>(a,0,b);
    if axis == 1 { n=vec3<f32>(0,0,1); delta=vec3<f32>(a,b,0); }
    if axis == 2 { n=vec3<f32>(1,0,0); delta=vec3<f32>(0,b,a); }
    let ao = f32((span.z >> (corner*2u)) & 3u);
    var out: VertexOut;
    out.material = round(tint.a*255.);
    out.world = vec3<f32>(origin.xyz) + delta;
    if out.material==1. && faux.settings.y>=0. {
        out.world.y += 0.045 * sin(out.world.x*0.73+faux.eye.w) + 0.034 * sin(out.world.z*0.67+faux.eye.w*1.7);
    }
    out.clip_pos = faux.view_proj * vec4<f32>(out.world,1);
    out.normal = select(n,-n,(origin.w & 1)==1);
    out.uv = uv;
    out.color = vec4<f32>(tint.rgb*(1.0-ao*0.14),select(1.,0.67,out.material==1.));
    return out;
}


fn hash(p:vec2<f32>)->f32 {
    var q=fract(vec3<f32>(p.xyx)*vec3<f32>(0.1031,0.1030,0.0973));
    q += dot(q,q.yzx+33.33);
    return fract((q.x+q.y)*q.z);
}

fn noise(p:vec2<f32>)->f32 {
    let i=floor(p);
    let f=fract(p);
    let t=f*f*(3.-2.*f);
    return mix(mix(hash(i),hash(i+vec2<f32>(1,0)),t.x),
               mix(hash(i+vec2<f32>(0,1)),hash(i+1.),t.x),t.y);
}

fn daylight()->f32 {return smoothstep(-0.19,0.26,faux.light_dir.y);}
fn dusk()->f32 {
    return (1.-smoothstep(0.,0.39,abs(faux.light_dir.y-0.045)))*smoothstep(-0.21,0.02,faux.light_dir.y);
}
fn horizon()->vec3<f32> {
    return mix(mix(vec3<f32>(0.025,0.052,0.128),vec3<f32>(0.72,1.05,1.32),daylight()),
        vec3<f32>(1.9,0.49,0.16),dusk());
}

fn sky(ray:vec3<f32>)->vec3<f32> {
    let l=faux.light_dir.xyz;
    let day=daylight();
    let warm=dusk();
    let y=max(0.,ray.y);
    let top=mix(vec3<f32>(0.002,0.006,0.029),faux.ambient.yzw*faux.ambient.yzw*0.59,day);
    var col=mix(horizon(),top,1.-exp(-6.6*y));
    let sun=max(dot(ray,l),0.);
    let moon=max(dot(ray,-l),0.);
    let bright=vec3<f32>(1.0,0.66,0.32);
    col+=bright*(0.34+warm*1.15)*pow(sun,11.);
    col+=bright*(2.*pow(sun,380.)+6.*smoothstep(0.99845,0.99865,sun));
    col+=vec3<f32>(0.35,0.65,1.)*(0.19*pow(moon,35.)+2.*smoothstep(0.9988,0.999,moon));
    return col;
}

@vertex
fn vs_sky(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32> {
    return vec4<f32>(f32(i&1u)*4.-1.,f32(i>>1u)*4.-1.,1.,1.);
}

@fragment
fn fs_sky(@builtin(position) pos:vec4<f32>)->@location(0) vec4<f32>{
    let xy=pos.xy*vec2<f32>(faux.right.w,-faux.up.w)+vec2<f32>(-1,1);
    let ray=normalize(faux.forward.xyz+xy.x*faux.right.xyz+xy.y*faux.up.xyz);
    var c=sky(ray);
    if ray.y>0.012 {
        let p=ray.xz/(ray.y+0.09);
        let star=p*68.;
        let glint=max(0.,1.-4.*length(fract(star)-0.5));
        c+=glint*step(0.978,hash(floor(star)))*(1.-daylight())*smoothstep(0.07,0.4,ray.y)*2.6;
        let cloud=floor((p+vec2<f32>(faux.eye.w*0.009,0.))*28.)/28.;
        let density=noise(cloud*1.13)+noise(cloud*4.)*0.28;
        let tint=mix(vec3<f32>(0.04,0.08,0.17),vec3<f32>(1.4,1.5,1.7),daylight());
        let cloudColor=mix(tint,vec3<f32>(1.9,0.63,0.33),dusk())*(0.62+0.55*smoothstep(0.82,1.,density));
        c=mix(c,cloudColor,smoothstep(0.77,0.85,density)*smoothstep(0.025,0.18,ray.y)*0.68);
    }
    return vec4<f32>(c,1.);
}

fn visibility(p:vec3<f32>,n:vec3<f32>)->f32 {
    if faux.settings.y<0.5 || faux.light_dir.y<=0. {return 1.;}
    let proj=faux.sun_vp*vec4<f32>(p+n*0.072,1.);
    let edge=max(abs(proj.x),abs(proj.y));
    let uv=proj.xy*vec2<f32>(0.5,-0.5)+0.5;
    let lit=textureSampleCompareLevel(faux_shadow_tex,faux_shadow_sampler,uv,proj.z-0.00045);
    return mix(lit,1.,smoothstep(0.88,1.,edge));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> { return shade(in); }

fn shade(in: VertexOut) -> vec4<f32> {
    let texel = textureSample(faux_tex, faux_sampler, in.uv);
    if texel.a < 0.1 {discard;}
    let n=normalize(in.normal);
    let l=faux.light_dir.xyz;
    if faux.settings.y<0. {
        let axis_shade = select(
            select(0.82, 0.68, abs(n.x) > 0.5),
            select(0.54, 1.00, n.y > 0.0),
            abs(n.y) > 0.5,
        );
        let half_lambert = dot(n, l) * 0.5 + 0.5;
        let dir_factor = mix(0.78, 1.08, half_lambert);
        let light_gain = clamp(faux.ambient.x * 0.50 + faux.light_dir.w * 0.68, 0.35, 1.12);
        let shade = clamp(axis_shade * dir_factor * light_gain, 0.28, 1.04);
        let rgb = texel.rgb * in.color.rgb * shade;
        return vec4<f32>(rgb, texel.a * in.color.a);
    }
    let p=in.world;
    let ray=p-faux.eye.xyz;
    let v=normalize(ray);
    let day=daylight();
    let shadow=visibility(p,n);
    let tint=mix(vec3<f32>(1.12,1.02,0.86),vec3<f32>(2.15,0.75,0.27),dusk());
    let sun=tint*faux.light_dir.w*max(dot(n,l),0.)*smoothstep(-0.02,0.09,l.y)*shadow;
    let moon=vec3<f32>(0.11,0.21,0.45)*max(dot(n,-l),0.)*(1.-day);
    let fill=mix(vec3<f32>(0.064,0.12,0.32),vec3<f32>(0.70,0.91,1.23),day);
    var light=sun+moon+fill*faux.ambient.x*(0.77+0.34*n.y);
    for(var i=0;i<4;i++){
        let lamp=faux.lamps[i];
        if lamp.pos.w>0. {
            let delta=lamp.pos.xyz-p;
            let d=length(delta);
            let power=max(0.,1.-d/lamp.pos.w);
            light+=lamp.color.rgb*power*power*(0.32+max(dot(n,delta/max(d,0.0001)),0.));
        }
    }
    let rgb=texel.rgb*in.color.rgb;
    let grain=hash(floor(p.xz*6.)+floor(p.y*6.)*vec2<f32>(33.,17.));
    var c=rgb*rgb*light*(1.+(grain-0.5)*0.145*(1.-smoothstep(13.,38.,length(ray))));
    if in.material>1.5 || max(max(rgb.x,rgb.y),rgb.z)>1.05 { c=rgb*rgb*4.; }
    if in.material>0.5 && in.material<1.5 {
        let q=p.xz;
        let t=faux.eye.w;
        let cell=floor(q*vec2<f32>(4.,8.));
        let ripple=hash(cell);
        let gust=noise(q*0.61+vec2<f32>(0.,t*0.46));
        let slope=vec2<f32>(gust-0.5+sin(q.x*1.2+q.y*2.3+t)*0.24,
            ripple-0.5+cos(q.y*1.3+t*1.4+gust*9.)*0.38)*0.13;
        let wave=normalize(n+vec3<f32>(slope.x,0.,slope.y));
        let r=reflect(v,wave);
        let fresnel=pow(max(0.,1.-abs(dot(v,wave))),3.);
        let sparkle=pow(max(dot(r,l),0.),160.)*day*4.5;
        c=mix(c,sky(r),0.21+0.55*fresnel)+sparkle*shadow;
        for(var j=0;j<4;j++){
            let lamp=faux.lamps[j];
            if lamp.pos.w>0. {
                let delta=lamp.pos.xyz-p;
                let s=dot(normalize(delta),r);
                let gleam=pow(max(0.,s),64.)*(0.18+1.5*ripple);
                c+=lamp.color.rgb*gleam*min(1.,lamp.pos.w/length(delta));
            }
        }
        c+=vec3<f32>(0.19,0.36,0.39)*step(0.967,ripple)*smoothstep(0.4,0.74,gust)*day;
    }
    let fog=length(ray)/faux.settings.x;
    c=mix(c,horizon(),1.-exp(-2.6*fog*fog));
    return vec4<f32>(c,texel.a*in.color.a);
}

// 曲面用内置画风时只取颜色和法线，材质编号留给程序自己的画风解释。
fn faux_move(p: vec3<f32>, material: f32, extra: f32) -> vec3<f32> { return p; }

@fragment
fn faux_solid(p: FauxPoint) -> @location(0) vec4<f32> {
    let alpha = select(1., 0.67, p.material > 63.5);
    return shade(VertexOut(p.pos, p.normal, p.uv, p.color * vec4<f32>(1., 1., 1., alpha), p.world, 0.));
}

fn faux_plain(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(select(c.rgb * c.rgb, c.rgb, faux.settings.y < 0.), c.a);
}

@fragment
fn faux_strip(p: FauxPoint) -> @location(0) vec4<f32> { return faux_plain(p.color); }

@fragment
fn faux_spark(p: FauxPoint) -> @location(0) vec4<f32> {
    let edge = max(0., 1. - dot(p.uv, p.uv));
    return faux_plain(vec4<f32>(p.color.rgb, p.color.a * edge * edge));
}

@fragment
fn faux_line(e: FauxEdge) -> @location(0) vec4<f32> {
    let c = faux_plain(e.color);
    let a = c.a * e.fade;
    return vec4<f32>(c.rgb * a, a);
}

@fragment
fn faux_wire(p: FauxWire) -> @location(0) vec4<f32> { return p.color; }
