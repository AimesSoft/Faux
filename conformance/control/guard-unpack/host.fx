module t : sim
phase p
resource out { x:i32?,n:i32 }
system s in p {
guard let v = world.out.x else { world.out.n = 2; return }; world.out.n = v
}
