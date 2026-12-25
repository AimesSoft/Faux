module t : sim; use std.game.*
phase p
system s in p {
    let three: [i32; 3] = [1, 2]
    print(format(three[0]))
}
