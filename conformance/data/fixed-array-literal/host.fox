module t : sim; use std.game.*
phase p
enum Kind { plain, big(i32) }
struct Cell { name: Text, kind: Kind }
struct Board { rows: [[i32; 2]; 2] = [[1, 2], [3, 4]], weights: [fix; 2] }
var board: Board = Board { weights: [0.5, 1.5] }
struct OutState { n: i32, w: fix, text: Text, some: i32 }; var out: OutState = default
fn pair(a: i32) -> [i32; 2] { [a, a * 10] }
fn total(xs: [i32; 2]) -> i32 { xs[0] + xs[1] }
system s in p {
    let seven = 7
    board.rows[1] = pair(seven)
    var cells: [Cell; 2] = [Cell { name: "a", kind: Kind.plain }, Cell { name: "b", kind: Kind.big(seven) }]
    cells[0].name = "c"
    for cell in cells {
        out.text = out.text + cell.name
        match cell.kind { Kind.big(n) => { out.n += n }, _ => {} }
    }
    let maybe: [i32?; 3] = [none, 4, none]
    out.some = maybe[1] ?? 0
    out.w = board.weights[1]
    out.n += total(board.rows[1]) + total([board.rows[0][1], 100])
}
