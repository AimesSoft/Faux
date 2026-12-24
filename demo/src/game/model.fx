module tidegarden.model : sim
use std.game.*
use tidegarden.data.*

const side: i16 = 32
const cell_count: u32 = 1024

struct Cell { x: i16, y: i16 }
struct Position { x: fix, y: fix }
struct Flow { dx: fix, dy: fix }

struct Reef { kind: Id<Reefs>, cell: Cell, durability: i32 }
impl Component for Reef {}
struct Store { stock: Map<Id<Nutrients>, i32>, wanted: Id<Nutrients>? }
impl Component for Store {}
struct Deflector { flow: Flow }
impl Component for Deflector {}
struct Mote { kind: Id<Nutrients>, at: Position }
impl Component for Mote {}
struct Ray { at: Position, mood: Mood, fed: i32, nest: Cell }
impl Component for Ray {}

enum Mood { Idle, Feed(Entity), Flee, Home }

struct TideState { phase: fix, cycle: i32 }
var tide: TideState = default
struct FlowFieldState { flows: [Flow; 1024] }
var flow_field: FlowFieldState = default
struct StormState { level: i32, remaining: i32, count: i32 }
var storm: StormState = default
struct EconomyState { nutrients: i32, score: i64 }
var economy: EconomyState = default
struct RngState { state: Wrap<u64> }
var rng: RngState = default

phase input
phase environment after input
phase production after environment
phase hazards after production
phase settle after hazards

fn distance(a: Cell, b: Cell) -> i32 pure {
    abs(i32(a.x) - i32(b.x)) + abs(i32(a.y) - i32(b.y))
}

fn cell_of(p: Position) -> Cell {
    Cell { x: i16(floor(p.x)), y: i16(floor(p.y)) }
}

fn center_of(c: Cell) -> Position {
    Position { x: fix(c.x) + 0.5, y: fix(c.y) + 0.5 }
}

fn in_bounds(c: Cell) -> bool {
    c.x >= 0 and c.x < side and c.y >= 0 and c.y < side
}

fn index_of(c: Cell) -> u32 {
    u32(c.y) * u32(side) + u32(c.x)
}

/// 取 [0, limit) 内的一个数。随机状态是世界的一部分，所以重放时结果相同。
fn roll(limit: u32) -> u32 {
    alias state = rng.state
    state = state * 6364136223846793005 + 1442695040888963407
    u32((state >> 33).value % u64(limit))
}

fn deposit(stock: inout Map<Id<Nutrients>, i32>, kind: Id<Nutrients>, amount: i32) {
    stock[kind] = (stock[kind]? ?? 0) + amount
}

/// 取出成功返回 true；不够则不动。
fn withdraw(stock: inout Map<Id<Nutrients>, i32>, kind: Id<Nutrients>, amount: i32) -> bool {
    guard let have = stock[kind]?, have >= amount else { return false }
    stock[kind] = have - amount
    true
}
