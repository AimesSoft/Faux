//! 解析 Faux 表现域（`std.gfx.*`）发出的原生请求，并负责向模拟域构造 `std.input.InputEvent`。

use faux::code::{Float, Value};
use faux::vm::Request;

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
            ("std.gfx.clear", [color]) => {
                cmd.clear_color = as_color(color);
            }
            ("std.gfx.camera", [ex, ey, ez, yaw, pitch, fov]) => {
                cmd.camera = CameraCmd {
                    eye: [as_f32(ex), as_f32(ey), as_f32(ez)],
                    yaw: as_f32(yaw),
                    pitch: as_f32(pitch),
                    fov_deg: as_f32(fov).clamp(20.0, 130.0),
                };
            }
            ("std.gfx.light", [dx, dy, dz, intensity, ambient]) => {
                let mut dir = [as_f32(dx), as_f32(dy), as_f32(dz)];
                let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
                if len > 1e-5 {
                    dir[0] /= len;
                    dir[1] /= len;
                    dir[2] /= len;
                }
                cmd.light = LightCmd { dir, intensity: as_f32(intensity), ambient: as_f32(ambient) };
            }
            ("std.gfx.load_texture", [slot, path]) => {
                cmd.textures.push(TextureLoadCmd { slot: as_i32(slot), path: as_text(path) });
            }
            ("std.gfx.draw_box", [x, y, z, sx, sy, sz, color, tt, ts, tb]) => {
                cmd.boxes.push(BoxCmd {
                    pos: [as_f32(x), as_f32(y), as_f32(z)],
                    size: [as_f32(sx), as_f32(sy), as_f32(sz)],
                    color: as_color(color),
                    tex_top: as_i32(tt),
                    tex_side: as_i32(ts),
                    tex_bottom: as_i32(tb),
                });
            }
            ("std.gfx.draw_rect_2d", [x, y, w, h, color, tex]) => {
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
            ("std.gfx.draw_rect_2d", [x, y, w, h, color, tex, u0, v0, u1, v1]) => {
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
            ("std.gfx.set_post_shader", [name, wgsl]) => {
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

    #[test]
    fn collects_draw_commands_without_json() {
        let reqs = vec![
            Request {
                name: "std.gfx.clear".into(),
                args: vec![Value::Tuple(vec![
                    Value::Float(Float(0.1)),
                    Value::Float(Float(0.2)),
                    Value::Float(Float(0.3)),
                    Value::Float(Float(1.0)),
                ])],
            },
            Request {
                name: "std.gfx.draw_box".into(),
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
                name: "std.gfx.draw_rect_2d".into(),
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
                name: "std.gfx.draw_rect_2d".into(),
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
                name: "std.gfx.set_post_shader".into(),
                args: vec![Value::Text("warm".into()), Value::Text("// wgsl".into())],
            },
        ];
        let frame = collect_frame(&reqs);
        assert!((frame.clear_color[0] - 0.1).abs() < 1e-5);
        assert_eq!(frame.boxes.len(), 1);
        assert_eq!(frame.boxes[0].pos, [1.0, 2.0, 3.0]);
        assert_eq!(frame.rects_2d.len(), 2);
        assert_eq!(frame.rects_2d[0].uv, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(frame.rects_2d[1].tex, 5);
        assert_eq!(frame.rects_2d[1].uv, [0.125, 0.25, 0.625, 0.75]);
        assert_eq!(frame.post_shader.as_ref().map(|p| p.name.as_str()), Some("warm"));
    }
}
