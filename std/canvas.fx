// 用文字画画：画布、表格、小图。调试、日志和终端里的小游戏都用得上。
module std.canvas : any
use std.grid.*
use std.list.*
use std.math.*
use std.text.*
use std.vec.*

/// 画布上每格一个字符，出界的笔画直接不算。
struct Canvas { area: Area, cells: [i32] }

fn canvas(w: i32, h: i32) -> Canvas {
    let area = Area { w: w, h: h }
    Canvas { area: area, cells: filled(area.count(), 32) }
}

/// 笔画用的字符，取文本的第一个。
fn ink(mark: Text) -> i32 { if let code = mark.codes().first() { code } else { 32 } }

fn Canvas.dot(self: inout Canvas, x: i32, y: i32, mark: Text) { self.stamp(x, y, ink(mark)) }

fn Canvas.stamp(self: inout Canvas, x: i32, y: i32, code: i32) {
    if self.area.has(x, y) { self.cells[self.area.index(x, y)] = code }
}

/// 从 `(x, y)` 往右写字。
fn Canvas.write(self: inout Canvas, x: i32, y: i32, text: Text) {
    let codes = text.codes()
    for i in 0..codes.len() { self.stamp(x + i, y, codes[i]) }
}

fn Canvas.line(self: inout Canvas, from: Int2, to: Int2, mark: Text) {
    let code = ink(mark)
    let cells = line(from, to)
    for at in cells { self.stamp(at.x, at.y, code) }
}

/// 涂满一块，左上角在 `(x, y)`。
fn Canvas.fill(self: inout Canvas, x: i32, y: i32, w: i32, h: i32, mark: Text) {
    let code = ink(mark)
    for j in max(y, 0)..min(y + h, self.area.h) {
        for i in max(x, 0)..min(x + w, self.area.w) { self.stamp(i, j, code) }
    }
}

/// 画一个框。
fn Canvas.frame(self: inout Canvas, x: i32, y: i32, w: i32, h: i32) {
    let right = x + w - 1
    let bottom = y + h - 1
    self.line(int2(x, y), int2(right, y), "─")
    self.line(int2(x, bottom), int2(right, bottom), "─")
    self.line(int2(x, y), int2(x, bottom), "│")
    self.line(int2(right, y), int2(right, bottom), "│")
    self.dot(x, y, "┌")
    self.dot(right, y, "┐")
    self.dot(x, bottom, "└")
    self.dot(right, bottom, "┘")
}

/// 画一个圆圈。终端里的字又高又窄，`squash` 传 `true` 时横向拉宽一倍，看起来才是圆的。
fn Canvas.circle(self: inout Canvas, center: Int2, radius: fix, squash: bool, mark: Text) {
    let code = ink(mark)
    let steps = max(cell_of(radius * 13.0), 8)
    let wide: fix = if squash { 2.0 } else { 1.0 }
    for i in 0..steps {
        let turn = fix(i) / fix(steps)
        let x = center.x + cell_of(round(cos_turns(turn) * radius * wide))
        self.stamp(x, center.y + cell_of(round(sin_turns(turn) * radius)), code)
    }
}

/// 一行一条文本，行尾的空格去掉。
fn Canvas.lines(self: ref Canvas) -> [Text] {
    var out: [Text] = []
    for y in 0..self.area.h {
        var width = self.area.w
        while width > 0 and self.cells[self.area.index(width - 1, y)] == 32 { width -= 1 }
        let start_at = self.area.index(0, y)
        out.push(text_from_codes(self.cells.slice(start_at, start_at + width)))
    }
    move out
}

fn Canvas.show(self: ref Canvas) {
    let lines = self.lines()
    for text in lines { print(text) }
}

/// 从浅到深的一格，`t` 从 0 到 1。画高度图和热力图。
fn shade(t: fix) -> Text { one_of(" .:-=+*#%@", t) }

/// `marks` 里的一个字符，`t` 从 0 到 1 依次对应从头到尾。地形可以用 `one_of("~~.,\"^A", height)`。
fn one_of(marks: Text, t: fix) -> Text {
    let codes = marks.codes()
    if codes.len() == 0 { return "" }
    text_from_codes([codes[min(cell_of(unit(t) * fix(codes.len())), codes.len() - 1)]])
}

/// 一行小小的折线图：`▁▂▅█▃`。最小的数最矮，最大的数最高。
fn sparkline(xs: ref [fix]) -> Text {
    if xs.len() == 0 { return "" }
    let low = xs.fold(xs[0], fn(a: fix, b: fix) { min(a, b) })
    let high = xs.fold(xs[0], fn(a: fix, b: fix) { max(a, b) })
    var out: [Text] = []
    for x in xs { out.push(one_of("▁▂▃▄▅▆▇█", unlerp(low, high, x))) }
    out.join("")
}

/// 进度条：`bar(0.4, 10)` 是 `████░░░░░░`。
fn bar(share: fix, width: i32) -> Text {
    let full = cell_of(round(unit(share) * fix(width)))
    "█".repeat(full) + "░".repeat(width - full)
}

/// 对齐的表格，第一行是表头。中文和英文混排也对得齐。
fn table(rows: ref [[Text]]) -> [Text] {
    var widths: [i32] = []
    for row in rows {
        for i in 0..row.len() {
            if i == widths.len() { widths.push(0) }
            widths[i] = max(widths[i], row[i].width())
        }
    }
    var out: [Text] = []
    for row in rows {
        var cells: [Text] = []
        for i in 0..row.len() { cells.push(row[i].pad_right(widths[i])) }
        out.push(cells.join(" │ "))
        if out.len() == 1 { out.push(widths.map(fn(width: i32) { "─".repeat(width) }).join("─┼─")) }
    }
    move out
}
