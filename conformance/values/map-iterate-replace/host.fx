module t : sim; use std.game.*
phase p

struct Out { keys: [i32], live: OrderedMap<i32, i32>, sum: i32 }
var out: Out = default
system s in p {
    out.live[1] = 10; out.live[2] = 20; out.live[3] = 30
    for (k, v) in out.live {
        out.keys.push(k)
        out.sum += v
        if k == 1 {
            var fresh: OrderedMap<i32, i32> = OrderedMap()
            fresh[2] = 200; fresh[3] = 300; fresh[4] = 400
            out.live = move fresh
        }
    }
}
