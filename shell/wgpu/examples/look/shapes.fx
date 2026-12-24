// 用整数数组搭平滑网格：绕竖轴旋转一条轮廓线，得到岛、石头、塔和触手。
module look.shapes : view
use std.game.*
use std.math.*
use wgpu.gfx.*

struct Mesh { vertices: [i32], indices: [i32] }
/// 轮廓上的一点：半径、高度和颜色。
struct Ring { radius: fix, height: fix, color: i32 }

fn ring(radius: fix, height: fix, color: i32) -> Ring { Ring { radius: radius, height: height, color: color } }

/// 颜色的整数写法，各分量 0..255。
fn rgb(r: i32, g: i32, b: i32) -> i32 { b + 256 * g + 65536 * r }

/// 坐标以 1/256 为单位，原点移到 (-32, -32, -32)，这样负坐标也放得下。
fn grid(v: fix) -> i32 { clamp(i32((v + 32.0) * 256.0), 0, 32767) }
fn unit_byte(v: fix) -> i32 { i32(round(v * 127.0)) + 128 }

/// 一个顶点的四个整数。
fn push_vertex(out: inout [i32], x: fix, y: fix, z: fix, nx: fix, ny: fix, nz: fix, color: i32, material: i32, extra: i32) {
    let size = max(sqrt(nx * nx + ny * ny + nz * nz), 0.001)
    out.push(grid(x) + 65536 * grid(y))
    out.push(grid(z) + 65536 * material)
    out.push(unit_byte(nx / size) + 256 * unit_byte(ny / size) + 65536 * unit_byte(nz / size))
    out.push(color + 16777216 * extra)
}

/// 轮廓从下往上给出。bones 大于 1 时每圈再写两个整数，按高度跟随上下两块骨头。
fn lathe(rings: [Ring], sides: i32, material: i32, bones: i32) -> Mesh {
    var mesh = Mesh { vertices: [], indices: [] }
    let count = rings.len()
    for i in 0..count {
        let r = rings[i]
        let below = rings[max(i - 1, 0)]
        let above = rings[min(i + 1, count - 1)]
        let slope = below.radius - above.radius
        let rise = above.height - below.height
        for k in 0..sides {
            let turn = fix(k) / fix(sides)
            let c = cos_turns(turn)
            let s = sin_turns(turn)
            let extra = 127 * i / (count - 1)
            push_vertex(&mesh.vertices, r.radius * c, r.height, r.radius * s, rise * c, slope, rise * s, r.color, material, extra)
            if bones > 1 {
                let along = fix(i * (bones - 1)) / fix(count - 1)
                let bone = min(i32(along), bones - 2)
                let upper = i32((along - fix(bone)) * 255.0)
                mesh.vertices.push(bone + 256 * (bone + 1))
                mesh.vertices.push(255 - upper + 256 * upper)
            }
        }
    }
    for i in 0..(count - 1) {
        for k in 0..sides {
            let a = i * sides + k
            let b = i * sides + (k + 1) % sides
            for index in [a, a + sides, b, b, a + sides, b + sides] { mesh.indices.push(index) }
        }
    }
    mesh
}

fn upload_lathe(id: i32, rings: [Ring], sides: i32, material: i32) {
    let mesh = lathe(rings, sides, material, 0)
    upload_surface(id, 1, -32.0, -32.0, -32.0, 1.0, mesh.vertices, mesh.indices)
}
