// 文本。位置和长度都按字符（Unicode 码点）数：`"潮汐".len()` 是 2。
//
// `Text.codes` 和 `text_from_codes` 由运行时提供，其余都用它们写成。要反复按位置取字符时，
// 先把 `codes()` 存下来，在数组上做。
module std.text : any
use std.bits.*

/// 每个字符的编号，按先后排列。
extern fn Text.codes(self: Text) -> [i32] pure
/// `codes` 的反面。不是合法字符编号的数换成 `�`。
extern fn text_from_codes(codes: [i32]) -> Text pure

/// 有几个字符。
fn Text.len(self: Text) -> i32 { self.codes().len() }

/// 从第 `from` 个字符到第 `to` 个之前。超出两端的部分不算。
fn Text.slice(self: Text, from: i32, to: i32) -> Text {
    let codes = self.codes()
    piece(&codes, max(from, 0), min(to, codes.len()))
}

fn piece(codes: ref [i32], from: i32, to: i32) -> Text {
    var out: [i32] = []
    for i in from..to { out.push(codes[i]) }
    text_from_codes(out)
}

/// `part` 第一次出现在第几个字符；没有就是 `none`。空文本出现在开头。
fn Text.find(self: Text, part: Text) -> i32? {
    let codes = self.codes()
    let wanted = part.codes()
    find_from(&codes, &wanted, 0)
}

fn find_from(codes: ref [i32], part: ref [i32], from: i32) -> i32? {
    for at in from..codes.len() - part.len() + 1 {
        if matches_at(&codes, &part, at) { return at }
    }
    none
}

fn matches_at(codes: ref [i32], part: ref [i32], at: i32) -> bool {
    if at < 0 or at + part.len() > codes.len() { return false }
    for i in 0..part.len() { if codes[at + i] != part[i] { return false } }
    true
}

fn Text.starts_with(self: Text, part: Text) -> bool {
    let codes = self.codes()
    let head = part.codes()
    matches_at(&codes, &head, 0)
}

fn Text.ends_with(self: Text, part: Text) -> bool {
    let codes = self.codes()
    let tail = part.codes()
    matches_at(&codes, &tail, codes.len() - tail.len())
}

/// 在每个 `mark` 处断开，`mark` 本身不留：`"a,b,,c".split(",")` 有四段，第三段是空的。
/// `mark` 是空文本时，拆成一个个字符。
fn Text.split(self: Text, mark: Text) -> [Text] {
    let codes = self.codes()
    let cut = mark.codes()
    var out: [Text] = []
    if cut.len() == 0 {
        for i in 0..codes.len() { out.push(piece(&codes, i, i + 1)) }
        return move out
    }
    var from = 0
    while let at = find_from(&codes, &cut, from) {
        out.push(piece(&codes, from, at))
        from = at + cut.len()
    }
    out.push(piece(&codes, from, codes.len()))
    move out
}

/// 用 `glue` 连起来：`["a", "b"].join("-")` 是 `a-b`。
fn Array.join(self: ref [Text], glue: Text) -> Text {
    // 先收齐所有字符再一次拼成，很长的文本也不会越拼越慢。
    let between = glue.codes()
    var out: [i32] = []
    for i in 0..self.len() {
        if i > 0 { for code in between { out.push(code) } }
        let codes = self[i].codes()
        for code in codes { out.push(code) }
    }
    text_from_codes(out)
}

/// 把每一处 `old` 换成 `new`；`old` 是空文本时什么也不换。
fn Text.replace(self: Text, old: Text, new: Text) -> Text {
    if old == "" { self } else { self.split(old).join(new) }
}

fn is_blank(code: i32) -> bool { code == 32 or code >= 9 and code <= 13 or code == 160 or code == 12288 }

/// 去掉两头的空白，中间的不动。
fn Text.trim(self: Text) -> Text {
    let codes = self.codes()
    var from = 0
    var to = codes.len()
    while from < to and is_blank(codes[from]) { from += 1 }
    while to > from and is_blank(codes[to - 1]) { to -= 1 }
    piece(&codes, from, to)
}

/// 重复 `times` 遍。
fn Text.repeat(self: Text, times: i32) -> Text {
    let codes = self.codes()
    var out: [i32] = []
    for _ in 0..times { for code in codes { out.push(code) } }
    text_from_codes(out)
}

/// 倒过来。
fn Text.reversed(self: Text) -> Text {
    let codes = self.codes()
    var out: [i32] = []
    for i in 0..codes.len() { out.push(codes[codes.len() - 1 - i]) }
    text_from_codes(out)
}

