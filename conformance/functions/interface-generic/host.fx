module t : sim
phase p
interface Score { fn score(self: ref Self) -> i32 }
interface Head { type Item; fn head(self: ref Self) -> Item }
impl Score for i32 { fn score(self: ref Self) -> i32 { self } }
impl<T: Score> Score for [T] { fn score(self: ref Self) -> i32 { self[0].score() } }
impl<const N: i32> Score for [i32; N] { fn score(self: ref Self) -> i32 { N + self[0] } }
impl Head for i32 { type Item = i32; fn head(self: ref Self) -> Item { self } }
impl<T: Head> Head for [T] { type Item = T.Item; fn head(self: ref Self) -> Item { self[0].head() } }
fn score<T: Score>(value: ref T) -> i32 { value.score() }
fn head<T: Head>(value: ref [T]) -> T.Item { value.head() }
resource out { value: i32 }
resource fixed { ys: [i32; 2] }
system s in p {
    let xs: [i32] = [7]
    world.fixed.ys[0] = 3
    world.out.value = score(&xs) + world.fixed.ys.score() + head(&xs)
}
