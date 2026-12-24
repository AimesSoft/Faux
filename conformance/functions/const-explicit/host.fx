module t : sim; use std.game.*
phase p
struct ValuesState { xs: [i32; 2] }; var values: ValuesState = default
struct OutState { n: i32 }; var out: OutState = default
fn marker<const N: i32>() -> i32 { 1 }
fn first<T, const N: i32>(xs: ref [T; N]) -> T { xs[0] }
fn forward<T, const M: i32>(xs: ref [T; M]) -> T { first::<M>(&xs) }
system s in p {
    values.xs[0] = 7
    out.n = forward::<2>(&values.xs) + marker::<-1>()
}
