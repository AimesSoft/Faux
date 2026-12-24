// 立体的方块世界：整数的盒子、区块换算、视线穿过哪些方块、物体撞上方块能走多远。
module std.voxel : any
use std.vec.*
use std.math.*
use std.bits.*

// ---- 区块 ----

/// 区块的边长是 `1 << chunk_bits`，也就是 16。
const chunk_bits: i32 = 4

/// 方块所在的区块。负坐标也对：-1 在 -1 号区块。
fn chunk_of(block: Int3) -> Int3 { int3(block.x >> chunk_bits, block.y >> chunk_bits, block.z >> chunk_bits) }

/// 区块里第一个方块的坐标。
fn chunk_origin(chunk: Int3) -> Int3 { chunk.times(1 << chunk_bits) }

/// 方块在自己的区块数组里的下标，0 到 4095。先沿 x，再沿 z，最后沿 y，同一层的挨在一起。
fn chunk_slot(block: Int3) -> i32 {
    let last = (1 << chunk_bits) - 1
    (((bit_and(block.y, last) << chunk_bits) + bit_and(block.z, last)) << chunk_bits) + bit_and(block.x, last)
}

/// 三个坐标压成一个数，每个 21 位，能存 -1048576 到 1048575。适合当键或者排序。
fn pack(at: Int3) -> i64 {
    let mask: i64 = 2097151
    bit_or(bit_or(bit_and(i64(at.x), mask), bit_and(i64(at.y), mask) << 21), bit_and(i64(at.z), mask) << 42)
}

/// `pack` 的反面。
fn unpack(packed: i64) -> Int3 { int3(coordinate(packed), coordinate(packed >> 21), coordinate(packed >> 42)) }

fn coordinate(packed: i64) -> i32 {
    let low = i32(bit_and(packed, 2097151))
    if low >= 1048576 { low - 2097152 } else { low }
}

/// 六个面朝外的方向。`side` 与 `opposite_side(side)` 是相对的两面。
fn sides() -> [Int3] {
    [int3(-1, 0, 0), int3(1, 0, 0), int3(0, -1, 0), int3(0, 1, 0), int3(0, 0, -1), int3(0, 0, 1)]
}
fn opposite_side(side: i32) -> i32 { bit_xor(side, 1) }

// ---- 整数的盒子 ----

/// 从 `low` 到 `high`，`high` 那一边不算在内，所以挨着的盒子不重叠，边长就是相减。
struct Box { low: Int3, high: Int3 }

fn Box.size(self: Box) -> Int3 { self.high.minus(self.low) }

fn Box.has(self: Box, at: Int3) -> bool {
    at.x >= self.low.x and at.y >= self.low.y and at.z >= self.low.z
        and at.x < self.high.x and at.y < self.high.y and at.z < self.high.z
}

fn Box.is_empty(self: Box) -> bool {
    self.low.x >= self.high.x or self.low.y >= self.high.y or self.low.z >= self.high.z
}

/// 两个盒子共有的部分，可能是空的。
fn Box.meet(self: Box, other: Box) -> Box {
    Box {
        low: int3(max(self.low.x, other.low.x), max(self.low.y, other.low.y), max(self.low.z, other.low.z)),
        high: int3(min(self.high.x, other.high.x), min(self.high.y, other.high.y), min(self.high.z, other.high.z)),
    }
}

fn Box.overlaps(self: Box, other: Box) -> bool { not self.meet(other).is_empty() }

// ---- 视线 ----

/// 沿一条直线依次走过每个方块，一个也不漏。用来瞄准、放方块、判断看不看得见：
///
///     var r = ray(eye, look)
///     while r.distance < 6.0 {
///         if is_solid(r.block) { return r }      // 打中 r.block，命中的面朝 r.face
///         r.advance()
///     }
struct Ray {
    /// 现在所在的方块。
    block: Int3
    /// 进入这个方块时穿过的那一面朝哪边，也就是新方块该放的方向；还在起点时是零。
    face: Int3
    /// 进入这个方块时离起点多远。
    distance: fix
    /// 每个方向往哪边走，走一格要多长，下一次过界在多远。
    step: Int3
    stride: Vec3
    next: Vec3
}

/// 从 `origin` 朝 `direction` 出发，`direction` 不必是单位长度；零向量哪里也不去。
fn ray(origin: Vec3, direction: Vec3) -> Ray {
    let way = direction.normalized()
    let block = origin.cell()
    Ray {
        block: block,
        face: int3(0, 0, 0),
        distance: 0.0,
        step: int3(way_sign(way.x), way_sign(way.y), way_sign(way.z)),
        stride: vec3(stride_of(way.x), stride_of(way.y), stride_of(way.z)),
        next: vec3(first_wall(origin.x, way.x), first_wall(origin.y, way.y), first_wall(origin.z, way.z)),
    }
}

