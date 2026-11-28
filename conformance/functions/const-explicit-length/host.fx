module t : sim
resource values { xs: [i32; 2] }
fn first<const N: i32>(xs: ref [i32; N]) -> i32 { xs[0] }
fn invalid() -> i32 { first::<3>(&world.values.xs) }
