// 骨头的摆放、手脚的弯法，和挂在骨头上的布。
module body_test : any
use std.cloth.*
use std.math.*
use std.rig.*
use std.vec.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

fn near(a: Vec3, b: Vec3, gap: fix = 0.0001) -> bool { a.distance(b) < gap }

fn square(p: Place) -> bool {
    near(p.x.cross(p.y), p.z) and abs(p.x.dot(p.y)) < 0.0001 and abs(p.x.length() - 1.0) < 0.0001 and abs(p.y.length() - 1.0) < 0.0001
}

fn check_places(failed: inout i32) {
    let ahead = vec3(0.0, 0.0, -1.0)
    check("向左转", near(turned(0.25).turn(ahead), vec3(-1.0, 0.0, 0.0)), &failed)
    check("向前俯", near(turned(0.0, 0.25).turn(vec3(0.0, 1.0, 0.0)), ahead), &failed)
    check("向右歪", near(turned(0.0, 0.0, 0.25).turn(vec3(0.0, 1.0, 0.0)), vec3(1.0, 0.0, 0.0)), &failed)
    let p = vec3(0.3, -1.2, 2.0)
    let joint = vec3(1.0, 2.0, 3.0)
    let to = vec3(-4.0, 0.5, 0.25)
    for i in 0..12 {
        let t = fix(i) / 12.0
        let a = turned(t, t * 0.7 - 0.3, 0.2 - t).pinned(joint, to)
        let b = turned(-t, 0.1, t).pinned(to, p)
        check("转出来还是方的", square(a) and square(a.after(b)) and square(a.blend(b, 0.4)), &failed)
        check("关节落在指定的地方", near(a.put(joint), to), &failed)
        check("先后", near(a.after(b).put(p), a.put(b.put(p))), &failed)
        check("反过来", near(a.undo().put(a.put(p)), p) and near(a.put(a.undo().put(p)), p), &failed)
        check("转到另一个朝向", near(swing(a, b).turn(a.turn(p)), b.turn(p)), &failed)
        let from = a.x
        let way = a.x.plus(b.y.times(0.8)).normalized()
        check("最近的路", near(shortest_arc(from, way).turn(from), way) and square(shortest_arc(from, way)), &failed)
        check("主轴", square(facing_along(a.y, b.x)) and near(facing_along(a.y, b.x).y, a.y), &failed)
    }
    let up = vec3(0.0, 1.0, 0.0)
    check("没有提示也有朝向", square(facing_along(up, up)) and square(facing_along(vec3(1.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0))), &failed)
    check("两头", place(p).blend(place(to), 0.0) == place(p) and place(p).blend(place(to), 1.0) == place(to), &failed)
    let m = [turned(0.25).pinned(vec3(0.0, 0.0, 0.0), p)].matrices()
    check("矩阵", m.len() == 12 and abs(m[3] - 0.3) < 0.001 and abs(m[7] + 1.2) < 0.001 and abs(m[2] - 1.0) < 0.001, &failed)
}

fn check_limbs(failed: inout i32) {
    let root = vec3(0.0, 1.0, 0.0)
    let pole = vec3(0.0, 0.0, -1.0)
    for i in 0..10 {
        let target = vec3(0.1, 1.0 - fix(i) * 0.09, 0.2)
        let bent = reach(root, target, 0.5, 0.45, pole)
        check("够得到", near(bent.tip, target), &failed)
        check("骨头不变长", abs(bent.middle.distance(root) - 0.5) < 0.0001 and abs(bent.middle.distance(bent.tip) - 0.45) < 0.0001, &failed)
        check("朝前弯", bent.middle.minus(root.lerp(target, 0.5)).dot(pole) > 0.0, &failed)
    }
    let far = reach(root, vec3(0.0, -5.0, 0.0), 0.5, 0.45, pole)
    check("够不到就伸直", far.tip.y > 0.05 and far.tip.y < 0.06 and abs(far.tip.x) < 0.0001, &failed)
    let shin = limb(root, vec3(0.0, 0.5, 0.0), pole, vec3(1.0, 1.0, 0.0), vec3(1.5, 1.0, 0.0), pole)
    check("一节", near(shin.put(root), vec3(1.0, 1.0, 0.0)) and near(shin.put(vec3(0.0, 0.5, 0.0)), vec3(1.5, 1.0, 0.0)) and near(shin.turn(pole), pole), &failed)
}

