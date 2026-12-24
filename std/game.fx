// 只有显式引入本模块的程序使用这些约定。外部操作由标准运行器提供。
module std.game : sim

extern struct Entity
interface Component {}
interface Event {}

// 每种组件一张表。运行器把这组映射存成带安装序号的列。
var components<T: Component>: Map<Entity, T> = Map()
impl<T: Component> TypeIndex<T> for Entity {
    type Store = Map<Entity, T>
    alias store = components<T>
}

struct Phase {
    after: [Id<Phases>]
    before: [Id<Phases>]
}
registry Phases: Phase
form phase for Phases {
    after: after
    before: before
}

struct System {
    run: sim fn()
    phase: Id<Phases>
    after: [Id<Systems>]
    before: [Id<Systems>]
}
registry Systems: System
form system for Systems {
    body: run
    in: phase
    after: after
    before: before
}

// 宿主的段和游标操作。查询参数的读、写、可选和排除方式保留在游标上。
extern fn spawn() -> Entity
extern fn destroy(entity: Entity)
extern fn emit<T: Event>(value: T)
extern fn events<T: Event>() -> [T]
extern fn inputs<T>() -> [T]
extern fn query1<A: Component>()
extern fn query2<A: Component, B: Component>()
extern fn query3<A: Component, B: Component, C: Component>()
extern fn query4<A: Component, B: Component, C: Component, D: Component>()
extern fn pairs()

