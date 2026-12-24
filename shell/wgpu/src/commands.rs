//! 曲面、画风、镜面与平滑 2D 命令。两档引擎的参数表示不同，经 `Arg` 归一后共用这一份解读。
use crate::protocol::{
    Draw2DCmd, FrameCommands, LabelAt, LabelCmd, LookCmd, RoundCmd, StripCmd, SurfaceCmd,
    TextureLoadCmd,
};
use crate::surface::{self, BONE, Kind, MAX_BONES};

pub(crate) trait Arg {
    fn float(&self) -> f32;
    fn int(&self) -> i32;
    fn text(&self) -> &str;
    fn color(&self) -> [f32; 4];
    fn floats(&self) -> Vec<f32>;
    fn words(&self) -> Vec<u32>;
}

fn finite(values: &[f32]) -> bool {
    // 整批相加一次就能查出 NaN 与无穷，正常数据不必逐个分支。
    values.iter().fold(0., |sum, v| sum + v * 0.) == 0.
}

/// 绕 Y、X、Z 依次转 yaw、pitch、roll 的四元数，与相机朝向的约定一致。
pub(crate) fn turn(yaw: f32, pitch: f32, roll: f32) -> [f32; 4] {
    let ((sy, cy), (sx, cx), (sz, cz)) =
        ((yaw * 0.5).sin_cos(), (pitch * 0.5).sin_cos(), (roll * 0.5).sin_cos());
    [
        cy * sx * cz + sy * cx * sz,
        sy * cx * cz - cy * sx * sz,
        cy * cx * sz - sy * sx * cz,
        cy * cx * cz + sy * sx * sz,
    ]
}

/// 解读一条命令；不认识的名字忽略。
pub(crate) fn collect<A: Arg>(cmd: &mut FrameCommands, name: &str, args: &[A]) {
    let f = A::float;
    match (name, args) {
        (
            "upload_surface" | "upload_skinned",
            [id, rev, x, y, z, scale, vertices, indices],
        ) => upload(cmd, name, [id, rev], [x, y, z], scale, [vertices, indices], None),
        (
            "upload_surface_uv" | "upload_skinned_uv",
            [id, rev, x, y, z, scale, vertices, indices, texture],
        ) => upload(cmd, name, [id, rev], [x, y, z], scale, [vertices, indices], Some(texture.int())),
        ("load_mesh", [id, path]) => cmd.mesh_files.push((id.int(), path.text().into())),
        ("upload_scatter", [id, rev, mesh, places]) => {
            surface::collect_scatter(cmd, id.int(), rev.int(), mesh.int(), &places.words())
        }
        ("draw_surface", [mesh, x, y, z, yaw, pitch, roll, scale, tint, extra]) => {
            let turn = turn(f(yaw), f(pitch), f(roll));
            place(cmd, mesh.int(), [x, y, z].map(f), turn, f(scale), tint.color(), f(extra), &[]);
        }
        ("draw_skinned", [mesh, x, y, z, yaw, scale, pose, tint, extra]) => {
            let (pose, id) = (pose.floats(), mesh.int());
            if pose.is_empty() || pose.len() % BONE != 0 || pose.len() > MAX_BONES * BONE || !finite(&pose) {
                return eprintln!("faux-wgpu: 曲面 {id} 的姿势无效");
            }
            let turn = turn(f(yaw), 0., 0.);
            place(cmd, id, [x, y, z].map(f), turn, f(scale), tint.color(), f(extra), &pose);
        }
        ("outline", [width, color]) => {
            let (width, [r, g, b, a]) = (f(width), color.color());
            cmd.outline = if width > 0. && width.is_finite() {
                cmd.outlines.push([width, r, g, b, a]);
                cmd.outlines.len() as u32
            } else {
                0
            };
        }
        ("draw_strip", [points, material]) => {
            let (points, material) = (points.floats(), material.int());
            if points.len() % 9 != 0 || !(0..128).contains(&material) || !finite(&points) {
                return eprintln!("faux-wgpu: 三角带的数据无效");
            }
            if points.len() >= 27 {
                cmd.strips.push(StripCmd { layer: cmd.layer, material: material as f32, points });
            }
        }
        ("draw_sparks", [points]) => {
            let points = points.floats();
            if points.len() % 8 != 0 || !finite(&points) {
                return eprintln!("faux-wgpu: 光点的数据无效");
            }
            cmd.sparks.push((cmd.layer, points));
        }
        ("camera_roll", [roll]) if f(roll).is_finite() => cmd.roll = f(roll),
        ("layer", [mask]) => cmd.layer = (mask.int() & 3) as u8,
        ("mirror", [y]) if f(y).is_finite() => cmd.mirror = Some(f(y)),
        ("set_look", [name, wgsl]) => {
            cmd.look = Some(LookCmd { name: name.text().into(), wgsl: wgsl.text().into() })
        }
        ("look_param", [slot, x, y, z, w]) => match usize::try_from(slot.int()) {
            Ok(slot) if slot < 16 => cmd.look_params.push((slot, [x, y, z, w].map(f))),
            _ => eprintln!("faux-wgpu: 画风参数只有 0..15 组，没有 {}", slot.int()),
        },
        ("load_texture_smooth", [slot, path]) => cmd.textures.push(TextureLoadCmd {
            slot: slot.int(),
            path: path.text().into(),
            smooth: true,
        }),
        ("draw_round_2d", [x, y, w, h, radius, color, soft]) => {
            let [x, y, w, h, radius, soft] = [x, y, w, h, radius, soft].map(f);
            if w > 0. && h > 0. {
                cmd.draw_2d.push(Draw2DCmd::Round(RoundCmd {
                    rect: [x, y, w, h],
                    radius: radius.max(0.).min(w * 0.5).min(h * 0.5),
                    soft: soft.max(0.),
                    color: color.color(),
                }));
            }
        }
        ("draw_label_2d", [x, y, text, size, color, font, align]) => {
            let at = LabelAt::Screen([f(x), f(y)], align.int().clamp(0, 2) as f32 * 0.5);
            label(cmd, at, text, size, color, font);
        }
        ("draw_label_3d", [x, y, z, text, size, color, font]) => {
            label(cmd, LabelAt::World([x, y, z].map(f)), text, size, color, font);
        }
        _ => {}
    }
}

