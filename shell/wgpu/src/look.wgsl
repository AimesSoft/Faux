// 程序画风的公共部分：程序的文本拼在最前面，它定义的四个函数在这里接到各个入口。
struct Surface {
    world: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    distance: f32,
    color: vec3<f32>,
    alpha: f32,
    material: f32,
    extra: f32,
    shadow: f32,
    screen: vec2<f32>,
    mirrored: f32,
    uv: vec2<f32>,
};

@group(3) @binding(0) var faux_mirror_tex: texture_2d<f32>;
@group(3) @binding(1) var faux_mirror_sampler: sampler;
@group(1) @binding(0) var faux_image: texture_2d<f32>;
@group(1) @binding(1) var faux_linear: sampler;
@group(1) @binding(2) var faux_glow: texture_2d<f32>;

fn time() -> f32 { return faux.eye.w; }
fn eye() -> vec3<f32> { return faux.eye.xyz; }
fn light_dir() -> vec3<f32> { return faux.light_dir.xyz; }
fn light_power() -> f32 { return faux.light_dir.w; }
fn ambient() -> f32 { return faux.ambient.x; }
fn param(i: i32) -> vec4<f32> { return faux.params[clamp(i, 0, 15)]; }
fn fog_distance() -> f32 { return faux.settings.x; }

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}
fn hash31(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}
fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let t = f * f * (3. - 2. * f);
    return mix(mix(hash21(i), hash21(i + vec2<f32>(1., 0.)), t.x),
        mix(hash21(i + vec2<f32>(0., 1.)), hash21(i + 1.), t.x), t.y);
}
fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let t = f * f * (3. - 2. * f);
    let low = mix(mix(hash31(i), hash31(i + vec3<f32>(1., 0., 0.)), t.x),
        mix(hash31(i + vec3<f32>(0., 1., 0.)), hash31(i + vec3<f32>(1., 1., 0.)), t.x), t.y);
    let high = mix(mix(hash31(i + vec3<f32>(0., 0., 1.)), hash31(i + vec3<f32>(1., 0., 1.)), t.x),
        mix(hash31(i + vec3<f32>(0., 1., 1.)), hash31(i + 1.), t.x), t.y);
    return mix(low, high, t.z);
}

fn lamp_light(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.);
    for (var i = 0; i < 4; i++) {
        let lamp = faux.lamps[i];
        if lamp.pos.w > 0. {
            let delta = lamp.pos.xyz - p;
            let d = length(delta);
            let power = max(0., 1. - d / lamp.pos.w);
            sum += lamp.color.rgb * power * power * max(dot(n, delta / max(d, 1e-4)), 0.);
        }
    }
    return sum;
}

// 倒影图：alpha 是有没有东西挡住天空。四次取样抹平半分辨率的锯齿。
fn reflection(screen: vec2<f32>) -> vec4<f32> {
    if faux.world.x > 0. { return vec4<f32>(0.); }
    let d = 0.6 / vec2<f32>(textureDimensions(faux_mirror_tex));
    return 0.25 * (textureSampleLevel(faux_mirror_tex, faux_mirror_sampler, screen + d, 0.)
        + textureSampleLevel(faux_mirror_tex, faux_mirror_sampler, screen - d, 0.)
        + textureSampleLevel(faux_mirror_tex, faux_mirror_sampler, screen + vec2<f32>(d.x, -d.y), 0.)
        + textureSampleLevel(faux_mirror_tex, faux_mirror_sampler, screen + vec2<f32>(-d.x, d.y), 0.));
}

fn faux_move(p: vec3<f32>, material: f32, extra: f32) -> vec3<f32> { return look_move(p, material, extra); }

fn faux_shadow(p: vec3<f32>, n: vec3<f32>) -> f32 {
    if !FAUX_SHADOW || faux.settings.y < 0.5 || faux.light_dir.y <= 0. { return 1.; }
    let proj = faux.sun_vp * vec4<f32>(p + n * 0.072, 1.);
    let edge = max(abs(proj.x), abs(proj.y));
    if edge >= 1. { return 1.; }
    let uv = proj.xy * vec2<f32>(0.5, -0.5) + 0.5;
    let d = 0.75 / f32(textureDimensions(faux_shadow_tex).x);
    let z = proj.z - 0.00045;
    let lit = textureSampleCompareLevel(faux_shadow_tex, faux_shadow_sampler, uv + vec2<f32>(-d, -d), z)
        + textureSampleCompareLevel(faux_shadow_tex, faux_shadow_sampler, uv + vec2<f32>(d, -d), z)
        + textureSampleCompareLevel(faux_shadow_tex, faux_shadow_sampler, uv + vec2<f32>(-d, d), z)
        + textureSampleCompareLevel(faux_shadow_tex, faux_shadow_sampler, uv + vec2<f32>(d, d), z);
    return mix(lit * 0.25, 1., smoothstep(0.88, 1., edge));
}

fn faux_describe(p: FauxPoint, texel: vec4<f32>, shadow: f32, n: vec3<f32>) -> Surface {
    let ray = p.world - faux.eye.xyz;
    let distance = length(ray);
    return Surface(p.world, n, ray / max(distance, 1e-6), distance, p.color.rgb * texel.rgb,
        p.color.a * texel.a, p.material, p.extra, shadow,
        p.pos.xy * vec2<f32>(faux.right.w, faux.up.w) * 0.5, faux.world.x, p.uv);
}

fn faux_shade(p: FauxPoint, texel: vec4<f32>) -> vec4<f32> {
    let n = normalize(p.normal);
    // 光点不受影。
    var shadow = 1.;
    if p.material < 126.5 { shadow = faux_shadow(p.world, n); }
    let c = look_surface(faux_describe(p, texel, shadow, n));
    // 一个坏像素会被泛光抹成一片，挡在写入之前。
    return clamp(c, vec4<f32>(0.), vec4<f32>(6e4, 6e4, 6e4, 1.));
}

