// 会飘的东西：头发、斗篷、飘带、尾巴、挂着的链子。每一条是一串珠子，头一颗钉在骨头上，
// 其余的有惯性、会下坠、被风吹，还总想回到原来的形状。
module std.cloth : any
use std.math.*
use std.rig.*
use std.vec.*

/// 一条。`points` 是绑定姿势下各颗珠子的位置，相邻两颗之间的距离永远不变。
struct Strand {
    /// 钉在哪块骨头上。
    bone: i32
    points: [Vec3]
    /// 每六十分之一秒往原来的形状靠多少，0 是软绳，接近 1 就是硬的；越往末端越软。
    stiff: fix = 0.2
    /// 每秒损失多少倍的速度。布兜风，大一些；头发小一些。
    drag: fix = 3.4
    /// 要不要绕开身体。
    collides: bool = true
    /// 不用绕开的骨头。搭在胳膊上的布不必和胳膊较劲。
    ignore: [i32] = []
}

/// 身体的一段，飘的东西进不去：从 `a` 到 `b` 的圆棒，两头可以不一样粗。
struct Capsule { bone: i32, a: Vec3, b: Vec3, ra: fix, rb: fix }

/// 两条相邻的缝在一起，这样整片才像一块布。写的是第几条，珠子一颗对一颗。
struct Seam { left: i32, right: i32 }

/// 用 `cloth` 造出来，再一条条 `hang` 上去。
struct Cloth {
    seams: [Seam] = []
    /// 地面有多高，没有就一直垂下去。
    floor: fix? = none
    /// 每颗珠子现在在哪、上一步在哪，按挂上去的次序排。
    beads: [Vec3] = []
    past: [Vec3] = []
    /// 下面这些由 `hang` 填好。每颗珠子在绑定姿势下的位置、每条的珠子从哪颗到哪颗、它要绕开哪几段身体。
    rest: [Vec3] = []
    threads: [Thread] = []
    solids: [Capsule] = []
    touches: [i32] = []
}
struct Thread { bone: i32, from: i32, to: i32, stiff: fix, drag: fix, touch_from: i32, touch_to: i32 }

/// 一块还没有挂东西的布，`solids` 是它进不去的身体。
fn cloth(solids: [Capsule] = []) -> Cloth { Cloth { solids: solids.clone() } }

/// 挂上一条，返回它是第几条。
fn Cloth.hang(self: inout Cloth, strand: Strand) -> i32 {
    let from = self.rest.len()
    let touch_from = self.touches.len()
    for p in strand.points { self.rest.push(p) }
    if strand.collides {
        for i in 0..self.solids.len() { if not strand.ignore.contains(self.solids[i].bone) { self.touches.push(i) } }
    }
    self.threads.push(Thread {
        bone: strand.bone, from: from, to: self.rest.len(), stiff: strand.stiff, drag: strand.drag,
        touch_from: touch_from, touch_to: self.touches.len(),
    })
    self.threads.len() - 1
}

