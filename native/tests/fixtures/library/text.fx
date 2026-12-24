// 文本。
module text_test : any
use std.bits.*
use std.text.*

fn check(name: Text, ok: bool, failed: inout i32) {
    if not ok {
        print("不对：" + name)
        failed += 1
    }
}

fn main() {
    var failed = 0
    let s = "潮汐, tide!"
    check("长度", s.len() == 9 and "".len() == 0 and s.slice(0, 2) == "潮汐" and s.slice(4, 99) == "tide!" and s.slice(3, 1) == "", &failed)
    check("找", (s.find("tide") ?? -1) == 4 and s.find("海") == none and ("aab".find("ab") ?? -1) == 1 and (s.find("") ?? -1) == 0, &failed)
    check("头尾", s.starts_with("潮") and s.ends_with("de!") and not "a".ends_with("aa") and not s.starts_with("汐"), &failed)
    check("拆", "a,b,,c".split(",") == ["a", "b", "", "c"] and "".split(",") == [""] and ",".split(",") == ["", ""] and "潮汐".split("") == ["潮", "汐"], &failed)
    check("拆长的", "a--b---c".split("--") == ["a", "b", "-c"], &failed)
    check("连", ["a", "b", ""].join("-") == "a-b-" and "a,b,,c".split(",").join(",") == "a,b,,c", &failed)
    check("换", "aaaa".replace("aa", "b") == "bb" and "abc".replace("", "x") == "abc", &failed)
    check("修边", "  a b　\n".trim() == "a b" and "   ".trim() == "", &failed)
    check("重复", "ab".repeat(3) == "ababab" and "ab".repeat(0) == "" and "ab".repeat(-1) == "" and "abc".reversed() == "cba", &failed)
    check("大小写", "Tide-潮z".upper() == "TIDE-潮Z" and "TIDE[".lower() == "tide[", &failed)
    check("宽度", "潮a".width() == 3 and "潮a".pad_left(5) == "  潮a" and "潮a".pad_right(5) == "潮a  " and "潮a".pad_left(2) == "潮a" and "ab".center(5) == " ab  ", &failed)

    for n in [0, 7, -42, 2147483647, -2147483647 - 1] { check("读回整数 " + format(n), (format(n).to_int() ?? 1) == n, &failed) }
    for bad in ["", "-", "+", "1a", " 1", "2147483648", "-2147483649", "99999999999999999999", "1.0"] { check("不是整数 " + bad, bad.to_int() == none, &failed) }
    check("读小数", ("3.25".to_fix() ?? 0.0) == 3.25 and ("-0.5".to_fix() ?? 0.0) == -0.5 and ("+7".to_fix() ?? 0.0) == 7.0, &failed)
    check("取最近的一格", ("0.1".to_fix() ?? 0.0) == 0.1 and ("0.99999999999".to_fix() ?? 0.0) == 1.0 and ("0.123456789012345678901234".to_fix() ?? 0.0) == 0.123456789012, &failed)
    check("两头的边界", ("-2147483648".to_fix() ?? 0.0) == fix_from_bits(-9223372036854775807 - 1) and ("2147483647.5".to_fix() ?? 0.0) == 2147483647.5 and "-2147483648.5".to_fix() == none, &failed)
    for bad in ["", ".", "1.", ".5", "1.2.3", "1e3", "2147483648", "2147483647.99999999999", "-"] { check("不是小数 " + bad, bad.to_fix() == none, &failed) }
    if failed == 0 { print("全部通过") }
}
