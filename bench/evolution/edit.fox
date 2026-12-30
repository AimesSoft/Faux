module edit : sim

patch apply on load.kernel {
    around(seed, count) {
        var x = seed
        for i in 0..count { x = (3 * x + 7) % 32749 }
        x
    }
}
patch relay on load.send {
    around(x) { load.sink(x) + 1 }
}
patch relay8 on load.send8 {
    around(x, a, b, c, d, e, f, g) { load.sink8(x, a, b, c, d, e, f, g) + 1 }
}
