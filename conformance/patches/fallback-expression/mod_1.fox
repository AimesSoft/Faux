module m : sim
use t.*
extend Mood {
    New(a: i32, b: i32) else if a == 0 { Mood.Idle } else { Mood.Score(b - a) }
}
patch replacement on make { replace(x) { Mood.New(x, 11) } }
