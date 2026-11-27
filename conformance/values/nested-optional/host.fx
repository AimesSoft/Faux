module t : sim
phase p
resource out { n: i32 }
fn get<T>(a: T) -> T? { a }
system s in p { let x: i32? = 7; let y = get(x); if let z = y { world.out.n = z ?? 0 } }
