module example : sim
phase p
resource result { n: i32 }
fn add(a: i32
       b: i32) -> i32 { a + b }
system tick in p { world.result.n = add(2, 3) }
