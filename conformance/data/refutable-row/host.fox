module t : sim
stage seed
stage final after seed
enum Entry { Empty, Value(i32) }
registry Items: Entry
define Items.empty = Entry.Empty
generate fill in seed { define Items["full"] = Entry.Value(7) }
generate total in final {
    var sum = 0
    for (_, Entry.Value(n)) in Items { sum += n }
    define Items["total"] = Entry.Value(sum)
}
