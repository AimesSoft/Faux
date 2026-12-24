module t : sim; use std.game.*
phase p
enum Mood { Idle, Score(i32) }
struct OutState { n: i32 }; var out: OutState = default
fn value(mood: Mood) -> i32 {
    match mood { Mood.Score(0) => 10, Mood.Idle => 20, Mood.Score(n) => n }
}
system s in p { out.n = value(Mood.Score(0)) + value(Mood.Idle) + value(Mood.Score(7)) }
