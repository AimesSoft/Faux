module t : sim; use std.game.*
phase p
struct OutState { n: i32 }; var out: OutState = default
fn get<T>(a: T) -> T? { a }
system s in p { let x: i32? = 7; let y = get(x); if let z = y { out.n = z ?? 0 } }