@fragment
fn faux_solid(p: FauxPoint) -> @location(0) vec4<f32> {
    return vec4<f32>(faux_shade(p, textureSample(faux_tex, faux_sampler, p.uv)).rgb, 1.);
}

@fragment
fn faux_solid_box(p: FauxPoint) -> @location(0) vec4<f32> {
    let texel = textureSample(faux_tex, faux_sampler, p.uv);
    if texel.a < 0.1 { discard; }
    return vec4<f32>(faux_shade(p, texel).rgb, 1.);
}

@fragment
fn faux_clear(p: FauxPoint) -> @location(0) vec4<f32> {
    return faux_shade(p, textureSample(faux_tex, faux_sampler, p.uv));
}

@fragment
fn faux_line(p: FauxPoint) -> @location(0) vec4<f32> {
    let c = look_outline(faux_describe(p, vec4<f32>(1.), 1., normalize(p.normal)));
    if c.a <= 0. { discard; }
    return vec4<f32>(clamp(c.rgb, vec3<f32>(0.), vec3<f32>(6e4)), 1.);
}

struct FauxBox {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

@vertex
fn faux_vs_box(v: FauxBox) -> FauxPoint {
    let world = look_move(v.pos, 0., 0.);
    return FauxPoint(faux.view_proj * vec4<f32>(world, 1.), world, v.normal, v.color, v.uv, 0., 0.);
}

@vertex
fn faux_vs_chunk(@location(0) origin: vec4<i32>, @location(1) span: vec4<u32>, @location(2) tint: vec4<f32>,
    @builtin(vertex_index) vertex: u32) -> FauxPoint {
    let axis = origin.w / 2;
    var order = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let corner = order[vertex];
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    let a = uv.x * f32(span.x);
    let b = uv.y * f32(span.y);
    var n = vec3<f32>(0., 1., 0.);
    var delta = vec3<f32>(a, 0., b);
    if axis == 1 { n = vec3<f32>(0., 0., 1.); delta = vec3<f32>(a, b, 0.); }
    if axis == 2 { n = vec3<f32>(1., 0., 0.); delta = vec3<f32>(0., b, a); }
    let shade = 1. - f32((span.z >> (corner * 2u)) & 3u) * 0.14;
    let material = round(tint.a * 255.);
    let world = look_move(vec3<f32>(origin.xyz) + delta, material, 0.);
    return FauxPoint(faux.view_proj * vec4<f32>(world, 1.), world, select(n, -n, (origin.w & 1) == 1),
        vec4<f32>(tint.rgb * shade, select(1., 0.67, material == 1.)), vec2<f32>(0.), 0., material);
}

@vertex
fn faux_vs_sky(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4. - 1., f32(i >> 1u) * 4. - 1., 1., 1.);
}

@fragment
fn faux_sky(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let xy = pos.xy * vec2<f32>(faux.right.w, -faux.up.w) + vec2<f32>(-1., 1.);
    let c = look_sky(normalize(faux.forward.xyz + xy.x * faux.right.xyz + xy.y * faux.up.xyz));
    return vec4<f32>(clamp(c, vec3<f32>(0.), vec3<f32>(6e4)), 1. - faux.world.x);
}

struct FauxScreen { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn faux_vs_screen(@builtin(vertex_index) i: u32) -> FauxScreen {
    let xy = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.;
    return FauxScreen(vec4<f32>(xy * 2. - 1., 0., 1.), vec2<f32>(xy.x, 1. - xy.y));
}

fn faux_read(uv: vec2<f32>) -> vec3<f32> { return textureSampleLevel(faux_image, faux_linear, uv, 0.).rgb; }
fn faux_luma(c: vec3<f32>) -> f32 { return dot(c / (1. + c), vec3<f32>(0.21, 0.72, 0.07)); }

@fragment
fn faux_grade(p: FauxScreen) -> @location(0) vec4<f32> {
    let d = 1. / vec2<f32>(textureDimensions(faux_image));
    var c = faux_read(p.uv);
    // 对比度高的边缘沿切向取样抗锯齿。
    let grad = vec2<f32>(
        faux_luma(faux_read(p.uv - vec2<f32>(d.x, 0.))) - faux_luma(faux_read(p.uv + vec2<f32>(d.x, 0.))),
        faux_luma(faux_read(p.uv - vec2<f32>(0., d.y))) - faux_luma(faux_read(p.uv + vec2<f32>(0., d.y))));
    if length(grad) > 0.03 {
        let along = normalize(vec2<f32>(-grad.y, grad.x)) * d;
        c = mix(c, (faux_read(p.uv - along * 0.68) + faux_read(p.uv + along * 0.68)) * 0.5, 0.6);
    }
    if faux.settings.w > 0. {
        var bloom = vec3<f32>(0.);
        for (var j = 0; j < 12; j++) {
            let a = f32(j) * 2.4;
            bloom += textureSampleLevel(faux_glow, faux_linear, p.uv + vec2<f32>(cos(a), sin(a)) * (1.8 + f32(j) * 1.7) * d, 0.).rgb;
        }
        c += bloom * (faux.settings.w / 12.);
    }
    let shown = look_grade(c * faux.settings.z, p.uv);
    // 暗部的平滑渐变只有几级灰，抖动半级避免色带。
    let dither = fract(52.9829189 * fract(dot(p.pos.xy, vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    return vec4<f32>(clamp(shown + dither / 255., vec3<f32>(0.), vec3<f32>(1.)), 1.);
}
