module t : sim
phase p
resource out { n: i32 }
fn read(x:ref i32?) {}
system s in p {
read(&world.out.n)
}
