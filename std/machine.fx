// 小小的状态机：用一张表写清楚“在什么状态，遇到什么事，变成什么状态”。
//
//     let door = [
//         (Door.Closed, Act.Push, Door.Open),
//         (Door.Open,   Act.Pull, Door.Closed),
//         (Door.Closed, Act.Lock, Door.Locked),
//     ]
//     state = door.after(state, Act.Push)
//
// 状态和事件用你自己的枚举。模组往表里加一行就多一条规则。
module std.machine : any
use std.list.*

/// 遇到 `event` 之后的状态。表里没有这一条就保持原样；有几条都合适时，排在前面的算数。
fn Array.after<S, E>(self: ref [(S, E, S)], state: S, event: E) -> S {
    for rule in self {
        let (from, on, to) = rule
        if from == state and on == event { return to }
    }
    state
}

/// 从 `state` 出发能走到的所有状态，包括它自己。检查有没有永远到不了的状态时用。
fn Array.reachable<S, E>(self: ref [(S, E, S)], state: S) -> [S] {
    var found = [state]
    var at = 0
    while at < found.len() {
        for rule in self {
            let (from, _, to) = rule
            if from == found[at] and not found.contains(to) { found.push(to) }
        }
        at += 1
    }
    move found
}
