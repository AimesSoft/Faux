//! 解析 Faux 表现域（`wgpu.gfx.*`）发出的原生请求，并负责向模拟域构造 `wgpu.input.InputEvent`。

use faux::code::{Float, Value};
use faux::vm::{Native, Request};

/// `wgpu.gfx` 里有返回值的外部函数，创建会话时登记。颜色是 (r, g, b, a) 四元组。
/// 其余没有返回值的函数由解释器记成请求，在 `collect_frame` 里解读。
pub const NATIVES: &[(&str, Native)] = &[
    ("wgpu.gfx.Color.rgb", |args| Some(Value::Tuple([args, &[Value::Float(Float(1.0))]].concat()))),
    ("wgpu.gfx.Color.rgba", |args| Some(Value::Tuple(args.to_vec()))),
    ("wgpu.gfx.Color.mix", color_mix),
];

fn color_mix(args: &[Value]) -> Option<Value> {
    let [Value::Tuple(a), Value::Tuple(b), Value::Float(Float(ratio))] = args else { return None };
    let float = |value: &Value| match value {
        Value::Float(Float(x)) => *x,
        _ => 0.0,
    };
    Some(Value::Tuple(a.iter().zip(b).map(|(a, b)| Value::Float(Float(float(a) + (float(b) - float(a)) * ratio))).collect()))
}

#[derive(Clone, Copy, Debug)]
pub struct CameraCmd {
    pub eye: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub fov_deg: f32,
}

