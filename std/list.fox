// 数组的常用操作，都写成数组上的方法。名字像动词的（`sort`、`reverse`）就地改，
// 其余的给出新数组或者一个值，原来的不动。
module std.list : any

// ---- 造 ----

/// 从 `low` 数到 `high` 之前：`numbers(0, 3)` 是 `[0, 1, 2]`。
fn numbers(low: i32, high: i32) -> [i32] {
    var out: [i32] = []
    for i in low..high { out.push(i) }
    move out
}

/// `count` 个一样的东西。
fn filled<T>(count: i32, item: T) -> [T] {
    var out: [T] = []
    for _ in 0..count { out.push(item) }
    move out
}

// ---- 问 ----

fn Array.last<T>(self: ref [T]) -> T? { if self.len() == 0 { none } else { self[self.len() - 1] } }

/// 第一个等于 `item` 的在哪里。
fn Array.index_of<T>(self: ref [T], item: T) -> i32? {
    for i in 0..self.len() { if self[i] == item { return i } }
    none
}

/// 第一个合格的在哪里。
fn Array.find<T>(self: ref [T], good: fn(T) -> bool) -> i32? {
    for i in 0..self.len() { if good(self[i]) { return i } }
    none
}

/// 有没有合格的；空数组没有。
fn Array.any<T>(self: ref [T], good: fn(T) -> bool) -> bool {
    for x in self { if good(x) { return true } }
    false
}

/// 是不是全都合格；空数组算是。
fn Array.all<T>(self: ref [T], good: fn(T) -> bool) -> bool {
    for x in self { if not good(x) { return false } }
    true
}

/// 有几个合格的。
fn Array.count<T>(self: ref [T], good: fn(T) -> bool) -> i32 {
    var total = 0
    for x in self { if good(x) { total += 1 } }
    total
}

/// 得分最高的那个在哪里，并列时取靠前的；空数组没有。要最低的，就把得分取负。
fn Array.best<T, S>(self: ref [T], score: fn(T) -> S) -> i32? {
    if self.len() == 0 { return none }
    var best = 0
    var top = score(self[0])
    for i in 1..self.len() {
        let mine = score(self[i])
        if mine > top {
            best = i
            top = mine
        }
    }
    best
}

/// 从小到大排好的数组里，第一个不小于 `item` 的位置；全都更小时是数组的长度。
fn Array.lower_bound<T>(self: ref [T], item: T) -> i32 {
    var low = 0
    var high = self.len()
    while low < high {
        let middle = low + (high - low) / 2
        if self[middle] < item { low = middle + 1 } else { high = middle }
    }
    low
}

// ---- 变 ----

fn Array.map<T, U>(self: ref [T], f: fn(T) -> U) -> [U] {
    var out: [U] = []
    for x in self { out.push(f(x)) }
    move out
}

fn Array.filter<T>(self: ref [T], keep: fn(T) -> bool) -> [T] {
    var out: [T] = []
    for x in self { if keep(x) { out.push(x) } }
    move out
}

/// 从 `first` 开始，把元素一个个并进来：`xs.fold(0, fn(sum: i32, x: i32) { sum + x })`。
fn Array.fold<T, A>(self: ref [T], first: A, step: fn(A, T) -> A) -> A {
    var total = first
    for x in self { total = step(total, x) }
    total
}

/// 从 `from` 到 `to` 之前的一段。两端超出数组时按数组的边界截。
fn Array.slice<T>(self: ref [T], from: i32, to: i32) -> [T] {
    var out: [T] = []
    for i in max(from, 0)..min(to, self.len()) { out.push(self[i]) }
    move out
}

/// 两个数组配成对，长的那个多出来的不要。
fn Array.zip<T, U>(self: ref [T], other: ref [U]) -> [(T, U)] {
    var out: [(T, U)] = []
    for i in 0..min(self.len(), other.len()) { out.push((self[i], other[i])) }
    move out
}

/// 去掉重复的，留下每种第一次出现的那个。逐个比较，适合不太长的数组。
fn Array.unique<T>(self: ref [T]) -> [T] {
    var out: [T] = []
    for x in self { if not out.contains(x) { out.push(x) } }
    move out
}

// ---- 就地改 ----

fn Array.swap<T>(self: inout [T], i: i32, j: i32) {
    let kept = self[i]
    self[i] = self[j]
    self[j] = kept
}

fn Array.reverse<T>(self: inout [T]) {
    let last = self.len() - 1
    for i in 0..self.len() / 2 { self.swap(i, last - i) }
}

/// 把另一个数组接在后面。
fn Array.append<T>(self: inout [T], other: ref [T]) {
    for x in other { self.push(x) }
}

/// 插在第 `at` 个之前，后面的依次后移；`at` 等于长度时就是追加。
fn Array.insert_at<T>(self: inout [T], at: i32, item: T) {
    self.push(item)
    var i = self.len() - 1
    while i > at {
        self.swap(i, i - 1)
        i -= 1
    }
}

/// 取走第 `at` 个，后面的依次前移。
fn Array.remove_at<T>(self: inout [T], at: i32) -> T {
    let item = self[at]
    for i in at..self.len() - 1 { self[i] = self[i + 1] }
    self.pop()
    item
}

/// 取走第 `at` 个，用最后一个补上它的位置。不保持次序，但不管数组多长都一样快。
fn Array.swap_remove<T>(self: inout [T], at: i32) -> T {
    let item = self[at]
    self[at] = self[self.len() - 1]
    self.pop()
    item
}

/// 从小到大排好。元素应当是数。
fn Array.sort<T>(self: inout [T]) { self.sort_by(fn(a: T, b: T) { a < b }) }

/// 按 `before(a, b)`（`a` 是否应当排在 `b` 前面）排好。排序是稳定的：不分先后的保持原来的次序。
fn Array.sort_by<T>(self: inout [T], before: fn(T, T) -> bool) {
    let count = self.len()
    var spare = self.clone()
    // 归并：每一轮把相邻的两段有序的并成一段，段长依次翻倍。
    var width = 1
    var swapped = false
    while width < count {
        if swapped { merge_runs(&self, &spare, width, before) } else { merge_runs(&spare, &self, width, before) }
        swapped = not swapped
        width = if width > count / 2 { count } else { width * 2 }
    }
    if swapped { for i in 0..count { self[i] = spare[i] } }
}

/// 把 `from` 里长为 `width` 的相邻两段两两并起来，写进 `into`。
fn merge_runs<T>(into: inout [T], from: ref [T], width: i32, before: fn(T, T) -> bool) {
    let count = from.len()
    var low = 0
    while low < count {
        let middle = low + min(width, count - low)
        let high = middle + min(width, count - middle)
        var left = low
        var right = middle
        for at in low..high {
            if right >= high or left < middle and not before(from[right], from[left]) {
                into[at] = from[left]
                left += 1
            } else {
                into[at] = from[right]
                right += 1
            }
        }
        low = high
    }
}