fn upload<A: Arg>(
    cmd: &mut FrameCommands,
    name: &str,
    [id, rev]: [&A; 2],
    origin: [&A; 3],
    scale: &A,
    [vertices, indices]: [&A; 2],
    texture: Option<i32>,
) {
    let kind = Kind { skinned: name.starts_with("upload_skinned"), texture };
    let (id, rev, origin) = (id.int(), rev.int(), origin.map(A::float));
    surface::collect(cmd, id, rev, kind, origin, scale.float(), &vertices.words(), &indices.words());
}

fn label<A: Arg>(cmd: &mut FrameCommands, at: LabelAt, text: &A, size: &A, color: &A, font: &A) {
    let (text, size) = (text.text(), size.float());
    if !text.trim().is_empty() && size > 0. && size.is_finite() {
        let (color, serif) = (color.color(), font.int() == 1);
        cmd.draw_2d.push(Draw2DCmd::Label(LabelCmd { at, text: text.into(), size, color, serif }));
    }
}

#[allow(clippy::too_many_arguments)]
fn place(
    cmd: &mut FrameCommands,
    mesh: i32,
    pos: [f32; 3],
    turn: [f32; 4],
    scale: f32,
    tint: [f32; 4],
    extra: f32,
    pose: &[f32],
) {
    if !finite(&pos) || !finite(&turn) || !finite(&[scale, extra]) {
        return eprintln!("faux-wgpu: 曲面 {mesh} 的摆放无效");
    }
    if scale <= 0. {
        return;
    }
    let first = cmd.poses.len();
    cmd.poses.extend_from_slice(pose);
    let pose = first..cmd.poses.len();
    let (layer, outline) = (cmd.layer, cmd.outline);
    cmd.surface_draws.push(SurfaceCmd { mesh, pos, turn, scale, tint, extra, layer, outline, pose });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_follows_the_camera_convention() {
        let apply = |q: [f32; 4], v: [f32; 3]| {
            let cross = |a: [f32; 3], b: [f32; 3]| {
                [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
            };
            let axis = [q[0], q[1], q[2]];
            let t = cross(axis, v).map(|c| c * 2.);
            let s = cross(axis, t);
            [0, 1, 2].map(|i| v[i] + q[3] * t[i] + s[i])
        };
        let (yaw, pitch) = (0.7f32, 0.3f32);
        let forward = apply(turn(yaw, pitch, 1.1), [0., 0., -1.]);
        let want = [-yaw.sin() * pitch.cos(), pitch.sin(), -yaw.cos() * pitch.cos()];
        for (got, want) in forward.iter().zip(want) {
            assert!((got - want).abs() < 1e-5, "{forward:?}");
        }
        let up = apply(turn(0., 0., std::f32::consts::FRAC_PI_2), [0., 1., 0.]);
        assert!((up[0] + 1.).abs() < 1e-5, "{up:?}");
    }

    #[test]
    fn finite_catches_every_bad_value() {
        assert!(finite(&[]) && finite(&[1., -2., f32::MAX, f32::MAX]));
        assert!(!finite(&[1., f32::NAN]) && !finite(&[f32::INFINITY, 1.]));
    }
}
