module t : sim; use std.game.*
phase p
struct Field { n: i32 }
struct In { fields: [Field; 2] }
struct OutState { total: i32 }; var out: OutState = default
system s in p {
    for item in inputs::<In>() {
        out.total += item.fields[0].n * 10 + item.fields[1].n
    }
}