/// 几乎不动的方向当作永远不过界，免得相除越界。
const never: fix = 1000000.0
const still: fix = 0.00001

fn way_sign(along: fix) -> i32 { if along > still { 1 } else if along < -still { -1 } else { 0 } }
fn stride_of(along: fix) -> fix { if way_sign(along) == 0 { never } else { 1.0 / abs(along) } }
fn first_wall(origin: fix, along: fix) -> fix {
    if way_sign(along) == 0 { return never }
    let into = fract(origin)
    (if along > 0.0 { 1.0 - into } else { into }) / abs(along)
}

/// 走进下一个方块。同时碰到几面墙时按 x、y、z 的次序一次过一面。
fn Ray.advance(self: inout Ray) {
    if self.next.x <= self.next.y and self.next.x <= self.next.z {
        self.distance = self.next.x
        self.block.x += self.step.x
        self.next.x = min(self.next.x + self.stride.x, never)
        self.face = int3(-self.step.x, 0, 0)
    } else if self.next.y <= self.next.z {
        self.distance = self.next.y
        self.block.y += self.step.y
        self.next.y = min(self.next.y + self.stride.y, never)
        self.face = int3(0, -self.step.y, 0)
    } else {
        self.distance = self.next.z
        self.block.z += self.step.z
        self.next.z = min(self.next.z + self.stride.z, never)
        self.face = int3(0, 0, -self.step.z)
    }
}

// ---- 会动的物体 ----

/// 占据空间的一个长方体，坐标是定点数。
struct Body { low: Vec3, high: Vec3 }

/// 脚下正中在 `feet`、宽 `width`、高 `height` 的身体。
fn body(feet: Vec3, width: fix, height: fix) -> Body {
    let half = width * 0.5
    Body { low: vec3(feet.x - half, feet.y, feet.z - half), high: vec3(feet.x + half, feet.y + height, feet.z + half) }
}

/// 一个方块占的空间。
fn block_body(at: Int3) -> Body {
    let low = vec3(fix(at.x), fix(at.y), fix(at.z))
    Body { low: low, high: low.plus(vec3(1.0, 1.0, 1.0)) }
}

fn Body.moved(self: Body, by: Vec3) -> Body { Body { low: self.low.plus(by), high: self.high.plus(by) } }

/// 两个身体真的重叠；只是贴着不算。
fn Body.touches(self: Body, other: Body) -> bool {
    self.low.x < other.high.x and other.low.x < self.high.x and self.low.y < other.high.y
        and other.low.y < self.high.y and self.low.z < other.high.z and other.low.z < self.high.z
}

/// 身体从现在的位置移动 `by` 的路上可能碰到的方块。只要检查这些就够了。
fn Body.blocks(self: Body, by: Vec3) -> Box {
    let low = vec3(min(self.low.x, self.low.x + by.x), min(self.low.y, self.low.y + by.y), min(self.low.z, self.low.z + by.z))
    let high = vec3(max(self.high.x, self.high.x + by.x), max(self.high.y, self.high.y + by.y), max(self.high.z, self.high.z + by.z))
    Box { low: low.cell(), high: int3(cell_of(ceil(high.x)), cell_of(ceil(high.y)), cell_of(ceil(high.z))) }
}

/// 沿一个轴移动 `by`，被 `wall` 挡住时能走多远。先对路上每个实心方块求一遍 y，移动，再求 x，再求 z，
/// 就是方块世界里走路和落地的算法：贴着墙能滑，不会穿过去，也不会嵌进去。
fn Body.clip_x(self: Body, wall: Body, by: fix) -> fix {
    let beside = self.low.y < wall.high.y and wall.low.y < self.high.y and self.low.z < wall.high.z and wall.low.z < self.high.z
    if beside { clip(self.low.x, self.high.x, wall.low.x, wall.high.x, by) } else { by }
}
fn Body.clip_y(self: Body, wall: Body, by: fix) -> fix {
    let beside = self.low.x < wall.high.x and wall.low.x < self.high.x and self.low.z < wall.high.z and wall.low.z < self.high.z
    if beside { clip(self.low.y, self.high.y, wall.low.y, wall.high.y, by) } else { by }
}
fn Body.clip_z(self: Body, wall: Body, by: fix) -> fix {
    let beside = self.low.x < wall.high.x and wall.low.x < self.high.x and self.low.y < wall.high.y and wall.low.y < self.high.y
    if beside { clip(self.low.z, self.high.z, wall.low.z, wall.high.z, by) } else { by }
}

fn clip(low: fix, high: fix, wall_low: fix, wall_high: fix, by: fix) -> fix {
    if by > 0.0 and high <= wall_low { min(by, wall_low - high) }
    else if by < 0.0 and low >= wall_high { max(by, wall_high - low) }
    else { by }
}
