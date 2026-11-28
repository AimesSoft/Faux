module t : sim
phase p
enum Mood { Idle, Score(i32) }
resource out { n: i32 }
fn make(x: i32) -> Mood { Mood.Score(x) }
fn evaluate(mood: Mood) -> i32 {
    match mood { Mood.Idle => 100, Mood.Score(n) => n }
}
system s in p { world.out.n = evaluate(make(0)) + evaluate(make(4)) }
