module sample : sim
extern fn external(a:i32=1, b:i32=a+1, c:i32=b+2)->i32
phase p
resource out {n:i32}
system tick in p {world.out.n+=1}
