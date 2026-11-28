module t : sim
phase p
struct Field { n: i32 }
struct In { fields: [Field; 2] }
resource out { total: i32 }
system s in p {
    for item in inputs(In) {
        world.out.total += item.fields[0].n * 10 + item.fields[1].n
    }
}
