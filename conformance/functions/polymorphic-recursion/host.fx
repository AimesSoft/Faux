module t : sim
phase p
fn grow<T>(value: ref T) { let values: [T] = []; grow(&values) }
system s in p { let n = 0; grow(&n) }
