// 二维和三维的向量。`Vec2`、`Vec3` 是定点数的，用来表示位置、速度和方向；
// `Int2`、`Int3` 是整数的，用来表示格子。
module std.vec : any
use std.math.*

struct Vec2 { x: fix, y: fix }
struct Vec3 { x: fix, y: fix, z: fix }
struct Int2 { x: i32, y: i32 }
struct Int3 { x: i32, y: i32, z: i32 }

fn vec2(x: fix, y: fix) -> Vec2 { Vec2 { x: x, y: y } }
fn vec3(x: fix, y: fix, z: fix) -> Vec3 { Vec3 { x: x, y: y, z: z } }
fn int2(x: i32, y: i32) -> Int2 { Int2 { x: x, y: y } }
fn int3(x: i32, y: i32, z: i32) -> Int3 { Int3 { x: x, y: y, z: z } }

// ---- Vec2 ----

fn Vec2.plus(self: Vec2, other: Vec2) -> Vec2 { vec2(self.x + other.x, self.y + other.y) }
fn Vec2.minus(self: Vec2, other: Vec2) -> Vec2 { vec2(self.x - other.x, self.y - other.y) }
fn Vec2.times(self: Vec2, k: fix) -> Vec2 { vec2(self.x * k, self.y * k) }
fn Vec2.dot(self: Vec2, other: Vec2) -> fix { self.x * other.x + self.y * other.y }

/// 正数表示 `other` 在 `self` 的逆时针一侧。
fn Vec2.cross(self: Vec2, other: Vec2) -> fix { self.x * other.y - self.y * other.x }

/// 长度。先按最长的一边缩小再算，坐标很大也不会越界。
fn Vec2.length(self: Vec2) -> fix {
    let size = max(abs(self.x), abs(self.y))
    if size == 0.0 { return 0.0 }
    let x = self.x / size
    let y = self.y / size
    size * sqrt(x * x + y * y)
}

fn Vec2.distance(self: Vec2, other: Vec2) -> fix { self.minus(other).length() }

/// 同方向、长度为 1 的向量；零向量还是零向量。
fn Vec2.normalized(self: Vec2) -> Vec2 {
    let size = max(abs(self.x), abs(self.y))
    if size == 0.0 { return self }
    let near = vec2(self.x / size, self.y / size)
    let length = near.length()
    vec2(near.x / length, near.y / length)
}

fn Vec2.lerp(self: Vec2, other: Vec2, t: fix) -> Vec2 { vec2(lerp(self.x, other.x, t), lerp(self.y, other.y, t)) }

/// 逆时针转 `turns` 圈。
fn Vec2.rotated(self: Vec2, turns: fix) -> Vec2 {
    let c = cos_turns(turns)
    let s = sin_turns(turns)
    vec2(self.x * c - self.y * s, self.x * s + self.y * c)
}

/// 方向的角度，见 `angle_of`。
fn Vec2.angle(self: Vec2) -> fix { angle_of(self.x, self.y) }

/// 所在的格子。
fn Vec2.cell(self: Vec2) -> Int2 { int2(cell_of(self.x), cell_of(self.y)) }

// ---- Vec3 ----

fn Vec3.plus(self: Vec3, other: Vec3) -> Vec3 { vec3(self.x + other.x, self.y + other.y, self.z + other.z) }
fn Vec3.minus(self: Vec3, other: Vec3) -> Vec3 { vec3(self.x - other.x, self.y - other.y, self.z - other.z) }
fn Vec3.times(self: Vec3, k: fix) -> Vec3 { vec3(self.x * k, self.y * k, self.z * k) }
fn Vec3.dot(self: Vec3, other: Vec3) -> fix { self.x * other.x + self.y * other.y + self.z * other.z }

/// 同时垂直于两者的向量，方向按右手定则。
fn Vec3.cross(self: Vec3, other: Vec3) -> Vec3 {
    vec3(self.y * other.z - self.z * other.y, self.z * other.x - self.x * other.z, self.x * other.y - self.y * other.x)
}

fn Vec3.length(self: Vec3) -> fix {
    let size = max(max(abs(self.x), abs(self.y)), abs(self.z))
    if size == 0.0 { return 0.0 }
    let x = self.x / size
    let y = self.y / size
    let z = self.z / size
    size * sqrt(x * x + y * y + z * z)
}

fn Vec3.distance(self: Vec3, other: Vec3) -> fix { self.minus(other).length() }

fn Vec3.normalized(self: Vec3) -> Vec3 {
    let size = max(max(abs(self.x), abs(self.y)), abs(self.z))
    if size == 0.0 { return self }
    let near = vec3(self.x / size, self.y / size, self.z / size)
    let length = near.length()
    vec3(near.x / length, near.y / length, near.z / length)
}

fn Vec3.lerp(self: Vec3, other: Vec3, t: fix) -> Vec3 {
    vec3(lerp(self.x, other.x, t), lerp(self.y, other.y, t), lerp(self.z, other.z, t))
}

fn Vec3.cell(self: Vec3) -> Int3 { int3(cell_of(self.x), cell_of(self.y), cell_of(self.z)) }

/// 从水平转角和俯仰角得到视线方向，y 轴朝上，两个角都是 0 时朝 +x。
fn facing(yaw: fix, pitch: fix) -> Vec3 {
    let flat = cos_turns(pitch)
    vec3(cos_turns(yaw) * flat, sin_turns(pitch), sin_turns(yaw) * flat)
}

// ---- Int2 ----

fn Int2.plus(self: Int2, other: Int2) -> Int2 { int2(self.x + other.x, self.y + other.y) }
fn Int2.minus(self: Int2, other: Int2) -> Int2 { int2(self.x - other.x, self.y - other.y) }
fn Int2.times(self: Int2, k: i32) -> Int2 { int2(self.x * k, self.y * k) }

/// 只能横竖走时的步数。
fn Int2.steps(self: Int2, other: Int2) -> i32 { abs(self.x - other.x) + abs(self.y - other.y) }

/// 也能斜着走时的步数。
fn Int2.king_steps(self: Int2, other: Int2) -> i32 { max(abs(self.x - other.x), abs(self.y - other.y)) }

/// 格子的中心。
fn Int2.center(self: Int2) -> Vec2 { vec2(fix(self.x) + 0.5, fix(self.y) + 0.5) }

// ---- Int3 ----

fn Int3.plus(self: Int3, other: Int3) -> Int3 { int3(self.x + other.x, self.y + other.y, self.z + other.z) }
fn Int3.minus(self: Int3, other: Int3) -> Int3 { int3(self.x - other.x, self.y - other.y, self.z - other.z) }
fn Int3.times(self: Int3, k: i32) -> Int3 { int3(self.x * k, self.y * k, self.z * k) }
fn Int3.steps(self: Int3, other: Int3) -> i32 {
    abs(self.x - other.x) + abs(self.y - other.y) + abs(self.z - other.z)
}
fn Int3.center(self: Int3) -> Vec3 { vec3(fix(self.x) + 0.5, fix(self.y) + 0.5, fix(self.z) + 0.5) }
