// 向量和方块世界。
module voxel_test : any
use std.bits.*
use std.hash.*
use std.list.*
use std.math.*
use std.vec.*
use std.voxel.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

fn near(a: fix, b: fix) -> bool { abs(a - b) < 0.000001 }

fn check_rays(failed: inout i32) {
    for i in 0..60 {
        let origin = vec3(fraction(hash(1, i)) * 20.0 - 10.0, fraction(hash(2, i)) * 20.0 - 10.0, fraction(hash(3, i)) * 20.0 - 10.0)
        let look = facing(fraction(hash(4, i)), fraction(hash(5, i)) * 0.5 - 0.25)
        var r = ray(origin, look)
        check("从自己的方块出发", r.block == origin.cell() and r.distance == 0.0, &failed)
        for _ in 0..40 {
            let before = r.block
            let last = r.distance
            r.advance()
            check("一次过一面", before.steps(r.block) == 1 and r.block.plus(r.face) == before, &failed)
            check("越走越远", r.distance >= last, &failed)
            // 刚过界的那一点，离新旧两个方块的公共面不远。
            let at = origin.plus(look.times(r.distance))
            let off = at.minus(r.block.center())
            check("视线真的经过", abs(off.x) < 0.5001 and abs(off.y) < 0.5001 and abs(off.z) < 0.5001, &failed)
        }
    }
    var straight = ray(vec3(0.5, 0.5, 0.5), vec3(0.0, -3.0, 0.0))
    for _ in 0..100 { straight.advance() }
    check("笔直往下", straight.block == int3(0, -100, 0) and straight.face == int3(0, 1, 0) and near(straight.distance, 99.5), &failed)
    var stuck = ray(vec3(0.5, 0.5, 0.5), vec3(0.0, 0.0, 0.0))
    for _ in 0..3 { stuck.advance() }
    check("没有方向", stuck.block == int3(0, 0, 0) and stuck.distance >= 1000000.0, &failed)
}

/// 让一个身体在有地面和墙的地方落下、撞墙，用的就是文档里说的三步。
fn walk(from: Vec3, motion: Vec3, times: i32) -> Vec3 {
    var feet = from
    for _ in 0..times {
        for axis in [1, 0, 2] {
            let me = body(feet, 0.6, 1.8)
            let by = if axis == 0 { vec3(motion.x, 0.0, 0.0) } else if axis == 1 { vec3(0.0, motion.y, 0.0) } else { vec3(0.0, 0.0, motion.z) }
            var go = by.x + by.y + by.z
            let near_blocks = me.blocks(by)
            for x in near_blocks.low.x..near_blocks.high.x {
                for y in near_blocks.low.y..near_blocks.high.y {
                    for z in near_blocks.low.z..near_blocks.high.z {
                        // 地面在 y = -1 那一层，墙从 x = 3 开始。
                        if y >= 0 and x < 3 { continue }
                        let wall = block_body(int3(x, y, z))
                        go = if axis == 0 { me.clip_x(wall, go) } else if axis == 1 { me.clip_y(wall, go) } else { me.clip_z(wall, go) }
                    }
                }
            }
            feet = if axis == 0 { vec3(feet.x + go, feet.y, feet.z) } else if axis == 1 { vec3(feet.x, feet.y + go, feet.z) } else { vec3(feet.x, feet.y, feet.z + go) }
        }
    }
    feet
}

fn main() {
    var failed = 0
    let a = vec3(1.0, 2.0, 3.0)
    let b = vec3(-2.0, 0.5, 4.0)
    check("点乘叉乘", a.cross(b).dot(a) == 0.0 and a.cross(b).dot(b) == 0.0 and a.dot(b) == 11.0, &failed)
    check("长度", near(vec3(2.0, 3.0, 6.0).length(), 7.0) and near(vec2(3.0, 4.0).length(), 5.0) and vec2(0.0, 0.0).length() == 0.0, &failed)
    check("大坐标", abs(vec2(1000000000.0, 1000000000.0).length() - 1414213562.373) < 1.0 and near(vec3(2000000000.0, 1.0, 0.0).normalized().x, 1.0), &failed)
    check("小坐标", near(vec3(0.0000001, 0.0, 0.0).normalized().x, 1.0) and vec3(0.0, 0.0, 0.0).normalized() == vec3(0.0, 0.0, 0.0), &failed)
    let turned = vec2(1.0, 0.0).rotated(0.25)
    check("转", near(turned.x, 0.0) and near(turned.y, 1.0) and near(vec2(-1.0, 1.0).angle(), 0.375) and vec2(1.0, 0.0).cross(turned) > 0.0, &failed)
    check("格子", vec2(-0.5, 1.5).cell() == int2(-1, 1) and int2(-1, 1).center() == vec2(-0.5, 1.5) and int2(0, 0).king_steps(int2(3, -5)) == 5, &failed)
    check("朝向", near(facing(0.0, 0.25).y, 1.0) and near(facing(0.25, 0.0).z, 1.0) and near(facing(0.3, 0.1).length(), 1.0), &failed)

    for at in [int3(0, 0, 0), int3(-1, -16, -17), int3(1048575, -1048576, 5), int3(15, 16, 4095)] {
        check("压缩往返", unpack(pack(at)) == at, &failed)
        let slot = chunk_slot(at)
        let inside = at.minus(chunk_origin(chunk_of(at)))
        check("区块", slot == inside.y * 256 + inside.z * 16 + inside.x and slot >= 0 and slot < 4096, &failed)
    }
    let ways = sides()
    for side in 0..6 { check("相对的面", ways[side].plus(ways[opposite_side(side)]) == int3(0, 0, 0), &failed) }

    let box = Box { low: int3(0, 0, 0), high: int3(4, 4, 4) }
    let beside = Box { low: int3(4, 0, 0), high: int3(8, 4, 4) }
    let across = Box { low: int3(3, -2, 1), high: int3(9, 2, 2) }
    check("盒子", not box.overlaps(beside) and box.overlaps(across) and box.meet(across).size() == int3(1, 2, 1) and box.has(int3(3, 3, 3)) and not box.has(int3(4, 0, 0)), &failed)
    check_rays(&failed)

    let landed = walk(vec3(0.5, 3.0, 0.5), vec3(0.0, -0.7, 0.0), 10)
    check("落地", landed == vec3(0.5, 0.0, 0.5), &failed)
    let slid = walk(vec3(0.5, 0.0, 0.5), vec3(0.4, -0.7, 0.25), 20)
    check("贴墙滑行", near(slid.x, 2.7) and slid.y == 0.0 and near(slid.z, 5.5), &failed)
    check("重叠", body(landed, 0.6, 1.8).touches(block_body(int3(0, 0, 0))) and not body(landed, 0.6, 1.8).touches(block_body(int3(0, -1, 0))), &failed)
    if failed == 0 { print("全部通过") }
}
