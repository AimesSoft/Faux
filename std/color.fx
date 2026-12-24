// 颜色。`Rgb` 的三个分量都是 0 到 1 的定点数，所以同样的算法在模拟里也能用，结果处处相同。
module std.color : any
use std.math.*
use std.text.*
use std.bits.*

struct Rgb { r: fix, g: fix, b: fix }

fn rgb(r: fix, g: fix, b: fix) -> Rgb { Rgb { r: r, g: g, b: b } }

/// 读 `"#ff8800"` 或 `"ff8800"`；写得不对就是 `none`。
fn hex(text: Text) -> Rgb? {
    let codes = text.lower().replace("#", "").codes()
    if codes.len() != 6 { return none }
    var parts: [i32] = []
    for code in codes {
        if code >= 48 and code <= 57 { parts.push(code - 48) }
        else if code >= 97 and code <= 102 { parts.push(code - 87) }
        else { return none }
    }
    rgb(fix(parts[0] * 16 + parts[1]) / 255.0, fix(parts[2] * 16 + parts[3]) / 255.0, fix(parts[4] * 16 + parts[5]) / 255.0)
}

/// 分量换成 0 到 255。
fn byte_of(part: fix) -> i32 { cell_of(unit(part) * 255.0 + 0.5) }

/// 写成 `"#ff8800"`。
fn Rgb.to_hex(self: Rgb) -> Text { "#" + hex_byte(byte_of(self.r)) + hex_byte(byte_of(self.g)) + hex_byte(byte_of(self.b)) }

fn hex_byte(n: i32) -> Text { text_from_codes([hex_digit(n / 16), hex_digit(n % 16)]) }
fn hex_digit(n: i32) -> i32 { if n < 10 { 48 + n } else { 87 + n } }

/// 压成一个 `0xRRGGBB` 的整数。
fn Rgb.pack(self: Rgb) -> i32 { (byte_of(self.r) * 256 + byte_of(self.g)) * 256 + byte_of(self.b) }

/// 色相、鲜艳程度、明亮程度。色相以圈为单位：0 红，1/3 绿，2/3 蓝，再转回红。
struct Hsv { h: fix, s: fix, v: fix }

fn hsv(h: fix, s: fix, v: fix) -> Rgb {
    let around = fract(h) * 6.0
    rgb(hue_part(around, 0.0, s, v), hue_part(around, 4.0, s, v), hue_part(around, 2.0, s, v))
}

fn hue_part(around: fix, shift: fix, s: fix, v: fix) -> fix {
    v - v * s * unit(2.0 - abs((around + shift) % 6.0 - 3.0))
}

fn Rgb.to_hsv(self: Rgb) -> Hsv {
    let top = max(max(self.r, self.g), self.b)
    let span = top - min(min(self.r, self.g), self.b)
    if span == 0.0 { return Hsv { h: 0.0, s: 0.0, v: top } }
    let around = if top == self.r { (self.g - self.b) / span }
        else if top == self.g { (self.b - self.r) / span + 2.0 }
        else { (self.r - self.g) / span + 4.0 }
    Hsv { h: fract(around / 6.0), s: span / top, v: top }
}

/// 混合：`t` 是 `other` 占的比例。
fn Rgb.mix(self: Rgb, other: Rgb, t: fix) -> Rgb {
    rgb(lerp(self.r, other.r, t), lerp(self.g, other.g, t), lerp(self.b, other.b, t))
}

/// 相乘：染色、打光。
fn Rgb.tint(self: Rgb, other: Rgb) -> Rgb { rgb(self.r * other.r, self.g * other.g, self.b * other.b) }

/// 人眼觉得有多亮，绿的比蓝的亮得多。挑黑字还是白字时用。
fn Rgb.brightness(self: Rgb) -> fix { self.r * 0.2126 + self.g * 0.7152 + self.b * 0.0722 }

/// 沿着几种颜色走，`t` 从 0 到 1：地形的海蓝、沙黄、草绿、雪白就是一条，写作 `[blue, sand, green, white].gradient(height)`。
fn Array.gradient(self: ref [Rgb], t: fix) -> Rgb {
    if self.len() == 0 { return rgb(0.0, 0.0, 0.0) }
    let at = unit(t) * fix(self.len() - 1)
    let low = cell_of(at)
    self[low].mix(self[min(low + 1, self.len() - 1)], fract(at))
}

/// 第 `i` 种颜色，要多少种就有多少种，相邻的差得很开。给玩家、阵营和图表的线条上色。
fn distinct(i: i32) -> Rgb { hsv(fract(fix(i) * 0.61803398875), 0.65, 0.95) }
