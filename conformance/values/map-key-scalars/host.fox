module t : sim; use std.game.*
phase p

enum Z { zeta, alpha, mid }
registry Kind: i32
define Kind.zinc = 1
define Kind.ash = 2
struct Out {
    text: OrderedMap<Text, i32>, flag: Map<bool, i32>, small: OrderedMap<u8, i32>, wide: OrderedMap<i64, i32>
    big: OrderedMap<u64, i32>, fixed: OrderedMap<fix, i32>, tag: OrderedMap<Z, i32>, kind: OrderedMap<Id<Kind>, i32>
    real: OrderedMap<f64, i32>, seen: [bool], sum: i32
}
var out: Out = default
system s in p {
    out.text["b"] = 1; out.text[""] = 2; out.text["ab"] = 3; out.text["a"] = 4; out.text["月"] = 5; out.text["b"] = 6
    out.flag[true] = 1; out.flag[false] = 2
    out.small[200] = 1; out.small[3] = 2
    out.wide[5000000000] = 1; out.wide[-5000000000] = 2; out.wide[0] = 3
    out.big[18446744073709551615] = 1; out.big[1] = 2
    out.fixed[0.5] = 1; out.fixed[-1.25] = 2; out.fixed[0.0] = 3
    out.tag[Z.mid] = 1; out.tag[Z.zeta] = 2; out.tag[Z.alpha] = 3
    out.kind[Kind.ash] = 1; out.kind[Kind.zinc] = 2
    out.real[2.5] = 1; out.real[-2.5] = 2; out.real[0.0] = 3
    out.seen.push(out.text.has("ab")); out.seen.push(out.text.has("abc")); out.seen.push(out.small.has(3))
    out.seen.push(out.wide.has(-5000000000)); out.seen.push(out.tag.has(Z.mid)); out.seen.push(out.flag.has(false))
    out.sum += out.text.remove("ab") ?? 0
    out.sum += out.text.remove("ab") ?? 100
    out.sum += out.tag.remove(Z.zeta) ?? 0
    out.sum += out.fixed[-1.25] * 1000
    out.sum += out.text.len() + (out.wide[7]? ?? 50)
}
