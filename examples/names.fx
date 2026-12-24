// 起一批名字：几种现成的写法，再从一小串例子里学一种新的。
//
//     fauxc run examples/names.fx --call names.main --frames 0
module names : any
use std.canvas.*
use std.names.*
use std.random.*
use std.text.*

fn main() {
    var r = rng(11)
    let elves = elven().many(&r, 6)
    let dwarves = dwarven().many(&r, 6)
    let places = chinese_place().many(&r, 6)

    let examples = "amber coral cobalt marble onyx opal pearl topaz garnet jasper basalt granite obsidian".split(" ")
    let voice = learn(examples)
    var stones: [Text] = []
    while stones.len() < 6 {
        let word = voice.make(&r, 9)
        if word.len() > 4 and not examples.contains(word) and not stones.contains(word) { stones.push(word) }
    }

    var rows = [["精灵", "矮人", "地名", "学来的石头"]]
    for i in 0..6 { rows.push([elves[i], dwarves[i], places[i], stones[i]]) }
    let lines = table(&rows)
    for text in lines { print(text) }
}
