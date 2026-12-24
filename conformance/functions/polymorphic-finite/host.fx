module t : sim; use std.game.*
phase p
struct OutState { value: i32 }; var out: OutState = default
fn finite<T, U>(left: ref T, right: ref U, again: bool) -> i32 {
    if again { finite(&right, &left, false) } else { 7 }
}
system s in p { let n = 0; let b = true; out.value = finite(&n, &b, true) }
