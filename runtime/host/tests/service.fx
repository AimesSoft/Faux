module service : sim
var total: i32 = 0
extern fn bonus(n: i32) -> i32
fn step(n: i32) -> i32 { total += n; total }
fn external() -> i32 { total += 1; total += bonus(total); total }
fn delivered(bytes: [i32], error: Text) -> i32 {
    if error != "" { return -1 }
    for value in bytes { total += value }
    total
}

var progress:i32=0
task delayed(n:i32) { progress=n; yield; progress+=n }
fn current()->i32 { progress }

fn make(n:i32)->escaping fn(i32)->i32 { fn(x:i32) { x+n } }
fn apply(f:escaping fn(i32)->i32,x:i32)->i32 { f(x) }
extern fn reflect<T>(x:T)->T
fn number(n:i32)->i32 { reflect(n) }
fn roundtrip()->i32 { let f=reflect(make(8)); f(2) }

enum Grade { Base, Plus }
fn grade(g:Grade)->i32 { match g { Grade.Base => 10, Grade.Plus => 20 } }
extern fn rating()->Grade
fn read_rating()->i32 { grade(rating()) }

fn announce(text:Text,n:i32)->i32 { print(text); 12/n }
