module t : sim; use std.game.*
phase p
enum Mood { Idle, Score(i32) }
struct OutState { n: i32 }; var out: OutState = default
fn make(x: i32) -> Mood { Mood.Score(x) }
fn evaluate(mood: Mood) -> i32 {
    match mood { Mood.Idle => 100, Mood.Score(n) => n }
}
system s in p { out.n = evaluate(make(0)) + evaluate(make(4)) }
