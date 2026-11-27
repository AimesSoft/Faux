module t : sim
phase p
enum Mood { A }
resource out { n: i32 }
fn make() -> Mood { Mood.A }
fn f(x: Mood) -> i32 { match x { Mood.A => 3 } }
system s in p { world.out.n = f(make()) }
