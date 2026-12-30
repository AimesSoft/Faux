// 让东西动得好看：缓动、补间、弹簧、计时。时间的单位由你定，按帧数还是按秒都行。
module std.motion : any
use std.math.*

// ---- 缓动：把匀速的 0 到 1 换成有快有慢的 0 到 1。 ----

/// 曲线的脾气。`Back` 会先退一点，`Elastic` 像橡皮筋，`Bounce` 像落地的球。
enum Ease { Linear, Quad, Cubic, Sine, Expo, Back, Elastic, Bounce }

/// 慢慢起步。`t` 超出 0 到 1 时按两端算。
fn ease_in(kind: Ease, t: fix) -> fix {
    let x = unit(t)
    if x == 0.0 or x == 1.0 { return x }
    match kind {
        Ease.Linear => x,
        Ease.Quad => x * x,
        Ease.Cubic => x * x * x,
        Ease.Sine => 1.0 - cos_turns(x * 0.25),
        Ease.Expo => exp2(10.0 * x - 10.0),
        Ease.Back => x * x * (2.7 * x - 1.7),
        Ease.Elastic => -exp2(10.0 * x - 10.0) * sin_turns((x * 10.0 - 10.75) / 3.0),
        Ease.Bounce => 1.0 - bounce(1.0 - x),
    }
}

/// 慢慢停下，是 `ease_in` 倒过来。界面上的东西多半该用这个。
fn ease_out(kind: Ease, t: fix) -> fix { 1.0 - ease_in(kind, 1.0 - t) }

/// 两头慢，中间快。
fn ease_in_out(kind: Ease, t: fix) -> fix {
    if t < 0.5 { ease_in(kind, t * 2.0) * 0.5 } else { 1.0 - ease_in(kind, 2.0 - t * 2.0) * 0.5 }
}

/// 球落地后的弹跳：四段抛物线，一段比一段矮。
fn bounce(t: fix) -> fix {
    let k: fix = 7.5625
    let x = t * 2.75
    if x < 1.0 { return t * t * k }
    if x < 2.0 { return (t - 0.54545454545) * (t - 0.54545454545) * k + 0.75 }
    if x < 2.5 { return (t - 0.81818181818) * (t - 0.81818181818) * k + 0.9375 }
    (t - 0.95454545455) * (t - 0.95454545455) * k + 0.984375
}

// ---- 补间：在一段时间里从一个数走到另一个数。 ----

struct Tween { from: fix, to: fix, length: fix, kind: Ease, age: fix = 0.0 }

fn tween(from: fix, to: fix, length: fix, kind: Ease) -> Tween { Tween { from: from, to: to, length: length, kind: kind } }

/// 过去 `time`，返回现在的数。到了终点就停在那里。
fn Tween.step(self: inout Tween, time: fix) -> fix {
    self.age = min(self.age + time, self.length)
    self.value()
}

fn Tween.value(self: ref Tween) -> fix {
    if self.is_done() { self.to } else { lerp(self.from, self.to, ease_out(self.kind, self.age / self.length)) }
}

fn Tween.is_done(self: ref Tween) -> bool { self.age >= self.length }

// ---- 弹簧：不知道要走多久，目标还会变的时候用它。镜头跟随、晃动的灯、被打歪的血条。 ----

/// `tempo` 是每单位时间晃几个来回，越大越急；`damping` 是阻尼，1 正好不晃过头，0.3 左右会晃几下。
struct Spring { value: fix, target: fix, speed: fix = 0.0, tempo: fix, damping: fix }

fn spring(value: fix, tempo: fix, damping: fix) -> Spring {
    Spring { value: value, target: value, tempo: tempo, damping: damping }
}

/// 过去 `time`，返回新的位置。用的是隐式的算法，步子再大也不会越晃越厉害。
fn Spring.step(self: inout Spring, time: fix) -> fix {
    let rate = self.tempo * 6.28318530718 * time
    let drag = 1.0 + 2.0 * self.damping * rate
    let stiff = rate * rate
    // 速度按每一步走多远来记，换算时不用除以很小的时间。
    let moved = (self.speed * time + stiff * (self.target - self.value)) / (drag + stiff)
    self.value += moved
    self.speed = if time > 0.0 { moved / time } else { self.speed }
    self.value
}

/// 推一把。
fn Spring.kick(self: inout Spring, speed: fix) { self.speed += speed }

/// 追着目标走，每过 `half_life` 距离减半。和帧率无关，分成几小步走和一大步走结果一样。
fn chase(x: fix, target: fix, half_life: fix, time: fix) -> fix {
    if half_life <= 0.0 { target } else { target + (x - target) * exp2(-time / half_life) }
}

// ---- 计时 ----

/// 冷却：用过之后要等 `length` 才能再用。
struct Cooldown { length: i32, left: i32 = 0 }

fn cooldown(length: i32) -> Cooldown { Cooldown { length: length } }

/// 每帧调用一次。
fn Cooldown.tick(self: inout Cooldown) { self.left = max(self.left - 1, 0) }

fn Cooldown.is_ready(self: Cooldown) -> bool { self.left == 0 }

/// 能用就用掉，返回这次有没有用成。
fn Cooldown.use_up(self: inout Cooldown) -> bool {
    if self.left > 0 { return false }
    self.left = self.length
    true
}

/// 节拍：每 `every` 次响一次。
struct Beat { every: i32, at: i32 = 0 }

fn beat(every: i32) -> Beat { Beat { every: every } }

/// 每帧调用一次，轮到的那一帧返回 `true`。
fn Beat.tick(self: inout Beat) -> bool {
    self.at += 1
    if self.at < self.every { return false }
    self.at = 0
    true
}
