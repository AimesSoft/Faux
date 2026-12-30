module t : sim; use std.game.*
phase p
struct ValuesState { xs: [i32; 2], ys: [i32; 3] }; var values: ValuesState = default
fn first<const N: i32>(xs: ref [i32; N], ys: ref [i32; N]) -> i32 { xs[0] + ys[0] }
system s in p { first(&values.xs, &values.ys) }
