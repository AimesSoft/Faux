module t : sim
phase p
resource out { single: bool, double: bool, fixed: bool }
fn s() -> f32 { 16777216.0 }
fn d() -> f64 { 9007199254740992.0 }
fn f() -> fix { 0.0 }
system tick in p {
    world.out.single = s() == 16777218.0
    world.out.double = d() == 9007199254740994.0
    world.out.fixed = f() == -0.00000000023283064365386962890625
}
