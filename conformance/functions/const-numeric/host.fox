module t : sim; use std.game.*
phase p
struct OutState { count: i32 }; var out: OutState = default
fn marker<const Size: u64, const Rate: f32, const Bias: f64, const Scale: fix>() -> i32 { 1 }
fn forward<const Rate: f32>() -> i32 { marker::<18446744073709551615, Rate, -0.25, 0.1>() }
system s in p { out.count = forward::<-0.0>() + forward::<0.0>() }
