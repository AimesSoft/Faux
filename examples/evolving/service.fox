module service : sim

struct Connection { accepted: i32, total: i32 }
var connection: Connection = default

fn decode(message: Text) -> i32 {
    match message { "one" => 1, _ => 0 }
}

fn receive(message: Text) -> i32 {
    connection.accepted += 1
    connection.total += decode(message)
    connection.total
}
