// 长脚兽的样子：每块骨头套一根圆管，合成一个带骨骼的网格。
module strider.view : view
use std.game.*
use std.math.*
use std.rig.*
use std.vec.*
use strider.world.*
use wgpu.gfx.*

const DUNES: i32 = 1
const BEAST: i32 = 2
const TAU: fix = 6.28318530718

struct Mesh { vertices: [i32], indices: [i32] }

fn grid(v: fix) -> i32 { clamp(i32((v + 64.0) * 256.0), 0, 65535) }
fn unit_byte(v: fix) -> i32 { i32(round(v * 127.0)) + 128 }
fn rgb(r: i32, g: i32, b: i32) -> i32 { b + 256 * g + 65536 * r }

fn Mesh.point(self: inout Mesh, p: Vec3, normal: Vec3, color: i32) {
    let n = normal.normalized()
    self.vertices.push(grid(p.x) + 65536 * grid(p.y))
    self.vertices.push(grid(p.z))
    self.vertices.push(unit_byte(n.x) + 256 * unit_byte(n.y) + 65536 * unit_byte(n.z))
    self.vertices.push(color)
}

/// 从 `from` 到 `to` 的一根管子，全部跟着 `bone` 走；`sizes` 是沿途的粗细，两头收成 0 就是封口的。
fn Mesh.tube(self: inout Mesh, bone: i32, from: Vec3, to: Vec3, sizes: [fix], color: i32) {
    let sides = 12
    let first = self.vertices.len() / 6
    let frame = facing_along(to.minus(from), vec3(0.3, 0.2, 1.0))
    let count = sizes.len()
    for i in 0..count {
        let along = fix(i) / fix(count - 1)
        let slope = sizes[max(i - 1, 0)] - sizes[min(i + 1, count - 1)]
        for k in 0..sides {
            let turn = fix(k) / fix(sides)
            let out = frame.x.times(cos_turns(turn)).plus(frame.z.times(sin_turns(turn)))
            let rise = 2.0 * from.distance(to) / fix(count - 1)
            self.point(from.lerp(to, along).plus(out.times(sizes[i])), out.times(rise).plus(frame.y.times(slope)), color)
            self.vertices.push(bone)
            self.vertices.push(255)
        }
    }
    for i in 0..count - 1 {
        for k in 0..sides {
            let a = first + i * sides + k
            let b = first + i * sides + (k + 1) % sides
            for index in [a, a + sides, b, b, a + sides, b + sides] { self.indices.push(index) }
        }
    }
}

fn dunes() {
    var mesh = Mesh { vertices: [], indices: [] }
    let n = 96
    for i in 0..n + 1 {
        for k in 0..n + 1 {
            let x = fix(k - n / 2) * 0.6
            let z = fix(i - n / 2) * 0.6
            let slope = vec3(ground(x - 0.1, z) - ground(x + 0.1, z), 0.2, ground(x, z - 0.1) - ground(x, z + 0.1))
            let warm = unit(ground(x, z) * 0.4 + 0.5)
            mesh.point(vec3(x, ground(x, z), z), slope, rgb(i32(196.0 + 44.0 * warm), i32(150.0 + 50.0 * warm), i32(118.0 + 40.0 * warm)))
        }
    }
    for i in 0..n {
        for k in 0..n {
            let a = i * (n + 1) + k
            for index in [a, a + n + 1, a + 1, a + 1, a + n + 1, a + n + 2] { mesh.indices.push(index) }
        }
    }
    upload_surface(DUNES, 1, -64.0, -64.0, -64.0, 1.0, mesh.vertices, mesh.indices)
}

fn beast() {
    var mesh = Mesh { vertices: [], indices: [] }
    let shell = rgb(86, 96, 150)
    let limb = rgb(62, 66, 112)
    let silk = rgb(238, 120, 104)
    mesh.tube(BODY, vec3(0.0, 1.55, -0.62), vec3(0.0, 1.6, 0.62), [0.0, 0.15, 0.26, 0.31, 0.32, 0.29, 0.21, 0.11, 0.0], shell)
    mesh.tube(HEAD, vec3(0.0, 1.60, -0.42), vec3(0.0, 1.74, -0.70), [0.13, 0.11, 0.10], limb)
    mesh.tube(HEAD, vec3(0.0, 1.70, -0.56), vec3(0.0, 1.74, -1.06), [0.0, 0.12, 0.17, 0.18, 0.15, 0.08, 0.0], shell)
    for side in [-1, 1] { mesh.tube(HEAD, vec3(0.10 * fix(side), 1.79, -0.92), vec3(0.18 * fix(side), 1.80, -0.92), [0.0, 0.045, 0.045, 0.0], rgb(255, 236, 190)) }
    let rest = legs()
    for i in 0..4 {
        let leg = rest[i]
        mesh.tube(LEGS + i * 2, leg.hip, leg.knee, [0.05, 0.09, 0.085, 0.07, 0.065, 0.05], limb)
        mesh.tube(LEGS + i * 2 + 1, leg.knee, leg.foot, [0.05, 0.075, 0.06, 0.045, 0.035, 0.03, 0.05, 0.0], shell)
    }
    var bone = LEGS + 8
    for strand in strands() {
        let last = strand.points.len() - 1
        for k in 0..last {
            // 飘带越往后越细，触须顶着一个小球。
            let size = if strand.bone == BODY { 0.05 - 0.005 * fix(k) } else if k == last - 1 { 0.05 } else { 0.016 }
            mesh.tube(bone, strand.points[k], strand.points[k + 1], [size * 0.6, size, size, size * 0.6], silk)
            bone += 1
        }
    }
    upload_skinned(BEAST, 1, -64.0, -64.0, -64.0, 1.0, mesh.vertices, mesh.indices)
}

system scene in render {
    if not mesh_cached(BEAST, 1) {
        dunes()
        beast()
    }
    clear(Color.rgb(0.93, 0.78, 0.70))
    light(-0.5, 0.75, 0.35, intensity: 1.0, ambient: 0.5)
    atmosphere(f32(strider.seconds), 60.0, 2, 1.0, 0.2)
    // 镜头跟在侧面，慢慢绕。
    let yaw = strider.yaw + 0.22 + 0.10 * sin_turns(strider.seconds * 0.02)
    let far: fix = 6.2
    let eye = strider.at.plus(vec3(sin_turns(yaw) * far, 2.3, cos_turns(yaw) * far))
    let eye_y = max(eye.y, ground(eye.x, eye.z) + 0.6)
    camera(f32(eye.x), f32(eye_y), f32(eye.z), f32(yaw * TAU), -0.12, fov: 48.0)
    draw_mesh(DUNES)
    let bones = all_bones()
    draw_skinned(BEAST, 0.0, 0.0, 0.0, 0.0, 1.0, bones.matrices(), Color.rgb(1.0, 1.0, 1.0))
}
