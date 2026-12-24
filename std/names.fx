// 起名字。给几组音节就能拼出一批风格一致的名字；给一批现成的名字，还能学着起差不多的。
module std.names : any
use std.random.*
use std.text.*
use std.list.*

/// 名字的写法：开头、中间、结尾各有哪些音节，中间最多用几个。
struct NameStyle { starts: [Text], middles: [Text], ends: [Text], longest: i32 = 1 }

/// 几种现成的写法。模组往里加几个音节，整个世界的地名就都带上了它的口音。
fn elven() -> NameStyle {
    NameStyle {
        starts: "Ael Cal Ela Fin Gal Il Lor Mel Nim Sil Tha Vae".split(" "),
        middles: "a e i ia ae li ri la na the".split(" "),
        ends: "dor las lin mir nel riel ros thil wen wyn".split(" "),
        longest: 2,
    }
}
fn dwarven() -> NameStyle {
    NameStyle {
        starts: "Bal Bor Dur Gim Gor Kaz Khel Mor Thor Thra Ur".split(" "),
        middles: "a o u ak in".split(" "),
        ends: "bek dan din gar grim li nar rik rum zad".split(" "),
    }
}
fn chinese_place() -> NameStyle {
    NameStyle {
        starts: "青 白 云 寒 石 落 望 听 鹿 鹤 松 潮".split(" "),
        middles: "霞 溪 月 星 雨 叶".split(" "),
        ends: "坞 渡 镇 谷 岭 洲 台 泊 浦 村".split(" "),
    }
}

/// 照着写法起一个名字。
fn NameStyle.make(self: ref NameStyle, r: inout Rng) -> Text {
    var parts: [Text] = []
    if let start_with = self.starts.pick(&r) { parts.push(start_with) }
    for _ in 0..r.between(0, self.longest) { if let middle = self.middles.pick(&r) { parts.push(middle) } }
    if let end = self.ends.pick(&r) { parts.push(end) }
    parts.join("")
}

/// 起 `count` 个互不相同的名字。写法太少凑不够时，返回的会少一些。
fn NameStyle.many(self: ref NameStyle, r: inout Rng, count: i32) -> [Text] {
    var out: [Text] = []
    for _ in 0..count * 20 {
        if out.len() >= count { break }
        let name = self.make(&r)
        if not out.contains(name) { out.push(name) }
    }
    move out
}

// ---- 从例子里学 ----

/// 学到的规律：看见相邻的两个字母，后面可能接什么。0 表示开头之前和结尾之后。
struct Link { first: i32, second: i32, next: i32 }
struct Voice { links: [Link] }

fn link_before(a: Link, b: Link) -> bool {
    if a.first != b.first { a.first < b.first } else { a.second < b.second }
}

/// 从一批例子里学。例子越多，起的名字越像，也越不容易照抄。
fn learn(examples: [Text]) -> Voice {
    var links: [Link] = []
    for example in examples {
        var first = 0
        var second = 0
        let codes = example.codes()
        for code in codes {
            links.push(Link { first: first, second: second, next: code })
            first = second
            second = code
        }
        links.push(Link { first: first, second: second, next: 0 })
    }
    links.sort_by(link_before)
    Voice { links: move links }
}

/// 起一个最多 `longest` 个字的新名字。
fn Voice.make(self: ref Voice, r: inout Rng, longest: i32) -> Text {
    var out: [i32] = []
    var first = 0
    var second = 0
    while out.len() < longest {
        // 规律按前两个字母排好了，用二分找到能接的那一段，随便挑一个。
        let from = find_link(&self.links, Link { first: first, second: second, next: 0 })
        let to = find_link(&self.links, Link { first: first, second: second + 1, next: 0 })
        if from >= to { break }
        let next = self.links[r.between(from, to - 1)].next
        if next == 0 { break }
        out.push(next)
        first = second
        second = next
    }
    text_from_codes(out)
}

fn find_link(links: ref [Link], target: Link) -> i32 {
    var low = 0
    var high = links.len()
    while low < high {
        let middle = (low + high) / 2
        if link_before(links[middle], target) { low = middle + 1 } else { high = middle }
    }
    low
}
