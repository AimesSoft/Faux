module t : sim
phase p
resource out { value: i32 }
fn finite<T, U>(left: ref T, right: ref U, again: bool) -> i32 {
    if again { finite(&right, &left, false) } else { 7 }
}
system s in p { let n = 0; let b = true; world.out.value = finite(&n, &b, true) }
