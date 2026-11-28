module t : sim
phase p
enum Mood { Idle, Score(i32) }
resource out { n: i32 }
fn value(mood: Mood) -> i32 {
    match mood { Mood.Score(0) => 10, Mood.Idle => 20, Mood.Score(n) => n }
}
system s in p { world.out.n = value(Mood.Score(0)) + value(Mood.Idle) + value(Mood.Score(7)) }
