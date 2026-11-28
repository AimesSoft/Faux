module t : sim
phase p
resource out { count: i32, wide: u64, single: f32, double: f64, fixed: fix }
fn count<const N: i32>(value: i32 = N) -> i32 { N + value }
fn forward<const M: i32>() -> i32 { count::<M>() }
fn wide<const N: u64>() -> u64 { N }
fn single<const N: f32>() -> f32 { N }
fn double<const N: f64>() -> f64 { N }
fn fixed<const N: fix>() -> fix { N }
system s in p {
    world.out.count = forward::<-3>() + count::<5>(2)
    world.out.wide = wide::<18446744073709551615>()
    world.out.single = single::<1.5>()
    world.out.double = double::<-0.25>()
    world.out.fixed = fixed::<0.125>()
}