impl Default for CameraCmd {
    fn default() -> Self {
        Self { eye: [0.0, 4.0, 10.0], yaw: 0.0, pitch: -0.25, fov_deg: 70.0 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LightCmd {
    pub dir: [f32; 3],
    pub intensity: f32,
    pub ambient: f32,
}

impl Default for LightCmd {
    fn default() -> Self {
        Self { dir: [0.45, 0.85, 0.35], intensity: 1.0, ambient: 0.42 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BoxCmd {
    pub pos: [f32; 3],
    pub size: [f32; 3],
    pub color: [f32; 4],
    pub tex_top: i32,
    pub tex_side: i32,
    pub tex_bottom: i32,
    pub face_mask: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Rect2DCmd {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: [f32; 4],
    pub tex: i32,
    pub uv: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct TextureLoadCmd {
    pub slot: i32,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct PostShaderCmd {
    pub name: String,
    pub wgsl: String,
}

#[derive(Clone, Debug)]
pub struct FrameCommands {
    pub clear_color: [f32; 4],
    pub camera: CameraCmd,
    pub light: LightCmd,
    pub textures: Vec<TextureLoadCmd>,
    pub boxes: Vec<BoxCmd>,
    pub rects_2d: Vec<Rect2DCmd>,
    pub post_shader: Option<PostShaderCmd>,
    pub cursor_locked: Option<bool>,
}

impl Default for FrameCommands {
    fn default() -> Self {
        Self {
            clear_color: [0.46, 0.74, 0.98, 1.0],
            camera: CameraCmd::default(),
            light: LightCmd::default(),
            textures: Vec::new(),
            boxes: Vec::new(),
            rects_2d: Vec::new(),
            post_shader: None,
            cursor_locked: None,
        }
    }
}

fn as_f32(v: &Value) -> f32 {
    match v {
        Value::Float(Float(x)) => *x as f32,
        Value::Int(x) => *x as f32,
        Value::Fix(x) => (*x as f64 / (1i64 << 32) as f64) as f32,
        _ => 0.0,
    }
}

fn as_i32(v: &Value) -> i32 {
    match v {
        Value::Int(x) => *x as i32,
        Value::Float(Float(x)) => *x as i32,
        _ => 0,
    }
}

fn as_text(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        _ => String::new(),
    }
}

fn as_color(v: &Value) -> [f32; 4] {
    match v {
        Value::Tuple(items) if items.len() >= 4 => [
            as_f32(&items[0]),
            as_f32(&items[1]),
            as_f32(&items[2]),
            as_f32(&items[3]),
        ],
        Value::Tuple(items) if items.len() == 3 => [as_f32(&items[0]), as_f32(&items[1]), as_f32(&items[2]), 1.0],
        _ => [1.0, 1.0, 1.0, 1.0],
    }
}

/// 零 JSON 编解码：直接把 `Session.overlay` 的强类型 Rust `Request` 流转译为本帧绘制清单。
pub fn collect_frame(requests: &[Request]) -> FrameCommands {
    let mut cmd = FrameCommands::default();
    for req in requests {
        match (req.name.as_str(), req.args.as_slice()) {
            ("wgpu.gfx.clear", [color]) => {
                cmd.clear_color = as_color(color);
            }
            ("wgpu.gfx.camera", [ex, ey, ez, yaw, pitch, fov]) => {
                cmd.camera = CameraCmd {
                    eye: [as_f32(ex), as_f32(ey), as_f32(ez)],
                    yaw: as_f32(yaw),
                    pitch: as_f32(pitch),
                    fov_deg: as_f32(fov).clamp(20.0, 130.0),
                };
            }
            ("wgpu.gfx.light", [dx, dy, dz, intensity, ambient]) => {
                let mut dir = [as_f32(dx), as_f32(dy), as_f32(dz)];
                let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                if len > 1e-5 {
                    dir[0] /= len;
                    dir[1] /= len;
                    dir[2] /= len;
                }
                cmd.light = LightCmd { dir, intensity: as_f32(intensity), ambient: as_f32(ambient) };
            }
            ("wgpu.gfx.load_texture", [slot, path]) => {
                cmd.textures.push(TextureLoadCmd { slot: as_i32(slot), path: as_text(path) });
            }
            ("wgpu.gfx.draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb]) => {
                cmd.boxes.push(BoxCmd {
                    pos: [as_f32(x), as_f32(y), as_f32(z)],
                    size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                    color: as_color(color),
                    tex_top: as_i32(tt),
                    tex_side: as_i32(ts),
                    tex_bottom: as_i32(tb),
                    face_mask: 0x3F,
                });
            }
            ("wgpu.gfx.draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb, mask]) => {
                cmd.boxes.push(BoxCmd {
                    pos: [as_f32(x), as_f32(y), as_f32(z)],
                    size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                    color: as_color(color),
                    tex_top: as_i32(tt),
                    tex_side: as_i32(ts),
                    tex_bottom: as_i32(tb),
                    face_mask: (as_i32(mask) & 0x3F) as u8,
                });
            }
            ("wgpu.gfx.set_cursor_locked", [Value::Bool(locked)]) => {
                cmd.cursor_locked = Some(*locked);
            }
            ("wgpu.gfx.draw_rect_2d", [x, y, w, h, color, tex]) => {
                cmd.rects_2d.push(Rect2DCmd {
                    x: as_f32(x),
                    y: as_f32(y),
                    w: as_f32(w),
                    h: as_f32(h),
                    color: as_color(color),
                    tex: as_i32(tex),
                    uv: [0.0, 0.0, 1.0, 1.0],
                });
            }
            ("wgpu.gfx.draw_rect_2d", [x, y, w, h, color, tex, u0, v0, u1, v1]) => {
                cmd.rects_2d.push(Rect2DCmd {
                    x: as_f32(x),
                    y: as_f32(y),
                    w: as_f32(w),
                    h: as_f32(h),
                    color: as_color(color),
                    tex: as_i32(tex),
                    uv: [as_f32(u0), as_f32(v0), as_f32(u1), as_f32(v1)],
                });
            }
            ("wgpu.gfx.set_post_shader", [name, wgsl]) => {
                let src = as_text(wgsl);
                if src.trim().is_empty() {
                    cmd.post_shader = None;
                } else {
                    cmd.post_shader = Some(PostShaderCmd { name: as_text(name), wgsl: src });
                }
            }
            _ => {}
        }
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux::{SourceFile, build, run::Session};

    #[test]
    fn api_and_view_mod_patch_run_through_session() {
        let file = |path: &str, text: &str, is_mod| SourceFile { path: path.into(), text: text.into(), is_mod };
        let host_sim = r#"
module demo.world : sim
use wgpu.input.*

resource state { x: fix, jumps: i32, vw: i32, vh: i32 }
phase input

system handle in input {
    for ev in inputs(InputEvent) {
        match ev {
            InputEvent.Key(k, down) => {
                if k == "Space" and down { world.state.jumps += 1 }
            }
            InputEvent.Tick(dt) => { world.state.x += dt }
            InputEvent.Resize(w, h) => {
                world.state.vw = w
                world.state.vh = h
            }
            _ => {}
        }
    }
}
"#;
        let host_view = r#"
module demo.view : view
use demo.world.*
use wgpu.gfx.*

fn sky_color() -> Color {
    Color.rgb(0.4, 0.7, 1.0)
}

system draw_scene in render {
    clear(sky_color())
    camera(0.0, 2.0, 5.0, 0.0, 0.0)
    light(0.5, 1.0, 0.3)
    draw_box(f32(world.state.x), 0.5, 0.0, 1.0, 1.0, 1.0, Color.rgb(0.3, 0.8, 0.3))
    draw_box(1.0, 2.0, 3.0, 1.0, 1.0, 1.0, Color.rgba(0.2, 0.5, 0.9, 0.7), face_mask: 1)
}

system draw_hud in hud {
    set_cursor_locked(false)
    draw_rect_2d(10.0, 10.0, 100.0, 12.0, Color.rgba(1.0, 1.0, 1.0, 0.8))
    draw_rect_2d(20.0, 30.0, 64.0, 16.0, Color.rgb(1.0, 1.0, 1.0), 3, 0.25, 0.5, 0.75, 1.0)
}
"#;
        let view_mod = r#"
module mod_sunset : view
use wgpu.gfx.*
use demo.view.sky_color

patch warm_sky on sky_color {
    around() -> Color {
        Color.mix(next(), Color.rgb(1.0, 0.45, 0.2), ratio: 0.5)
    }
}

system post_fx in hud {
    set_post_shader("warm", "// wgsl stub")
}
"#;
        let sources = vec![
            file("std/core.fx", include_str!("../../../std/core.fx"), false),
            file("std/shell.fx", include_str!("../../../std/shell.fx"), false),
            file("api/input.fx", include_str!("../api/input.fx"), false),
            file("api/gfx.fx", include_str!("../api/gfx.fx"), false),
            file("game/world.fx", host_sim, false),
            file("game/view.fx", host_view, false),
            file("mods/sunset.fx", view_mod, true),
        ];
        let built = build(&sources).unwrap_or_else(|errors| panic!("{}", errors.join("\n")));
        let mut session = Session::new(built.code, NATIVES).expect("session init");

        let inputs = [r#"{"Key":["Space",true]}"#, r#"{"Resize":[1280,720]}"#, r#"{"Tick":[0.5]}"#];
        let inputs = inputs.iter().map(|json| session.input("InputEvent", json).unwrap()).collect();
        assert!(session.step(inputs));
        assert!(session.view_errors.is_empty(), "view errors: {:?}", session.view_errors);

        let state_json = session.value_json(session.resource("state").expect("state resource"));
        assert!(state_json.contains("\"vw\":1280"), "expected vw=1280 in {state_json}");
        assert!(state_json.contains("\"vh\":720"), "expected vh=720 in {state_json}");

        let calls: Vec<&str> = session.overlay.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            calls,
            vec![
                "wgpu.gfx.clear",
                "wgpu.gfx.camera",
                "wgpu.gfx.light",
                "wgpu.gfx.draw_box",
                "wgpu.gfx.draw_box",
                "wgpu.gfx.set_cursor_locked",
                "wgpu.gfx.draw_rect_2d",
                "wgpu.gfx.draw_rect_2d",
                "wgpu.gfx.set_post_shader",
            ]
        );
        assert_eq!(session.overlay[3].args.len(), 11);
        assert_eq!(session.value_json(&session.overlay[3].args[10]), "63");
        assert_eq!(session.overlay[4].args.len(), 11);
        assert_eq!(session.value_json(&session.overlay[4].args[10]), "1");
        assert_eq!(session.overlay[5].args.len(), 1);
        assert_eq!(session.value_json(&session.overlay[5].args[0]), "false");
        assert_eq!(session.overlay[6].args.len(), 10);
        let uv_rect = &session.overlay[7];
        assert_eq!(uv_rect.args.len(), 10);
        assert_eq!(session.value_json(&uv_rect.args[5]), "3");
        assert_eq!(session.value_json(&uv_rect.args[6]), "0.25");
        assert_eq!(session.value_json(&uv_rect.args[9]), "1");

        // 天空色经模组的补丁和外壳的 Color.mix 算出来：(0.4, 0.7, 1.0) 与 (1.0, 0.45, 0.2) 各半。
        let frame = collect_frame(&session.overlay);
        for (got, want) in frame.clear_color.iter().zip([0.7, 0.575, 0.6, 1.0]) {
            assert!((got - want).abs() < 1e-5, "{:?}", frame.clear_color);
        }
        assert_eq!(frame.boxes.len(), 2);
        assert_eq!(frame.boxes[0].face_mask, 0x3F);
        assert_eq!(frame.boxes[1].face_mask, 0x01);
        assert_eq!(frame.cursor_locked, Some(false));
        assert_eq!(frame.rects_2d[0].color, [1.0, 1.0, 1.0, 0.8]);
    }

    #[test]
    fn collects_draw_commands_without_json() {
        let reqs = vec![
            Request {
                name: "wgpu.gfx.clear".into(),
                args: vec![Value::Tuple(vec![
                    Value::Float(Float(0.1)),
                    Value::Float(Float(0.2)),
                    Value::Float(Float(0.3)),
                    Value::Float(Float(1.0)),
                ])],
            },
            Request {
                name: "wgpu.gfx.draw_box".into(),
                args: vec![
                    Value::Float(Float(1.0)),
                    Value::Float(Float(2.0)),
                    Value::Float(Float(3.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(0.8)),
                        Value::Float(Float(0.5)),
                        Value::Float(Float(0.2)),
                        Value::Float(Float(1.0)),
                    ]),
                    Value::Int(-1),
                    Value::Int(-1),
                    Value::Int(-1),
                ],
            },
            Request {
                name: "wgpu.gfx.draw_rect_2d".into(),
                args: vec![
                    Value::Float(Float(10.0)),
                    Value::Float(Float(20.0)),
                    Value::Float(Float(100.0)),
                    Value::Float(Float(16.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                    ]),
                    Value::Int(-1),
                ],
            },
            Request {
                name: "wgpu.gfx.draw_rect_2d".into(),
                args: vec![
                    Value::Float(Float(30.0)),
                    Value::Float(Float(40.0)),
                    Value::Float(Float(64.0)),
                    Value::Float(Float(16.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                        Value::Float(Float(1.0)),
                    ]),
                    Value::Int(5),
                    Value::Float(Float(0.125)),
                    Value::Float(Float(0.25)),
                    Value::Float(Float(0.625)),
                    Value::Float(Float(0.75)),
                ],
            },
            Request {
                name: "wgpu.gfx.draw_box".into(),
                args: vec![
                    Value::Float(Float(4.0)),
                    Value::Float(Float(5.0)),
                    Value::Float(Float(6.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Float(Float(1.0)),
                    Value::Tuple(vec![
                        Value::Float(Float(0.2)),
                        Value::Float(Float(0.4)),
                        Value::Float(Float(0.9)),
                        Value::Float(Float(0.6)),
                    ]),
                    Value::Int(1),
                    Value::Int(2),
                    Value::Int(3),
                    Value::Int(0x05 | 0xC0),
                ],
            },
            Request {
                name: "wgpu.gfx.set_cursor_locked".into(),
                args: vec![Value::Bool(false)],
            },
            Request {
                name: "wgpu.gfx.set_post_shader".into(),
                args: vec![Value::Text("warm".into()), Value::Text("// wgsl".into())],
            },
        ];
        let frame = collect_frame(&reqs);
        assert!((frame.clear_color[0] - 0.1).abs() < 1e-5);
        assert_eq!(frame.boxes.len(), 2);
        assert_eq!(frame.boxes[0].pos, [1.0, 2.0, 3.0]);
        assert_eq!(frame.boxes[0].face_mask, 0x3F);
        assert_eq!(frame.boxes[1].pos, [4.0, 5.0, 6.0]);
        assert_eq!(frame.boxes[1].face_mask, 0x05);
        assert_eq!(frame.cursor_locked, Some(false));
        assert_eq!(frame.rects_2d.len(), 2);
        assert_eq!(frame.rects_2d[0].uv, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(frame.rects_2d[1].tex, 5);
        assert_eq!(frame.rects_2d[1].uv, [0.125, 0.25, 0.625, 0.75]);
        assert_eq!(frame.post_shader.as_ref().map(|p| p.name.as_str()), Some("warm"));
        assert_eq!(collect_frame(&[]).cursor_locked, None);
    }
}
