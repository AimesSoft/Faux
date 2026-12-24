// 文本和码点。
module codes : any
use std.text.*

fn main() {
    let word = "héllo, 潮😀"
    let codes = word.codes()
    let expected = [104, 233, 108, 108, 111, 44, 32, 28526, 128512]
    let round = text_from_codes(codes) == word
    var odd = [-1, 55295, 55296, 57343, 57344, 1114111, 1114112, 2147483647, 0]
    let fixed = text_from_codes(odd).codes()
    let replaced = [65533, 55295, 65533, 65533, 57344, 1114111, 65533, 65533, 0]
    let empty = "".codes().len() == 0 and text_from_codes([]) == ""
    if codes == expected and round and fixed == replaced and empty { print("全部通过") }
}
