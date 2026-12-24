module tidegarden.rays : sim
use std.game.*
use tidegarden.data.*
use tidegarden.model.*

const hungry: i32 = 30

fn nearest_mote(from: Position, range: i32) -> Entity? {
    var nearest: Entity? = none
    var best = range + 1
    for (id, mote) in query1::<Mote>() {
        let dist = distance(cell_of(mote.at), cell_of(from))
        if dist < best {
            best = dist
            nearest = id
        }
    }
    nearest
}

fn choose_mood(id: Entity) -> Mood {
    guard let ray = id[Ray]? else { return Mood.Idle }
    if storm.level > 0 { return Mood.Flee }
    if ray.fed < hungry, let target = nearest_mote(ray.at, 6) { return Mood.Feed(target) }
    if distance(cell_of(ray.at), ray.nest) > 12 { return Mood.Home }
    Mood.Idle
}

/// 朝目标走一步，步长不超过 step。
fn approach(ray: inout Ray, target: Position, step: fix) {
    ray.at.x += clamp(target.x - ray.at.x, -step, step)
    ray.at.y += clamp(target.y - ray.at.y, -step, step)
}

fn wander(ray: inout Ray) {
    let to = Position {
        x: ray.at.x + fix(roll(5)) - 2.0
        y: ray.at.y + fix(roll(5)) - 2.0
    }
    approach(&ray, to, 0.2)
}

/// 追到了就吃掉。目标可能已经被别的游鳐或滤礁拿走。
fn chase(ray: inout Ray, target: Entity) {
    guard let mote = target[Mote]? else { return }
    approach(&ray, mote.at, 0.4)
    if distance(cell_of(ray.at), cell_of(mote.at)) == 0 {
        destroy(target)
        ray.fed += 10
    }
}

/// 按当前的心境行动一步。
fn act(ray: inout Ray) {
    match ray.mood {
        Mood.Idle => wander(&ray)
        Mood.Feed(target) => chase(&ray, target)
        Mood.Flee => approach(&ray, center_of(ray.nest), 0.6)
        Mood.Home => approach(&ray, center_of(ray.nest), 0.3)
    }
}

task swim(id: Entity) {
    loop {
        guard alias ray = id[Ray]? else { return }
        ray.fed = max(0, ray.fed - 1)
        ray.mood = choose_mood(id)
        act(&ray)
        yield
    }
}

fn release_ray(nest: Cell) -> Entity {
    let id = spawn(Ray { at: center_of(nest), mood: Mood.Idle, fed: 50, nest: nest })
    start swim(id)
    id
}