/// 英文字母换成大写或小写，其他字符不变。
fn Text.upper(self: Text) -> Text { shift_letters(self, 97, -32) }
fn Text.lower(self: Text) -> Text { shift_letters(self, 65, 32) }

fn shift_letters(text: Text, first: i32, by: i32) -> Text {
    let codes = text.codes()
    var out: [i32] = []
    for code in codes { out.push(if code >= first and code < first + 26 { code + by } else { code }) }
    text_from_codes(out)
}

// ---- 对齐 ----

/// 在等宽字体里占几格：汉字、假名、全角符号和表情各占两格。
fn Text.width(self: Text) -> i32 {
    let codes = self.codes()
    var total = 0
    for code in codes { total += code_width(code) }
    total
}

fn code_width(code: i32) -> i32 {
    let wide = code >= 4352 and code <= 4447 or code >= 11904 and code <= 42191 or code >= 44032 and code <= 55203
        or code >= 63744 and code <= 64255 or code >= 65072 and code <= 65135 or code >= 65281 and code <= 65376
        or code >= 65504 and code <= 65510 or code >= 127744 and code <= 129791 or code >= 131072 and code <= 262141
    if wide { 2 } else { 1 }
}

/// 在左边补空格，补到 `width` 格宽；已经够宽的不变。数字靠右对齐用它。
fn Text.pad_left(self: Text, width: i32) -> Text { " ".repeat(width - self.width()) + self }
/// 在右边补。
fn Text.pad_right(self: Text, width: i32) -> Text { self + " ".repeat(width - self.width()) }
/// 两边都补，多出来的一格在右边。
fn Text.center(self: Text, width: i32) -> Text {
    let spare = max(width - self.width(), 0)
    " ".repeat(spare / 2) + self + " ".repeat(spare - spare / 2)
}

// ---- 数 ----

/// 读一个十进制整数，如 `"-42"`。多余的字符、空文本、超出 `i32` 的数都得 `none`。
fn Text.to_int(self: Text) -> i32? {
    let codes = self.codes()
    let signed = codes.len() > 0 and (codes[0] == 45 or codes[0] == 43)
    let first = if signed { 1 } else { 0 }
    guard let size = read_digits(&codes, first, codes.len()) else { return none }
    let value = if signed and codes[0] == 45 { -size } else { size }
    if value < -2147483648 or value > 2147483647 { none } else { i32(value) }
}

/// 读一串数字，至少一个；超过二十亿的不再往下算，结果仍然比任何 `i32` 大。
fn read_digits(codes: ref [i32], from: i32, to: i32) -> i64? {
    if from >= to { return none }
    var value: i64 = 0
    for i in from..to {
        let digit = codes[i] - 48
        if digit < 0 or digit > 9 { return none }
        value = min(value * 10 + i64(digit), 4294967296)
    }
    value
}

/// 读一个小数，如 `"3.25"`、`"-0.5"`、`"7"`，取最近的定点数。放不下或者格式不对得 `none`。
fn Text.to_fix(self: Text) -> fix? {
    let parts = self.split(".")
    if parts.len() > 2 { return none }
    let negative = self.starts_with("-")
    let codes = parts[0].codes()
    let first = if negative or self.starts_with("+") { 1 } else { 0 }
    guard let whole = read_digits(&codes, first, codes.len()) else { return none }
    if whole > 2147483648 { return none }
    var bits: i64 = 0
    if parts.len() == 2 {
        let digits = parts[1].codes()
        if read_digits(&digits, 0, digits.len()) == none { return none }
        // 十二位以后的数字小到不影响结果。
        var above: i64 = 0
        var below: i64 = 1
        for i in 0..min(digits.len(), 12) {
            above = above * 10 + i64(digits[i] - 48)
            below *= 10
        }
        bits = share_bits(above, below)
    }
    // 负数那一侧多一个能放下的整数，所以两边分开判断。
    if negative {
        if whole == 2147483648 and bits > 0 { return none }
        return fix_from_bits(-whole * 4294967296 - bits)
    }
    if whole == 2147483648 or (whole == 2147483647 and bits == 4294967296) { return none }
    fix_from_bits(whole * 4294967296 + bits)
}

/// `above / below`（不超过 1）乘以 2 的 32 次方，取最近的整数。
fn share_bits(above: i64, below: i64) -> i64 {
    var rest = above
    var bits: i64 = 0
    for _ in 0..32 {
        rest *= 2
        bits *= 2
        if rest >= below {
            rest -= below
            bits += 1
        }
    }
    if rest * 2 >= below { bits + 1 } else { bits }
}
