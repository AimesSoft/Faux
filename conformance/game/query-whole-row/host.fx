module query_row : sim
phase p
component Item { n: i32 }
resource result { n: i32 }
system sample in p {
    let item = spawn(Item { n: 7 })
    for row in query(Item) {
        let (_, value) = row
        world.result.n = value.n
    }
}
