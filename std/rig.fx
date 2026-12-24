// 让身体动起来的几何：每块骨头朝哪、在哪，手脚够东西时关节怎么弯。
// 角色面朝 -z，右手一侧是 +x，头顶是 +y；角度的单位是圈。
module std.rig : any
use std.math.*
use std.vec.*

/// 一个朝向加一个位置。`x`、`y`、`z` 是转过之后的三个轴，互相垂直、长度都是 1。
/// 用来搬骨头时，它把绑定姿势下的点搬到现在该在的地方。
struct Place { x: Vec3, y: Vec3, z: Vec3, at: Vec3 }

/// 在 `at`，不转。
fn place(at: Vec3) -> Place {
    Place { x: vec3(1.0, 0.0, 0.0), y: vec3(0.0, 1.0, 0.0), z: vec3(0.0, 0.0, 1.0), at: at }
}

/// 在原点，先向右歪 `roll`，再向前俯 `pitch`，最后向左转 `yaw`。
fn turned(yaw: fix, pitch: fix = 0.0, roll: fix = 0.0) -> Place {
    let sy = sin_turns(yaw)
    let cy = cos_turns(yaw)
    let sp = sin_turns(pitch)
    let cp = cos_turns(pitch)
    let sr = sin_turns(roll)
    let cr = cos_turns(roll)
    Place {
        x: vec3(cr * cy + sr * sp * sy, -sr * cp, sr * sp * cy - cr * sy),
        y: vec3(sr * cy - cr * sp * sy, cr * cp, -cr * sp * cy - sr * sy),
        z: vec3(cp * sy, sp, cp * cy),
        at: vec3(0.0, 0.0, 0.0),
    }
}

/// 只转方向，不搬位置。
fn Place.turn(self: Place, v: Vec3) -> Vec3 {
    self.x.times(v.x).plus(self.y.times(v.y)).plus(self.z.times(v.z))
}

/// 把一个点搬过去。
fn Place.put(self: Place, p: Vec3) -> Vec3 { self.turn(p).plus(self.at) }

/// 先做 `other`，再做自己。身体的位置 `.after` 骨头的位置，就是骨头在世界里的位置。
fn Place.after(self: Place, other: Place) -> Place {
    Place { x: self.turn(other.x), y: self.turn(other.y), z: self.turn(other.z), at: self.put(other.at) }
}

/// 反过来做：`p.undo().put(p.put(v))` 又回到 `v`。
fn Place.undo(self: Place) -> Place {
    let x = vec3(self.x.x, self.y.x, self.z.x)
    let y = vec3(self.x.y, self.y.y, self.z.y)
    let z = vec3(self.x.z, self.y.z, self.z.z)
    let at = self.at
    Place { x: x, y: y, z: z, at: vec3(-self.x.dot(at), -self.y.dot(at), -self.z.dot(at)) }
}

/// 朝向不变，换个位置，让绑定姿势下在 `joint` 的关节正好落在 `at`。
fn Place.pinned(self: Place, joint: Vec3, at: Vec3) -> Place {
    Place { x: self.x, y: self.y, z: self.z, at: at.minus(self.turn(joint)) }
}

// ---- 朝向 ----

/// 以 `along` 为 y 轴、x 轴尽量朝 `hint` 的朝向。
fn facing_along(along: Vec3, hint: Vec3) -> Place {
    let y = along.normalized()
    var x = hint.minus(y.times(y.dot(hint)))
    // `hint` 和主轴几乎平行时随便挑一个垂直的方向。
    if x.dot(x) < 0.0004 {
        let other = if abs(y.x) < 0.7 { vec3(1.0, 0.0, 0.0) } else { vec3(0.0, 0.0, 1.0) }
        x = other.minus(y.times(y.dot(other)))
    }
    x = x.normalized()
    Place { x: x, y: y, z: x.cross(y), at: vec3(0.0, 0.0, 0.0) }
}

/// 把朝向 `from` 转成朝向 `to` 的那个转动。
fn swing(from: Place, to: Place) -> Place {
    Place {
        x: to.turn(vec3(from.x.x, from.y.x, from.z.x)),
        y: to.turn(vec3(from.x.y, from.y.y, from.z.y)),
        z: to.turn(vec3(from.x.z, from.y.z, from.z.z)),
        at: vec3(0.0, 0.0, 0.0),
    }
}

/// 把方向 `from` 转到方向 `to`，走最近的路。两个方向的长度都要是 1。
fn shortest_arc(from: Vec3, to: Vec3) -> Place {
    let axis = from.cross(to)
    let c = max(from.dot(to), -0.98)
    let k = 1.0 / (1.0 + c)
    Place {
        x: vec3(axis.x * axis.x * k + c, axis.x * axis.y * k + axis.z, axis.x * axis.z * k - axis.y),
        y: vec3(axis.x * axis.y * k - axis.z, axis.y * axis.y * k + c, axis.y * axis.z * k + axis.x),
        z: vec3(axis.x * axis.z * k + axis.y, axis.y * axis.z * k - axis.x, axis.z * axis.z * k + c),
        at: vec3(0.0, 0.0, 0.0),
    }
}

/// 两个朝向之间，位置也取中间。适合差得不远的两个朝向。
fn Place.blend(self: Place, other: Place, t: fix) -> Place {
    if t <= 0.0 { return self }
    if t >= 1.0 { return other }
    let y = self.y.lerp(other.y, t).normalized()
    let near = self.x.lerp(other.x, t)
    let x = near.minus(y.times(y.dot(near))).normalized()
    Place { x: x, y: y, z: x.cross(y), at: self.at.lerp(other.at, t) }
}

// ---- 手脚 ----

/// 两节的肢体弯成什么样：中间关节在哪，末端够到了哪。
struct Bent { middle: Vec3, tip: Vec3 }

/// 从 `root` 去够 `target`，两节长 `first` 和 `second`，关节朝 `pole` 那边弯。太远就尽量伸直，不会拉长。
fn reach(root: Vec3, target: Vec3, first: fix, second: fix, pole: Vec3) -> Bent {
    let line = target.minus(root)
    let far = clamp(line.length(), abs(first - second) + 0.02, (first + second) * 0.997)
    let way = line.normalized()
    let along = (far * far + first * first - second * second) / (2.0 * far)
    let out = sqrt(max(first * first - along * along, 0.0))
    var side = pole.minus(way.times(way.dot(pole)))
    side = if side.dot(side) < 0.0004 { vec3(0.0, 0.0, 1.0) } else { side.normalized() }
    Bent { middle: root.plus(way.times(along)).plus(side.times(out)), tip: root.plus(way.times(far)) }
}

/// 绑定姿势下从 `rest_from` 伸到 `rest_to` 的一节，现在从 `from` 伸向 `to`。
/// `rest_out` 和 `out` 是这一节的正面在前后两个姿势里各朝哪边，决定它绕自己怎么转。
fn limb(rest_from: Vec3, rest_to: Vec3, rest_out: Vec3, from: Vec3, to: Vec3, out: Vec3) -> Place {
    swing(facing_along(rest_to.minus(rest_from), rest_out), facing_along(to.minus(from), out)).pinned(rest_from, from)
}

// ---- 交给画面 ----

/// 每块骨头十二个数，按行排的三乘四矩阵。带骨骼的模型就要这个。
fn Array.matrices(self: ref [Place]) -> [f32] {
    var out: [f32] = []
    for p in self {
        for v in [p.x.x, p.y.x, p.z.x, p.at.x, p.x.y, p.y.y, p.z.y, p.at.y, p.x.z, p.y.z, p.z.z, p.at.z] { out.push(f32(v)) }
    }
    move out
}
