module call_scope : sim
fn g(x:i32) -> i32 { x }
fn f(flag:bool, x:i32) -> i32 {
  let first = g(x)
  if flag {
    let inside = first
    return g(g(inside))
  }
  g(first)
}
patch nested on f at call g[3] { replace(x) { host.inside } }
patch outside on f at call g[4] { replace(x) { host.first } }
