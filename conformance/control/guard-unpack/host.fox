module t : sim; use std.game.*
phase p
struct OutState { x:i32?,n:i32 }; var out: OutState = default
system s in p {
guard let v = out.x else { out.n = 2; return }; out.n = v
}
