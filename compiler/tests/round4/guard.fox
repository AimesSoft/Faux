module t : sim; use std.game.*
phase p
enum Mood { A }
struct OutState { n: i32 }; var out: OutState = default
fn make() -> Mood { Mood.A }
fn f(x: Mood) -> i32 { match x { Mood.A => 3 } }
system s in p { out.n = f(make()) }
