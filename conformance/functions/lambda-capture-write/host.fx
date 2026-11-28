module t : sim
fn outer() {
    var value = 1
    let update = fn() -> () { value = 2 }
    update()
}
