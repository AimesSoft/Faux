module t : sim
phase p
interface A {}
interface B {}
interface Score { fn score(self: ref Self) -> i32 }
impl A for i32 {}
impl B for bool {}
impl<T: A> A for [T] {}
impl<T: B> B for [T] {}
impl<T: A> Score for [T] { fn score(self: ref Self) -> i32 { 3 } }
impl<T: B> Score for [T] { fn score(self: ref Self) -> i32 { 5 } }
resource out { value: i32 }
system s in p {
    let xs: [[i32]] = [[7]]
    let ys: [[bool]] = [[true]]
    world.out.value = xs.score() + ys.score()
}
