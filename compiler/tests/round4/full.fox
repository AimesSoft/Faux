module t : sim; use std.game.*
phase p
struct OutState { trace: i32 }; var out: OutState = default
fn mark(x: i32) -> i32 { out.trace = out.trace * 10 + x; x }
fn f(x: i32) -> i32 { mark(4) }
fn g() -> i32 { #site f(mark(2)) }
system s in p { let x = g() }