fn rope(bone: i32, x: fix, count: i32, stiff: fix) -> Strand {
    var points: [Vec3] = []
    for k in 0..count { points.push(vec3(x, -0.1 * fix(k), 0.0)) }
    Strand { bone: bone, points: move points, stiff: stiff }
}

fn calm(at: Vec3) -> Vec3 { vec3(0.0, 0.0, 0.0) }
fn breeze(at: Vec3) -> Vec3 { vec3(20.0, 0.0, 0.0) }
fn apart(at: Vec3) -> Vec3 { vec3(if at.x > 0.05 { 30.0 } else { -30.0 }, 0.0, 0.0) }

fn check_cloth(failed: inout i32) {
    let hook = [place(vec3(0.0, 2.0, 0.0))]
    // 一根软绳横着放开，最后会垂直挂下来。
    var line = cloth()
    check("第一条", line.hang(rope(0, 0.0, 8, 0.0)) == 0, &failed)
    let tipped = [turned(0.0, 0.0, 0.25).pinned(vec3(0.0, 0.0, 0.0), vec3(0.0, 2.0, 0.0))]
    line.settle(&tipped)
    check("放开以前是横的", abs(line.beads[7].y - 2.0) < 0.001, &failed)
    var steady = true
    for _ in 0..900 {
        line.step(&hook, 0.016666667, 9.8, calm)
        for k in 1..8 { if abs(line.beads[k].distance(line.beads[k - 1]) - 0.1) > 0.001 { steady = false } }
    }
    check("绳子不变长", steady, &failed)
    check("最后垂下来", near(line.beads[7], vec3(0.0, 1.3, 0.0), 0.02), &failed)
    let bones = line.places(&hook)
    check("每节一块骨头", bones.len() == 7 and near(bones[6].put(vec3(0.0, -0.7, 0.0)), line.beads[7], 0.001) and square(bones[6]), &failed)

    // 有风就飘起来，不会越飘越高。
    for _ in 0..600 { line.step(&hook, 0.016666667, 9.8, breeze) }
    check("被风吹开", line.beads[7].x > 0.4 and line.beads[7].y < 2.0, &failed)

    // 身体挡得住，忽略的骨头挡不住。
    let ball = Capsule { bone: 0, a: vec3(0.05, -0.5, 0.0), b: vec3(0.05, -0.5, 0.0), ra: 0.2, rb: 0.2 }
    var shy = cloth([ball])
    shy.hang(rope(0, 0.0, 8, 0.0))
    var bold = cloth([ball])
    var brave = rope(0, 0.0, 8, 0.0)
    brave.ignore = [0]
    bold.hang(brave)
    for _ in 0..300 {
        shy.step(&hook, 0.016666667, 9.8, calm)
        bold.step(&hook, 0.016666667, 9.8, calm)
    }
    let middle = vec3(0.05, 1.5, 0.0)
    check("绕开身体", shy.beads[5].distance(middle) > 0.17 and bold.beads[5].distance(middle) < 0.06, &failed)
    check("圆棒外面的点不动", ball.outside(vec3(1.0, 0.0, 0.0)) == vec3(1.0, 0.0, 0.0), &failed)

    // 地面接得住；缝起来的两条不会散开。
    var low = cloth()
    low.hang(rope(0, 0.0, 8, 0.0))
    low.floor = 1.6
    for _ in 0..300 { low.step(&hook, 0.016666667, 9.8, calm) }
    check("落在地上", low.beads[7].y > 1.55, &failed)
    var loose = cloth()
    var sewn = cloth()
    for i in 0..2 {
        let x = 0.1 * fix(i)
        loose.hang(rope(0, x, 5, 0.0))
        sewn.hang(rope(0, x, 5, 0.0))
    }
    sewn.seams.push(Seam { left: 0, right: 1 })
    for _ in 0..200 {
        loose.step(&hook, 0.016666667, 9.8, apart)
        sewn.step(&hook, 0.016666667, 9.8, apart)
    }
    check("缝在一起", loose.beads[4].distance(loose.beads[9]) > 0.4 and sewn.beads[4].distance(sewn.beads[9]) < 0.2, &failed)
}

fn main() {
    var failed = 0
    check_places(&failed)
    check_limbs(&failed)
    check_cloth(&failed)
    if failed == 0 { print("全部通过") }
}
