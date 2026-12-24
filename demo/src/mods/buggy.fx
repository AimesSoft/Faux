// 有缺陷的模组（故意的）。它只数没在逃的游鳐；风暴一来所有游鳐都在逃，下面的除法就除以零。
// 用来演示：整帧回滚、停机、故障记录、原样重试仍然失败、卸掉之后重开。
module buggy : sim
use std.game.*
use tidegarden.model.*

struct StatsState { motes_per_ray: i32 }
var stats: StatsState = default

system count_up in settle {
    var calm = 0
    for (_, ray) in query1::<Ray>() {
        if ray.mood != Mood.Flee { calm += 1 }
    }
    var motes = 0
    for _ in query1::<Mote>() { motes += 1 }

    stats.motes_per_ray = motes / calm
}
