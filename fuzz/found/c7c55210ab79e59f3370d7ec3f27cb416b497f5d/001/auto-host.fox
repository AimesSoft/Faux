module sample :sim
phase p
enum Mood{Awake}
fn mood()->Mood{Mood.Awake}
fn score(m:Mood)->i32{match m{Mood.Awake=>1}}
fn adjust(value:i32)->i32{let raw=score(mood());value}
system step in p{}