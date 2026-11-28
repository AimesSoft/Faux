module t:sim
resource out{n:i32}
fn f()->i32{let x=(if false{return 4}else{2});x}