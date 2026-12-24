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
// 与逐个角调用 hash21、hash31 结果相同，把各角共用的部分合在一起算。
fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let t = f * f * (3. - 2. * f);
    let a = fract(vec2<f32>(i.x, i.x + 1.) * 0.1031).xyxy;
    let b = fract(vec2<f32>(i.y, i.y + 1.) * 0.1030).xxyy;
    let c = fract(vec2<f32>(i.x, i.x + 1.) * 0.0973).xyxy;
    let d = a * (b + 33.33) + b * (c + 33.33) + c * (a + 33.33);
    let h = fract((a + b + 2. * d) * (c + d));
    let e = mix(h.xy, h.zw, t.y);
    return mix(e.x, e.y, t.x);
}
fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let t = f * f * (3. - 2. * f);
    let a = fract(vec2<f32>(i.x, i.x + 1.) * 0.1031).xyxy;
    let b = fract(vec2<f32>(i.y, i.y + 1.) * 0.1031).xxyy;
    let c = fract(vec2<f32>(i.z, i.z + 1.) * 0.1031);
    let base = b * (b + 31.32);
    let d0 = a * (c.x + 31.32) + base + c.x * (a + 31.32);
    let d1 = a * (c.y + 31.32) + base + c.y * (a + 31.32);
    let h = mix(fract((a + b + 2. * d0) * (c.x + d0)), fract((a + b + 2. * d1) * (c.y + d1)), t.z);
    let e = mix(h.xy, h.zw, t.y);
    return mix(e.x, e.y, t.x);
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
    if faux.near_step.x > 0. {
        let q = faux.near_vp * vec4<f32>(p + n * faux.near_step.x * 2., 1.);
        let rim = max(abs(q.x), abs(q.y));
        // 0.9 与 world.rs 的 NEAR_EDGE 一致：完全在此以内的物体只画进这一级。
        if rim < 0.9 { return faux_near(q.xyz); }
        if rim < 0.97 { return mix(faux_near(q.xyz), faux_wide(p, n), smoothstep(0.9, 0.97, rim)); }
    }
    return faux_wide(p, n);
}

// 近处一级：5×5 格的加权平均，九次硬件比较取样正好凑成，边缘没有格子痕迹。
fn faux_near(q: vec3<f32>) -> f32 {
    let size = f32(textureDimensions(faux_near_tex).x);
    let at = (q.xy * vec2<f32>(0.5, -0.5) + 0.5) * size;
    let base = floor(at + 0.5);
    let s = at + 0.5 - base;
    let origin = (base - 0.5) / size;
    let z = q.z - faux.near_step.x / 180.;
    let wx = vec3<f32>(4. - 3. * s.x, 7., 1. + 3. * s.x);
    let wy = vec3<f32>(4. - 3. * s.y, 7., 1. + 3. * s.y);
    let dx = (vec3<f32>(3. - 2. * s.x, 3. + s.x, s.x) / wx + vec3<f32>(-2., 0., 2.)) / size;
    let dy = (vec3<f32>(3. - 2. * s.y, 3. + s.y, s.y) / wy + vec3<f32>(-2., 0., 2.)) / size;
    var lit = 0.;
    for (var i = 0; i < 3; i++) {
        for (var j = 0; j < 3; j++) {
            lit += wx[i] * wy[j] * textureSampleCompareLevel(faux_near_tex, faux_shadow_sampler, origin + vec2<f32>(dx[i], dy[j]), z);
        }
    }
    return lit / 144.;
}

fn faux_wide(p: vec3<f32>, n: vec3<f32>) -> f32 {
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

// 主画面每个采样点存“颜色乘权重、权重”，亮的采样点权重小：硬件解析时照样按权重平均，
// 高亮物体的边缘才不会被最亮的一个采样点占满。取用时再除回来。
fn faux_keep(c: vec3<f32>, mirror_alpha: f32) -> vec4<f32> {
    if faux.world.x > 0. { return vec4<f32>(c, mirror_alpha); }
    let w = 1. / (1. + max(c.r, max(c.g, c.b)));
    return vec4<f32>(c * w, w);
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
    return faux_keep(faux_shade(p, textureSample(faux_tex, faux_sampler, p.uv)).rgb, 1.);
}

@fragment
fn faux_solid_box(p: FauxPoint) -> @location(0) vec4<f32> {
    let texel = textureSample(faux_tex, faux_sampler, p.uv);
    if texel.a < 0.1 { discard; }
    return faux_keep(faux_shade(p, texel).rgb, 1.);
}

@fragment
fn faux_clear(p: FauxPoint) -> @location(0) vec4<f32> {
    return faux_shade(p, textureSample(faux_tex, faux_sampler, p.uv));
}

@fragment
fn faux_line(e: FauxEdge) -> @location(0) vec4<f32> {
    let c = look_outline(faux_describe(faux_edge(e), vec4<f32>(1.), 1., normalize(e.normal)));
    let a = clamp(c.a, 0., 1.) * e.fade;
    if a <= 0.004 { discard; }
    return vec4<f32>(clamp(c.rgb, vec3<f32>(0.), vec3<f32>(6e4)) * a, a);
}

@fragment
fn faux_wire(p: FauxWire) -> @location(0) vec4<f32> { return vec4<f32>(p.color.rgb * p.color.a, p.color.a); }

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
    return faux_keep(clamp(c, vec3<f32>(0.), vec3<f32>(6e4)), 0.);
}

struct FauxScreen { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn faux_vs_screen(@builtin(vertex_index) i: u32) -> FauxScreen {
    let xy = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.;
    return FauxScreen(vec4<f32>(xy * 2. - 1., 0., 1.), vec2<f32>(xy.x, 1. - xy.y));
}

fn faux_read(uv: vec2<f32>) -> vec3<f32> {
    let c = textureSampleLevel(faux_image, faux_linear, uv, 0.);
    return c.rgb / max(c.a, 1e-6);
}

@fragment
fn faux_grade(p: FauxScreen) -> @location(0) vec4<f32> {
    var c = faux_read(p.uv);
    if faux.settings.w > 0. {
        c += textureSampleLevel(faux_glow, faux_linear, p.uv, 0.).rgb * faux.settings.w;
    }
    let shown = look_grade(c * faux.settings.z, p.uv);
    // 暗部的平滑渐变只有几级灰，抖动半级避免色带。
    let dither = fract(52.9829189 * fract(dot(p.pos.xy, vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    return vec4<f32>(clamp(shown + dither / 255., vec3<f32>(0.), vec3<f32>(1.)), 1.);
}
