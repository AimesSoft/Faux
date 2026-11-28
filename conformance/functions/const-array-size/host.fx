module t : sim
phase p
resource values { xs: [i32; 2], ys: [i32; 3] }
fn first<const N: i32>(xs: ref [i32; N], ys: ref [i32; N]) -> i32 { xs[0] + ys[0] }
system s in p { first(&world.values.xs, &world.values.ys) }
