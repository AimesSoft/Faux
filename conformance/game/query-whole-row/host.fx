module query_row : sim; use std.game.*
phase p
struct Item { n: i32 }; impl Component for Item {}
struct ResultState { n: i32 }; var result: ResultState = default
system sample in p {
    let item = spawn(Item { n: 7 })
    for row in query1::<Item>() {
        let (_, value) = row
        result.n = value.n
    }
}
