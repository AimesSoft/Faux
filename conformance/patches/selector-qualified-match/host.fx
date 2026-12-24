module t : sim; use std.game.*
phase p
enum Mood { A }
struct OutState { n: i32 }; var out: OutState = default
fn damage(x: Mood) -> i32 { match x { Mood.A => 3 } }
system s in p { out.n = damage(Mood.A) }
