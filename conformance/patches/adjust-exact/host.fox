module t : sim; use std.game.*
phase p
struct OutState { single: bool, double: bool, fixed: bool }; var out: OutState = default
fn s() -> f32 { 16777216.0 }
fn d() -> f64 { 9007199254740992.0 }
fn f() -> fix { 0.0 }
system tick in p {
    out.single = s() == 16777218.0
    out.double = d() == 9007199254740994.0
    out.fixed = f() == -0.00000000023283064365386962890625
}
