module t : sim
phase p
system s in p { var xs = [1]; let index = 2; alias unused = xs[index] }
