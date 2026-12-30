module readings : sim

var total:i32 = 0
extern fn measure(channel:i32)->i32

fn adjust(n:i32)->i32 { n }
fn record(n:i32)->i32 { total += adjust(n); total }
fn sample(channel:i32)->i32 { record(measure(channel)) }

task delayed(channel:i32) {
    yield
    sample(channel)
}
