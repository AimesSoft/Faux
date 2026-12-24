// 内置画风与程序画风共用：画面参数、贴图、阴影，以及曲面、三角带和光点的顶点入口。
struct FauxLamp { pos: vec4<f32>, color: vec4<f32> };
struct FauxFrame {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,
    ambient: vec4<f32>,
    sun_vp: mat4x4<f32>,
    eye: vec4<f32>,
    settings: vec4<f32>,
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    lamps: array<FauxLamp, 4>,
    params: array<vec4<f32>, 16>,
    // 倒影标记、镜面高度、逻辑像素的倒数。
    world: vec4<f32>,
};

@group(0) @binding(0) var<uniform> faux: FauxFrame;
@group(0) @binding(1) var<storage, read> faux_bones: array<vec4<f32>>;
@group(1) @binding(0) var faux_tex: texture_2d<f32>;
@group(1) @binding(1) var faux_sampler: sampler;
@group(2) @binding(0) var faux_shadow_tex: texture_depth_2d;
@group(2) @binding(1) var faux_shadow_sampler: sampler_comparison;

struct FauxVertex {
    @location(0) at: vec4<u32>,
    @location(1) normal: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

struct FauxPlace {
    @location(4) pos: vec4<f32>,
    @location(5) turn: vec4<f32>,
    @location(6) tint: vec4<f32>,
    @location(7) line: vec4<f32>,
    // 附加值与描边宽度。
    @location(8) more: vec2<f32>,
    @location(9) bone: u32,
};

struct FauxPoint {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    // 多重采样下边缘像素的中心可能落在三角形外，取覆盖部分的重心，免得插值越界。
    @location(1) @interpolate(perspective, centroid) normal: vec3<f32>,
    @location(2) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(3) @interpolate(perspective, centroid) uv: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) extra: f32,
    @location(5) @interpolate(flat) material: f32,
};

struct FauxWire { @builtin(position) pos: vec4<f32>, @location(0) color: vec4<f32> };

@vertex
fn faux_vs_wire(@location(0) at: vec3<f32>, @location(1) color: vec4<f32>) -> FauxWire {
    return FauxWire(faux.view_proj * vec4<f32>(at, 1.), color);
}

fn faux_turn(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2. * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn faux_vertex(v: FauxVertex, i: FauxPlace, p: vec3<f32>, n: vec3<f32>) -> FauxPoint {
    var out: FauxPoint;
    out.material = f32(v.at.w);
    out.extra = v.color.a * 255. / 127. + i.more.x;
    out.world = faux_move(i.pos.xyz + i.pos.w * faux_turn(i.turn, p), out.material, out.extra);
    out.normal = faux_turn(i.turn, n);
    out.color = vec4<f32>(v.color.rgb * i.tint.rgb, i.tint.a);
    out.uv = v.uv;
    out.pos = faux.view_proj * vec4<f32>(out.world, 1.);
    return out;
}

struct FauxPosed { p: vec3<f32>, n: vec3<f32> };
fn faux_pose(v: FauxVertex, first: u32, bones: vec4<u32>, weights: vec4<f32>) -> FauxPosed {
    var a = vec4<f32>(0.);
    var b = vec4<f32>(0.);
    var c = vec4<f32>(0.);
    for (var k = 0u; k < 4u; k++) {
        let w = weights[k];
        let at = first + bones[k] * 3u;
        a += w * faux_bones[at];
        b += w * faux_bones[at + 1u];
        c += w * faux_bones[at + 2u];
    }
    let p = vec4<f32>(vec3<f32>(v.at.xyz), 1.);
    let n = v.normal.xyz;
    return FauxPosed(vec3<f32>(dot(a, p), dot(b, p), dot(c, p)),
        normalize(vec3<f32>(dot(a.xyz, n), dot(b.xyz, n), dot(c.xyz, n)) + vec3<f32>(0., 1e-12, 0.)));
}

@vertex
fn faux_vs_surface(v: FauxVertex, i: FauxPlace) -> FauxPoint {
    return faux_vertex(v, i, vec3<f32>(v.at.xyz), v.normal.xyz);
}

@vertex
fn faux_vs_skinned(v: FauxVertex, i: FauxPlace, @location(10) bones: vec4<u32>, @location(11) weights: vec4<f32>) -> FauxPoint {
    let posed = faux_pose(v, i.bone, bones, weights);
    return faux_vertex(v, i, posed.p, posed.n);
}

// 反向外壳：沿屏幕上的法线方向推开固定的逻辑像素，远处逐渐变细。
fn faux_shell(base: FauxPoint, i: FauxPlace) -> FauxPoint {
    var out = base;
    out.color = i.line;
    let n = (faux.view_proj * vec4<f32>(base.normal, 0.)).xy / faux.world.zw;
    let thin = min(1., sqrt(9. / max(base.pos.w, 0.1)));
    out.pos = vec4<f32>(base.pos.xy + n / max(length(n), 1e-6) * i.more.y * thin * 2. * faux.world.zw * base.pos.w, base.pos.zw);
    return out;
}

@vertex
fn faux_vs_surface_line(v: FauxVertex, i: FauxPlace) -> FauxPoint {
    return faux_shell(faux_vertex(v, i, vec3<f32>(v.at.xyz), v.normal.xyz), i);
}

@vertex
fn faux_vs_skinned_line(v: FauxVertex, i: FauxPlace, @location(10) bones: vec4<u32>, @location(11) weights: vec4<f32>) -> FauxPoint {
    let posed = faux_pose(v, i.bone, bones, weights);
    return faux_shell(faux_vertex(v, i, posed.p, posed.n), i);
}

@vertex
fn faux_vs_strip(@location(0) at: vec4<f32>, @location(1) normal: vec3<f32>, @location(2) color: vec4<f32>, @location(3) uv: vec2<f32>) -> FauxPoint {
    let world = faux_move(at.xyz, at.w, 0.);
    return FauxPoint(faux.view_proj * vec4<f32>(world, 1.), world, normal, color, uv, 0., at.w);
}

@vertex
fn faux_vs_spark(@location(0) at: vec4<f32>, @location(1) tint: vec4<f32>, @builtin(vertex_index) index: u32) -> FauxPoint {
    let uv = vec2<f32>(f32(index & 1u), f32(index >> 1u)) * 2. - 1.;
    let center = faux_move(at.xyz, 127., floor(tint.w));
    let world = center + 0.5 * at.w * (uv.x * normalize(faux.right.xyz) + uv.y * normalize(faux.up.xyz));
    return FauxPoint(faux.view_proj * vec4<f32>(world, 1.), world, -faux.forward.xyz,
        vec4<f32>(tint.rgb, fract(tint.w)), uv, floor(tint.w), 127.);
}
