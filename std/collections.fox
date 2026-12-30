// 几种常用的数据结构。语言没有带类型参数的结构，所以这里的做法是：东西放在自己的数组里，
// 库负责管次序和下标。
module std.collections : any

// ---- 优先队列：数组里放 `(优先级, 东西)`，每次取出优先级最小的。 ----

/// 放进去一个。
fn Array.heap_push<T>(self: inout [(i32, T)], priority: i32, item: T) {
    self.push((priority, item))
    var at = self.len() - 1
    while at > 0 {
        let above = (at - 1) / 2
        if priority_at(&self, above) <= priority { break }
        exchange(&self, at, above)
        at = above
    }
}

/// 取出优先级最小的，连同优先级；空了是 `none`。优先级相同的谁先出来不保证，但每次运行都一样。
fn Array.heap_pop<T>(self: inout [(i32, T)]) -> (i32, T)? {
    let count = self.len() - 1
    if count < 0 { return none }
    exchange(&self, 0, count)
    let least = self.pop()
    var at = 0
    loop {
        var small = at
        for child in 2 * at + 1..min(2 * at + 3, count) {
            if priority_at(&self, child) < priority_at(&self, small) { small = child }
        }
        if small == at { return least }
        exchange(&self, at, small)
        at = small
    }
}

fn priority_at<T>(heap: ref [(i32, T)], at: i32) -> i32 {
    let (priority, _) = heap[at]
    priority
}

fn exchange<T>(heap: inout [(i32, T)], i: i32, j: i32) {
    let kept = heap[i]
    heap[i] = heap[j]
    heap[j] = kept
}

// ---- 环形队列：固定大小，两头都能放和取，不搬动里面的东西。 ----

/// 只记次序，东西放在自己的长度为 `size` 的数组里：
///
///     var recent = ring(3)
///     lines[recent.push_back()] = "新消息"      // 满了就挤掉最旧的
///     for i in 0..recent.count { print(lines[recent.slot(i)]) }
struct Ring { size: i32, head: i32 = 0, count: i32 = 0 }

fn ring(size: i32) -> Ring { Ring { size: size } }

/// 从头数第 `i` 个放在哪一格。
fn Ring.slot(self: Ring, i: i32) -> i32 { (self.head + i) % self.size }

fn Ring.is_full(self: Ring) -> bool { self.count == self.size }

/// 在尾部占一格，返回该写在哪里。已经满了就让出最前面的一个。
fn Ring.push_back(self: inout Ring) -> i32 {
    if self.count == self.size {
        self.head = (self.head + 1) % self.size
    } else {
        self.count += 1
    }
    self.slot(self.count - 1)
}

/// 在头部占一格。已经满了就让出最后面的一个。
fn Ring.push_front(self: inout Ring) -> i32 {
    self.head = (self.head + self.size - 1) % self.size
    if self.count < self.size { self.count += 1 }
    self.head
}

/// 取走头部的一个，返回它在哪里；空了是 `none`。
fn Ring.pop_front(self: inout Ring) -> i32? {
    if self.count == 0 { return none }
    let slot = self.head
    self.head = (self.head + 1) % self.size
    self.count -= 1
    slot
}

/// 取走尾部的一个。
fn Ring.pop_back(self: inout Ring) -> i32? {
    if self.count == 0 { return none }
    self.count -= 1
    self.slot(self.count)
}

// ---- 分组：一开始各自一组，不断合并，随时可问两个是不是一组。 ----

/// `above[i]` 是同组里更靠近代表的一个；自己指自己的是代表，它的 `sizes` 是全组的人数。
struct Groups { above: [i32], sizes: [i32], count: i32 }

fn groups(count: i32) -> Groups {
    var above: [i32] = []
    var sizes: [i32] = []
    for i in 0..count {
        above.push(i)
        sizes.push(1)
    }
    Groups { above: move above, sizes: move sizes, count: count }
}

/// `i` 所在组的代表。
fn Groups.leader(self: inout Groups, i: i32) -> i32 {
    var at = i
    while self.above[at] != at {
        // 顺路把链条缩短一半，下次更快。
        self.above[at] = self.above[self.above[at]]
        at = self.above[at]
    }
    at
}

fn Groups.same(self: inout Groups, a: i32, b: i32) -> bool { self.leader(a) == self.leader(b) }

/// 所在的组有多少个。
fn Groups.size_of(self: inout Groups, i: i32) -> i32 { self.sizes[self.leader(i)] }

/// 把两组并成一组；本来就是一组时返回 `false`。
fn Groups.join(self: inout Groups, a: i32, b: i32) -> bool {
    let first = self.leader(a)
    let second = self.leader(b)
    if first == second { return false }
    let big = if self.sizes[first] >= self.sizes[second] { first } else { second }
    let small = if big == first { second } else { first }
    self.above[small] = big
    self.sizes[big] += self.sizes[small]
    self.count -= 1
    true
}