/// 过去 `time` 秒。`bones` 是每块骨头现在的位置，`weight` 是往下坠的加速度，
/// `wind` 告诉每颗珠子它那里的风有多大。
fn Cloth.step(self: inout Cloth, bones: ref [Place], time: fix, weight: fix, wind: fn(Vec3) -> Vec3) {
    if self.beads.len() != self.rest.len() { self.settle(&bones) }
    var solids: [Capsule] = []
    for c in self.solids {
        solids.push(Capsule { bone: c.bone, a: bones[c.bone].put(c.a), b: bones[c.bone].put(c.b), ra: c.ra, rb: c.rb })
    }
    for t in 0..self.threads.len() {
        let thread = self.threads[t]
        let bone = bones[thread.bone]
        let keep = clamp(1.0 - time * thread.drag, 0.0, 1.0)
        let stiff = min(thread.stiff * time * 60.0, 0.9)
        self.past[thread.from] = self.beads[thread.from]
        self.beads[thread.from] = bone.put(self.rest[thread.from])
        for i in thread.from + 1..thread.to {
            let now = self.beads[i]
            let above = self.beads[i - 1]
            let rest = self.rest[i].minus(self.rest[i - 1])
            var free = now.plus(now.minus(self.past[i]).times(keep)).plus(wind(now).times(time * time))
            free.y -= weight * time * time
            free = free.lerp(above.plus(bone.turn(rest)), stiff / fix(i - thread.from))
            for k in thread.touch_from..thread.touch_to { free = solids[self.touches[k]].outside(free) }
            if let floor = self.floor { free.y = max(free.y, floor) }
            let next = above.plus(free.minus(above).normalized().times(rest.length()))
            // 只挪这一颗会凭空多出动量，还一份给上一颗，甩起来才不会越甩越高。
            if i > thread.from + 1 { self.past[i - 1] = self.past[i - 1].plus(next.minus(free).times(0.85)) }
            self.past[i] = now
            self.beads[i] = next
        }
    }
    self.sew()
}

/// 立刻回到原来的形状，停住不动。瞬移之后用它，免得整条布从老地方甩过来。
fn Cloth.settle(self: inout Cloth, bones: ref [Place]) {
    self.beads.clear()
    self.past.clear()
    for t in 0..self.threads.len() {
        let thread = self.threads[t]
        for i in thread.from..thread.to {
            let at = bones[thread.bone].put(self.rest[i])
            self.beads.push(at)
            self.past.push(at)
        }
    }
}

/// 缝在一起的珠子不许扯开，也不许叠死。
fn Cloth.sew(self: inout Cloth) {
    for _ in 0..2 {
        for s in 0..self.seams.len() {
            let left = self.threads[self.seams[s].left]
            let right = self.threads[self.seams[s].right]
            for k in 1..min(left.to - left.from, right.to - right.from) {
                let i = left.from + k
                let j = right.from + k
                let rest = self.rest[j].distance(self.rest[i])
                let across = self.beads[j].minus(self.beads[i])
                let far = max(across.length(), 0.001)
                let want = clamp(far, rest * 0.72, rest * 1.12)
                let half = across.times((far - want) / far * 0.5)
                self.beads[i] = self.beads[i].plus(half)
                self.beads[j] = self.beads[j].minus(half)
            }
        }
    }
}

/// 每两颗相邻的珠子之间算一块骨头，按挂上去的次序排好。`bones` 和 `step` 时的一样。
fn Cloth.places(self: ref Cloth, bones: ref [Place]) -> [Place] {
    var out: [Place] = []
    for t in 0..self.threads.len() {
        let thread = self.threads[t]
        var above = bones[thread.bone]
        for i in thread.from..thread.to - 1 {
            // 还没走过第一步时按原来的形状。
            if self.beads.len() == self.rest.len() {
                let rest = self.rest[i + 1].minus(self.rest[i])
                // 在上一节的朝向上补一个最短的弯，整条不会拧。
                let bend = shortest_arc(above.turn(rest).normalized(), self.beads[i + 1].minus(self.beads[i]).normalized())
                above = bend.after(above).pinned(self.rest[i], self.beads[i])
            }
            out.push(above)
        }
    }
    move out
}

/// 落进圆棒里的点推到表面，外面的点不动。
fn Capsule.outside(self: Capsule, p: Vec3) -> Vec3 {
    let along = self.b.minus(self.a)
    let long = along.dot(along)
    let t = if long > 0.0 { unit(p.minus(self.a).dot(along) / long) } else { 0.0 }
    let center = self.a.plus(along.times(t))
    let radius = self.ra + (self.rb - self.ra) * t
    let off = p.minus(center)
    let far = off.dot(off)
    if far < radius * radius and far > 0.000001 { center.plus(off.normalized().times(radius)) } else { p }
}
