module t : sim
resource out { n: i32 }
fn choose(flag: bool) -> i32 { (if flag { return 4 } else { 2 }) }
fn f() {
    for k in 0..3 {
        (if k == 1 { continue } else {});
        let v = #site (1)
        world.out.n += v
    }
    world.out.n += choose(true) + choose(false)
}
