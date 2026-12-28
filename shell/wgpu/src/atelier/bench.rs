//! Deterministic rehearsal of a script against an isolated copy. All the
//! inputs here are in-game events. No frame, console or window input is sent.
use super::*;
use serde_json::{Value, json};

fn num(v: &Value, key: &str) -> Result<i32, String> {
    v.get(key)
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| format!("缺少整数 {key}"))
}
fn location(v: &Value) -> Result<[i32; 3], String> {
    let mut point = [0; 3];
    for (i, coord) in point.iter_mut().enumerate() {
        *coord = v["at"][i]
            .as_i64()
            .and_then(|x| i32::try_from(x).ok())
            .ok_or("位置用 at:[x,y,z] 表示")?;
    }
    index(point[0], point[1], point[2]).ok_or("位置在岛外")?;
    Ok(point)
}
// 已明确的机关坐标首先参与通用试点。没有摆件的地块也可能是按钮。
// 只复用检查中真实存在的触点。先挖洞、放物再点击的检查由 test 自己执行。
pub(super) fn designated_switch(
    b: &Board,
    spec: &Value,
) -> Option<(usize, Option<i32>, Option<i32>)> {
    let e = if spec["toggle"].is_object() {
        &spec["toggle"]
    } else {
        let e = spec["checks"]
            .as_array()?
            .iter()
            .find(|e| e["event"] != "look")?;
        if e["event"] != "tap" {
            return None;
        }
        e
    };
    if let Ok(id) = num(e, "actor") {
        let &(pos, _) = b.players.get(&id)?;
        return Some((pos as usize / 32, Some(id), Some(pos % 32 - 8)));
    }
    // A surface lever follows the terrain. Resolve its current height just as
    // the pointer does, unless a specific floor was requested.
    if spec["toggle"].is_object()
        && let Some(pair) = e["at"].as_array().filter(|v| v.len() == 2)
    {
        let x = i32::try_from(pair[0].as_i64()?).ok()?;
        let z = i32::try_from(pair[1].as_i64()?).ok()?;
        let k = at(x, z)?;
        let y = if b.items[k] >= 1024 {
            b.items[k] / 1024 - 9
        } else {
            b.top(k)
        };
        if y >= -8 || b.items[k] > 0 {
            return Some((k, None, Some(y.max(-8))));
        }
        return None;
    }
    let [x, y, z] = location(e).ok()?;
    let k = at(x, z)?;
    let pos = index(x, y, z)?;
    let object = b.items[k];
    if b.matter[pos] == 0
        && !b.fixtures.contains_key(&pos)
        && b.top(k) != y
        && (object < 1024 || object / 1024 - 9 != y)
    {
        return None;
    }
    Some((k, None, Some(y)))
}

pub(super) fn switch_error(b: &Board, spec: &Value) -> String {
    let requested = &spec["toggle"]["at"];
    let mut reason = format!(
        "指定的开关 {} 没有可点的方块、摆件或角色。",
        requested.to_string().chars().take(55).collect::<String>()
    );
    if let Ok([x, y, z]) = location(&spec["toggle"]) {
        let height = b.read(1, x, 0, z);
        let picture = b.read(2, x, 0, z);
        let floor = b.read(61, x, 0, z);
        reason.push_str(&format!("开关下方 top({x},{z})={height}，指定 y={y}。"));
        if picture > 0 {
            reason.push_str(&format!("摆件 {picture} 的脚下是 y={floor}。"));
        }
    }
    let pins = b
        .labels
        .keys()
        .filter(|&&k| k < AREA)
        .take(6)
        .map(|k| {
            let (x, _, z) = coords(*k * 32);
            format!("[{x},{z}]")
        })
        .collect::<Vec<_>>();
    if !pins.is_empty() {
        reason.push_str(&format!("地表铭牌在 {}。", pins.join("、")))
    }
    reason.push_str("地表拉杆用 toggle.at=[x,z] 自动取实际高度。若地基没铺好，先用 level_site 铺平到指定高度再造。");
    reason
}
/// 检查一个地形机关来回两次的物理结果。两次操作使用同一份独立状态，
/// 只比较这两步影响的材料，不回滚计分、声音或其他独立副作用。
pub(super) fn toggle(
    job: &Job,
    first: &Work,
    spec: &Value,
    request: &str,
) -> Result<usize, String> {
    let toggle = &spec["toggle"];
    let explicit = !toggle.is_null() && toggle != false;
    let wants_return = request.contains("再点")
        && ["放回", "放下", "还原", "恢复", "复原", "原样"]
            .iter()
            .any(|word| request.contains(word));
    if !explicit && (!wants_return || !first.effects.iter().any(|e| e.k == "cell")) {
        return Ok(0);
    }
    if explicit && !toggle.is_object() {
        return Err("地形开关请用 toggle:{at:[x,y,z],block:[被控制方块的x,y,z]}。".into());
    }
    let mut second = job.clone();
    for op in &first.effects {
        second.world.apply(op)
    }
    let changed = second
        .world
        .matter
        .iter()
        .zip(&job.world.matter)
        .filter(|(a, b)| a != b)
        .count();
    if changed == 0 {
        if explicit {
            return Err("第一次点开关后没有方块改变。请确认触点坐标和 action() 的条件。".into());
        }
        return Ok(0);
    }
    if let Some(p) = toggle.get("block") {
        let [x, y, z] = location(&json!({"at":p}))?;
        let target = index(x, y, z).unwrap();
        if second.world.matter[target] == job.world.matter[target] {
            let actual = job
                .world
                .matter
                .iter()
                .zip(&second.world.matter)
                .enumerate()
                .filter(|(_, (old, new))| old != new)
                .take(9)
                .map(|(p, (old, new))| {
                    let (a, b, c) = coords(p);
                    format!("[{a},{b},{c}] {old}→{new}")
                })
                .collect::<Vec<_>>();
            return Err(format!(
                "开关有反应，但第一次点完 ({x},{y},{z}) 的材料没有改变。改变的格子包括 {}。pivot_panel 的转轴那一排不动，请用 toggle.block 核对正在移动的一格。",
                actual.join("、")
            ));
        }
    }
    second.state = first.state.clone();
    second.world.seed = first.seed;
    #[cfg(test)]
    let next = evaluate(second.clone());
    #[cfg(not(test))]
    let next = run(second.clone());
    let next=next.map_err(|e| format!("第二次点开关时：{e}。verify_action 每次点击都会执行，不能要求每次都在第一种状态。请按实际开关位置分别验收开、关，或直接用 toggle 自动对照。"))?;
    for op in &next.effects {
        second.world.apply(op)
    }
    let mut wrong = 0;
    let mut repairs = Vec::new();
    for (pos, (old, new)) in job
        .world
        .matter
        .iter()
        .zip(&second.world.matter)
        .enumerate()
    {
        if old != new {
            wrong += 1;
            if repairs.len() < 12 {
                let (x, y, z) = coords(pos);
                repairs.push(format!("({x},{y},{z}) {new}→{old}"));
            }
        }
    }
    if wrong > 0 {
        return Err(format!(
            "机关第二次点击后有 {wrong} 格没有还原。位置及当前→应有的材料：{}。初态和放回时的材料必须完全相同。请在 build 里提前留出机关的活动空间，或者取样保存这片区域的原材料再完整放回，注意不能把墙都清成空气。两种状态的验收也要相符。",
            repairs.join("，")
        ));
    }
    Ok(changed)
}

/// Walk on the specified ground, one tile at a time. We test the final,
/// merged volume including any later hand edits, without spawning an avatar.
/// Orthogonal waypoints can turn corners. A single step can rise or drop one.
pub(super) fn passage(board: &Board, spec: &Value, request: &str) -> Result<usize, String> {
    let plan = &spec["walk"];
    if plan.is_null() {
        if [
            "能走通",
            "可以走通",
            "能走过去",
            "能通过的拱门",
            "穿过城门",
            "能穿过去",
        ]
        .iter()
        .any(|w| request.contains(w))
            && [
                "拱门", "大门", "门洞", "入口", "城门", "通道", "走廊", "隧道", "地道", "桥面",
            ]
            .iter()
            .any(|w| request.contains(w))
        {
            return Err("要确保能走通，请在 make 顶层加 walk 验通路。例 \"walk\":{\"path\":[[0,1,6],[0,1,0]],\"height\":3}。请按实际位置填两端的地板坐标，跨过整面墙，从门外到门内。".into());
        }
        return Ok(0);
    }
    let list = plan["path"]
        .as_array()
        .filter(|v| (2..=16).contains(&v.len()))
        .ok_or("walk.path 需要 2 到 16 个地板坐标 [x,y,z]，填写从路口到目的地的转角。")?;
    let height = if plan.get("height").is_some() {
        num(plan, "height")?
    } else {
        2
    };
    if !(1..=12).contains(&height) {
        return Err("walk.height 净高应在 1 到 12 格之间。".into());
    }
    let mut path: Vec<[i32; 3]> = Vec::new();
    for p in list {
        let end = location(&json!({"at":p})).map_err(|s| format!("walk.path {s}"))?;
        if let Some(&[x, y, z]) = path.last() {
            let dx = end[0] - x;
            let dy = end[1] - y;
            let dz = end[2] - z;
            let steps = dx.abs() + dz.abs();
            if steps == 0 || dx != 0 && dz != 0 || dy.abs() > 1 || dy != 0 && steps > 1 {
                return Err("walk.path 的每段必须沿 x 或 z 轴直走。转弯请提供拐点，楼梯每个台阶走一格，升降最多一格。".into());
            }
            for i in 1..steps {
                path.push([x + i * dx.signum(), y, z + i * dz.signum()])
            }
        }
        path.push(end);
    }
    for (i, &[x, y, z]) in path.iter().enumerate() {
        let floor = board.read(0, x, y, z);
        if matches!(floor, 0 | 25 | 26) {
            return Err(format!(
                "试走到 ({x},{y},{z}) 没有实心地板，实测材料 {floor}。请先铺路，地板上方要留 {height} 格净空。"
            ));
        }
        if y + height > 23 {
            return Err(format!("({x},{y},{z}) 上方没有 {height} 格可用空间。"));
        }
        for h in y + 1..=y + height {
            let m = board.read(0, x, h, z);
            if m != 0 {
                let across = path[if i > 0 { i - 1 } else { 1 }][0] != x;
                let fix = if request.contains("拱门") {
                    format!("arch_cut({x},{y},{z},1,{height},{across})")
                } else {
                    format!("fill({x},{},{z},{x},{},{z},0)", y + 1, y + height)
                };
                return Err(format!(
                    "通路被挡。地板 ({x},{y},{z}) 上方 block({x},{h},{z})={m}。真实墙面经过 x={x}、z={z}，请在 build() 的最后、所有墙造好后加一行 {fix}，清出 {height} 格净空，不要把门凿在相邻格。务必保留原路径继续试走。"
                ));
            }
        }
    }
    Ok(path.len())
}

fn outcome(job: &Job, score: Option<i32>, e: &Value) -> Result<Value, String> {
    let b = &job.world;
    let check = &e["expect"];
    if !check.is_null() && !check.is_object() {
        return Err("expect 应该包含要检查的属性".into());
    }
    let actors = b
        .players
        .iter()
        .take(12)
        .map(|(&k, &(p, pic))| {
            let (x, y, z) = coords(p as usize);
            [k, x, y, z, b.local(pic % 1024)]
        })
        .collect::<Vec<_>>();
    let mut got =
        json!({"actors":actors,"score":score,"sky":b.sky[1],"hour":b.sky[0],"ticks":b.tick});
    if check.get("actor").is_some() {
        let k = num(check, "actor")?;
        if !(0..32).contains(&k) {
            return Err("检查的 actor 编号超出范围".into());
        }
        got["actor"] = json!(k);
        got["picture"] = json!(b.read(32, k, 0, 0));
        got["present"] = json!(b.players.contains_key(&k));
        if let Some(&(p, _)) = b.players.get(&k) {
            let (x, y, z) = coords(p as usize);
            got["at"] = json!([x, y, z]);
            got["xz"] = json!([x, z]);
            if let Some([cx, _, cz]) = b.hand {
                got["follows"] = json!(x == cx && z == cz);
                got["above"] = json!(y > b.top(at(cx, cz).unwrap()));
            }
        }
    } else if check.get("at").is_some() || e.get("at").is_some() {
        let [x, y, z] = location(if check.get("at").is_some() { check } else { e })?;
        got["at"] = json!([x, y, z]);
        got["top"] = json!(b.read(1, x, 0, z));
        got["block"] = json!(b.read(0, x, y, z));
        got["prop"] = json!(b.read(2, x, 0, z));
        let light = b.read(21, x, 0, z);
        got["lamp"] = json!(light);
        got["fixture"] = json!(b.read(72, x, y, z));
        got["beam"] = json!(b.read(73, x, y, z));
        got["ownFixture"] = json!(b.read(74, x, y, z) != 0);
        got["ownBeam"] = json!(b.read(75, x, y, z) != 0);
        got["lit"] = json!(light % 16 > 0);
        got["lampHue"] = if light % 16 > 0 {
            json!(light / 16)
        } else {
            Value::Null
        };
        got["ownProp"] = json!(b.read(70, x, 0, z) > 0);
        got["ownLight"] = json!(b.read(71, x, 0, z) > 0);
    }
    if let Some(map) = check.as_object() {
        if map.contains_key("at")
            && !map.contains_key("actor")
            && ![
                "top",
                "block",
                "prop",
                "lamp",
                "lampHue",
                "lit",
                "ownProp",
                "ownLight",
                "fixture",
                "beam",
                "ownFixture",
                "ownBeam",
            ]
            .iter()
            .any(|k| map.contains_key(*k))
        {
            return Err("核对位置需要给出 actor 编号，核对跟随请用 actor 和 follows:true。".into());
        }
        for (key, expected) in map {
            let actual = got
                .get(key)
                .ok_or_else(|| format!("未能检查 {key}，请指定 actor 或 at"))?;
            if actual != expected {
                let extra = if key == "at" && e["event"] == "cursor" {
                    "如果会长只要求跟随没有规定高度，请检查 actor 和 follows:true，不要硬编码 y，悬空可另检查 above:true。"
                } else {
                    ""
                };
                return Err(format!(
                    "{key} 的实测值为 {actual}，预期为 {expected}。{extra}"
                ));
            }
        }
    }
    Ok(got)
}
fn input(job: &mut Job, e: &Value, work: &Work) -> Result<&'static str, String> {
    let kind = e["event"].as_str().unwrap_or("look");
    job.world.tapped = None;
    job.world.touch_y = None;
    job.world.touch = None;
    job.world.edits.clear();
    job.world.brush.clear();
    job.world.pad = 0;
    let (mode, title) = match kind {
        "look" => (0, "查看初始状态"),
        "pad" => {
            if !work.has_pad {
                return Err("需要 fn on_pad() 接收方向键。".into());
            }
            job.world.pad = num(e, "value")?;
            let caption = match job.world.pad {
                1 => "按左",
                2 => "按上",
                3 => "按右",
                4 => "按下",
                5 => "按空格",
                _ => return Err("pad 的 value 是 1 左、2 上、3 右、4 下、5 空格。".into()),
            };
            (5, caption)
        }
        "tap" => {
            if !work.has_touch {
                return Err("没有 action，无法点击".into());
            }
            let point = if e.get("actor").is_some() {
                let k = num(e, "actor")?;
                proof::valid_size(&job.world, k)?;
                let (x, _, z) = coords(job.world.players[&k].0 as usize);
                job.world.tapped = Some(k);
                [x, z]
            } else {
                let [x, y, z] = location(e)?;
                job.world.touch_y = Some(y);
                [x, z]
            };
            job.world.touch = Some(point);
            (2, "点击作品")
        }
        "brush" | "reverse" => {
            if work.gift.is_none() {
                return Err("没有用 gift 交付可手持的工具".into());
            }
            let reverse = i32::from(kind == "reverse");
            let point = location(e)?;
            job.world
                .brush
                .push([point[0], point[1], point[2], 0, reverse]);
            if let Some(tail) = e["path"].as_array() {
                for p in tail.iter().take(127) {
                    let [x, y, z] = location(&json!({"at":p}))?;
                    job.world.brush.push([x, y, z, 0, reverse]);
                }
            }
            (
                4,
                if reverse == 1 {
                    "反向涂画"
                } else {
                    "落笔画一划"
                },
            )
        }
        "dig" | "put" => {
            if !work.has_edit {
                return Err("没有 on_edit，无法接收挖掘和放置".into());
            }
            let [x, y, z] = location(e)?;
            let p = index(x, y, z).unwrap();
            let old = i32::from(job.world.matter[p]);
            let new = if kind == "dig" {
                0
            } else if let Some(name) = e["value"].as_str() {
                let by_name = || job.world.masonry.iter().filter(|(_, m)| m.name == name);
                if let Some((&id, _)) = by_name().find(|(_, m)| m.maker == job.world.maker) {
                    id
                } else {
                    let mut candidates = by_name();
                    let (&id, _) = candidates
                        .next()
                        .ok_or_else(|| format!("没有名为「{name}」的材料"))?;
                    if candidates.next().is_some() {
                        return Err("有多种同名材料，请指定编号".into());
                    }
                    id
                }
            } else {
                num(e, "value")?
            };
            if (!(0..=63).contains(&new) && !job.world.masonry.contains_key(&new)) || old == new {
                return Err("该处没有实际发生材料变化，请核对高度".into());
            }
            job.world.apply(&Effect::num("cell", pack_cell(p, new)));
            job.world
                .edits
                .push([x, y, z, if new == 0 { 1 } else { 2 }, old, new]);
            (3, if new == 0 { "挖一格" } else { "放一格" })
        }
        "cursor" | "sky" | "hour" | "tick" | "ship" => {
            if work.interval <= 0 {
                return Err("需要在 update 中处理时间或环境变化".into());
            }
            job.world.tick += 1;
            let caption = match kind {
                "sky" => {
                    let m = num(e, "value")?;
                    if !(0..=4).contains(&m) {
                        return Err("天气应为 0..4".into());
                    }
                    job.world.sky[1] = m;
                    "切换天气"
                }
                "hour" => {
                    let h = num(e, "value")?;
                    if !(0..=23).contains(&h) {
                        return Err("小时应为 0..23".into());
                    }
                    job.world.sky[0] = h;
                    "拨动时钟"
                }
                "ship" => {
                    let point = if e.get("at").is_some() {
                        let [x, _, z] = location(e)?;
                        [x, z]
                    } else {
                        job.world.focus
                    };
                    let here = e.get("value").and_then(Value::as_i64) != Some(0);
                    job.world.sky[12..14].copy_from_slice(&if here { point } else { [88, 88] });
                    if here {
                        "让邮船经过"
                    } else {
                        "让邮船离开"
                    }
                }
                "cursor" => {
                    job.world.hand = Some(location(e)?);
                    "移动光标"
                }
                _ => "让时间走一步",
            };
            (1, caption)
        }
        _ => {
            return Err(
                "可选 look、tap、pad、brush、reverse、dig、put、tick、cursor、sky、hour、ship"
                    .into(),
            );
        }
    };
    job.mode = mode;
    Ok(title)
}
pub(super) fn test(
    job: &Job,
    work: &Work,
    spec: &Value,
    ctx: &studio::Context,
) -> Result<Value, String> {
    let Some(events) = spec["checks"].as_array() else {
        if !spec["checks"].is_null() {
            return Err("checks 应该为一列游戏操作".into());
        }
        return Ok(Value::Null);
    };
    if events.len() > 10 {
        return Err("一次最多试做 10 步".into());
    }
    let mut tmp = job.clone();
    tmp.state = work.state.clone();
    tmp.world.seed = work.seed;
    let mut score = work
        .effects
        .iter()
        .rev()
        .find(|op| op.k == "score")
        .map(|op| op.v / 10000);
    let mut lines = vec![];
    for (i, event) in events.iter().enumerate() {
        if ctx.cancelled() {
            return Err("试做中止".into());
        }
        if !event.is_object() {
            return Err("每个试做步骤都要写明 event".into());
        }
        let label = |e: String| format!("第 {} 步实测：{e}", i + 1);
        let title = input(&mut tmp, event, work).map_err(label)?;
        let edit = tmp.world.edits.first().copied();
        let label = |e: String| {
            if let Some([x, y, z, action, before, after]) = edit {
                let detail = if e.contains("验收没通过") {
                    "。verify_edit 在放下、挖走和异地操作后都会调用。请用 edit_kind(i)、edit_after(i) 区分，按 edit_x/y/z(i) 查变化的那格，不能只盯中心。可直接用 checks 区分各步要求。"
                } else {
                    ""
                };
                format!(
                    "第 {} 步实测：{title} ({x},{y},{z})，edit_kind={action}，材料 {before}→{after}。{e}{detail}",
                    i + 1
                )
            } else {
                format!("第 {} 步实测：{title}。{e}", i + 1)
            }
        };
        if tmp.mode != 0 {
            #[cfg(test)]
            let next = evaluate(tmp.clone()).map_err(label)?;
            #[cfg(not(test))]
            let next = run(tmp.clone()).map_err(label)?;
            for op in &next.effects {
                tmp.world.apply(op);
                if op.k == "score" {
                    score = Some(op.v / 10000)
                }
            }
            tmp.state = next.state;
            tmp.world.seed = next.seed;
        }
        let mut report = outcome(&tmp, score, event).map_err(label)?;
        report["step"] = json!(i + 1);
        lines.push(report);
        ctx.stage(
            4,
            format!("试做 {}/{} · {}通过", i + 1, events.len(), title),
        );
    }
    Ok(json!(lines))
}

// 一串方向键在同一张私有岛上按顺序执行。玩家的钟、进度、灯和图稿不被试飞占用。
// 分数与实际留在地面的摆件分别验收。颜色看原画最终的不透明像素，与灯的色相分开。
fn painted_pixels(world: &Board, id: i32, wanted: [u8; 3]) -> Result<(u32, u32), String> {
    let data = world
        .stamps
        .get(&id)
        .ok_or_else(|| format!("找不到图号 {id} 的像素。"))?;
    let img = crate::thumbnail::decode(data)?.into_rgba8();
    let mut visible = 0;
    let mut near = 0;
    for px in img.pixels() {
        let [r, g, b, a] = px.0;
        if a < 128 {
            continue;
        }
        visible += 1;
        if [r, g, b]
            .iter()
            .zip(wanted)
            .all(|(n, m)| n.abs_diff(m) <= 50)
        {
            near += 1
        }
    }
    Ok((near, visible))
}
// 自动路线只给飞行器按键，不搬动它，不改地面。按等距方向找最近的可落物格。
// `ground` 为零允许任意干地；指定材料时，选点和落物后都要核对。
fn practice_route(b: &Board, count: i32, ground: i32) -> Result<String, String> {
    use std::collections::{BTreeSet, VecDeque};
    if !(1..=10).contains(&count) {
        return Err("自动试飞需要 drive.placed 是 1 至 10 的落物数量。".into());
    }
    let mut current = b
        .players
        .get(&0)
        .and_then(|&(p, _)| usize::try_from(p).ok())
        .map(|p| p / 32)
        .or_else(|| at(b.focus[0], b.focus[1]))
        .filter(|&k| k < AREA)
        .ok_or("试飞缺少有效起点。")?;
    let mut chosen = BTreeSet::new();
    let mut route = String::new();
    for i in 0..count {
        let mut todo = VecDeque::from([(current, String::new())]);
        let mut seen = BTreeSet::from([current]);
        let mut found = false;
        while let Some((k, path)) = todo.pop_front() {
            if route.len() + path.len() + (count - i) as usize > 24 {
                break;
            }
            let (x, _, z) = coords(k * 32);
            let h = b.top(k);
            if h >= -8
                && b.wet[k] == 0
                && b.items[k] == 0
                && b.lamps[k] == 0
                && (ground == 0 || b.read(0, x, h, z) == ground)
                && chosen.insert(k)
            {
                route.push_str(&path);
                route.push('X');
                current = k;
                found = true;
                break;
            }
            for (dx, dz, ch) in [(1, -1, 'R'), (1, 1, 'D'), (-1, 1, 'L'), (-1, -1, 'U')] {
                if let Some(next) = at(x + dx, z + dz)
                    && seen.insert(next)
                {
                    let mut step = path.clone();
                    step.push(ch);
                    todo.push_back((next, step));
                }
            }
        }
        if !found {
            return Err(format!(
                "24 步以内只找到了 {i} 个空位。请查看地形，调整起点、操作路径或落点材质，不要改掉会长的数量。"
            ));
        }
    }
    Ok(route)
}
pub(super) fn drive(
    job: &Job,
    work: &Work,
    spec: &Value,
    ctx: &studio::Context,
) -> Result<Value, String> {
    let ride = &spec["drive"];
    if ride.is_null() || ride == false {
        return Ok(Value::Null);
    }
    if !work.has_pad {
        return Err("试飞需要 fn on_pad()。".into());
    }
    let ground = if ride["ground"].is_null() {
        0
    } else {
        num(ride, "ground")?
    };
    if !(0..=127).contains(&ground) {
        return Err("drive.ground 是 1 到 127 的地面材料编号。".into());
    }
    let manual = if ride["keys"].is_null() {
        "auto"
    } else {
        ride["keys"]
            .as_str()
            .ok_or("drive.keys 需要写 auto 或 LRUDX 组成的路线。")?
    };
    let generated;
    let keys = if manual == "auto" {
        let count = num(ride, "placed")?;
        generated = practice_route(&job.world, count, ground)?;
        ctx.stage(4, format!("找好 {count} 个空位，飞一趟试试。"));
        generated.as_str()
    } else {
        manual
    };
    if !(1..=24).contains(&keys.len()) || !keys.bytes().all(|k| b"LRUDX".contains(&k)) {
        return Err("试飞用 drive.keys 写 1 至 24 个动作，L 左 R 右 U 上 D 下 X 空格。".into());
    }
    let want = if ride["color"].is_null() {
        None
    } else {
        Some(
            serde_json::from_value::<[u8; 3]>(ride["color"].clone())
                .map_err(|_| "drive.color 是摆件本色的 RGB 三个整数，范围 0 到 255。")?,
        )
    };
    let hue = if ride["lampHue"].is_null() {
        None
    } else {
        let h = num(ride, "lampHue")?;
        if !(0..16).contains(&h) {
            return Err("drive.lampHue 应在 0 至 15 之间。".into());
        }
        Some(h)
    };
    let mut tmp = job.clone();
    tmp.state = work.state.clone();
    tmp.world.seed = work.seed;
    let mut score = work
        .effects
        .iter()
        .rev()
        .find(|op| op.k == "score")
        .map(|op| op.v / 10000);
    for (i, key) in keys.bytes().enumerate() {
        if ctx.cancelled() {
            return Err("试飞中止".into());
        }
        let button = match key {
            b'L' => 1,
            b'U' => 2,
            b'R' => 3,
            b'D' => 4,
            _ => 5,
        };
        input(&mut tmp, &json!({"event":"pad","value":button}), work)?;
        #[cfg(test)]
        let reply = evaluate(tmp.clone());
        #[cfg(not(test))]
        let reply = run(tmp.clone());
        let w = reply.map_err(|err| format!("试飞第 {} 个动作 {}，{err}", i + 1, key as char))?;
        for op in &w.effects {
            tmp.world.apply(op);
            if op.k == "score" {
                score = Some(op.v / 10000)
            }
        }
        tmp.state = w.state;
        tmp.world.seed = w.seed;
        if key == b'X'
            && let Some(n) = score
        {
            ctx.stage(4, format!("试飞到第 {} 步，得分 {n}。", i + 1));
        }
    }
    let b = &tmp.world;
    let placed = (0..AREA)
        .filter(|&k| {
            job.world.items[k] == 0 && b.items[k] != 0 && b.owners.get(&k) == Some(&b.maker)
        })
        .collect::<Vec<_>>();
    let explain = || {
        format!(
            "已试飞 {keys}，地面新增 {} 件，得分 {}，天气 {}。",
            placed.len(),
            score.map(|v| v.to_string()).unwrap_or_else(|| "无".into()),
            b.sky[1]
        )
    };
    if let Some(goal) = ride["placed"].as_u64() {
        let presses = keys.bytes().filter(|&d| d == b'X').count();
        if presses > 0 && (presses as u64) < goal && placed.len() == presses && manual != "auto" {
            return Err(format!(
                "{}需新增 {goal} 件，路线只按了 {presses} 次空格。试飞路线太短，不必改动已经正确的代码。请保持原目标，改用 drive.keys 为 auto 或补足路径。",
                explain()
            ));
        }
    }
    let mut got = outcome(&tmp, score, ride).map_err(|err| format!("{}{err}", explain()))?;
    got["keys"] = json!(keys);
    got["placed"] = json!(placed.len());
    if !ride["placed"].is_null() && num(ride, "placed")? != placed.len() as i32 {
        return Err(format!(
            "{}需新增 {} 件。若路线上有障碍，请用 look 查看空地后调整 drive.keys。",
            explain(),
            ride["placed"]
        ));
    }
    if (want.is_some() || hue.is_some()) && placed.is_empty() {
        return Err(format!("{}没有新的地面摆件可供验色。", explain()));
    }
    let mut tested = std::collections::BTreeSet::new();
    for &k in &placed {
        let (x, _, z) = coords(k * 32);
        if ground != 0 && b.read(0, x, b.top(k), z) != ground {
            return Err(format!(
                "{}格 ({x},{z}) 的地表不符合指定材料 {ground}。",
                explain()
            ));
        }
        if let Some(h) = hue
            && (b.lamps[k] % 16 == 0
                || b.lamps[k] / 16 != h
                || b.lighting.get(&k) != Some(&b.maker))
        {
            return Err(format!(
                "{}格 ({x},{z}) 的灯光未通过。需要在摆件同格安装色号 {h} 的灯，分别调用 plant 和 lamp。",
                explain()
            ));
        }
        let id = b.items[k] % 1024;
        if let Some(rgb) = want
            && tested.insert(id)
        {
            let (n, total) = painted_pixels(b, id, rgb)?;
            if total == 0 || n * 100 < total * 15 {
                return Err(format!(
                    "{}格 ({x},{z}) 的摆件里只有 {n}/{total} 个可见像素接近本色 {rgb:?}。不要在主体上盖大块光斑。先画背景，最后 stamp 原件加细节，光色用 lamp。",
                    explain()
                ));
            }
        }
    }
    ctx.stage(4, format!("试飞 {} 步，终点验收通过。", keys.len()));
    Ok(got)
}

/// Use the same event path as an authored test. Pick a different open
/// column after construction, so a light at the build site cannot pass.
pub(super) fn rehearse_tile(
    job: &Job,
    work: &Work,
    spec: &Value,
    ctx: &studio::Context,
) -> Result<(), String> {
    let target = spec
        .get("lightTest")
        .filter(|v| !v.is_null() && *v != false);
    if !work.has_edit {
        if target.is_some() {
            return Err("新材料需要由 on_edit 响应手动堆放和挖掘。".into());
        }
        return Ok(());
    }
    let built = work.effects.iter().find(|op| {
        op.k == "masonry"
            && target
                .and_then(Value::as_str)
                .is_none_or(|name| op.s == name)
    });
    let Some(tile) = built else {
        if target.is_some() {
            return Err("lightTest 指定本次 material 登记的新材料名。".into());
        }
        return Ok(());
    };
    let [cx, cz] = job.world.focus;
    let board = &job.world;
    let site = (0..AREA)
        .filter_map(|k| {
            let (x, _, z) = coords(k * 32);
            let y = board.top(k) + 1;
            let distance = (x - cx).abs() + (z - cz).abs();
            if distance < 3
                || y > 23
                || y <= board.sky[2]
                || board.items[k] != 0
                || board.lamps[k] != 0
                || board.fixtures.contains_key(&(k * 32 + (y + 8) as usize))
            {
                return None;
            }
            Some((distance, [x, y, z]))
        })
        .min();
    let Some((_, at)) = site else {
        if target.is_some() {
            return Err("没有可供试放的空白地面，请用 checks 指定你的试验位置".into());
        }
        return Ok(());
    };
    let mut events =
        json!({"checks":[{"event":"put","at":at,"value":tile.s},{"event":"dig","at":at}]});
    let lighting = target.is_some();
    if lighting {
        events["checks"][0]["expect"] = json!({"lit":true,"ownLight":true});
        events["checks"][1]["expect"] = json!({"lit":false});
    }
    ctx.stage(4, format!("带一块「{}」到别处，放下再挖掉。", tile.s));
    test(job, work, &events, ctx).map_err(|e| {
        format!(
            "在 {at:?} 异地试放再挖掉「{}」失败。初始状态请用 verify_build 检查。{e}",
            tile.s
        )
    })?;
    if lighting {
        ctx.stage(4, "异地放下会亮，挖掉也确实熄了。");
    }
    Ok(())
}

// A small edit should not require retransmitting an entire working program.
// Exact, unique matches only. No line arithmetic or regular expressions.
pub(super) fn patch(source: &str, list: &Value) -> Result<String, String> {
    let items = list.as_array().ok_or("changes 需要是数组")?;
    if items.is_empty() || items.len() > 16 {
        return Err("一次只能改动 1..16 处".into());
    }
    let mut current = source.to_owned();
    for (n, item) in items.iter().enumerate() {
        let old = item["old"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("缺少原文 old")?;
        let new = item["new"].as_str().ok_or("缺少替换文字 new")?;
        if current.matches(old).count() != 1 {
            return Err(format!(
                "第 {} 处 old 必须在原稿中恰好出现一次，核对原稿再修改。",
                n + 1
            ));
        }
        current = current.replacen(old, new, 1);
        if current.len() > MAX_SOURCE {
            return Err("改完后原稿超过 24 KiB".into());
        }
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicBool, mpsc};
    fn context() -> studio::Context {
        studio::Context {
            stop: Arc::new(AtomicBool::new(false)),
            send: mpsc::channel().0,
            request: String::new(),
            slot: 0,
            catalogue: Arc::new(
                serde_json::from_value(json!({"materials":[],"stamps":[]})).unwrap(),
            ),
            network: None,
            project: Project::default(),
        }
    }
    #[test]
    fn corridor_is_checked_inside_the_wall_and_on_both_sides() {
        let mut b = Board::default();
        for z in 0..=6 {
            b.matter[index(0, 1, z).unwrap()] = 31;
        }
        let request = "要让桥头的拱门能走通。";
        let route = json!({"walk":{"path":[[0,1,6],[0,1,0]],"height":3}});
        assert!(passage(&b, &Value::Null, request).is_err());
        assert_eq!(passage(&b, &Value::Null, "给橘猫开扇舷窗").unwrap(), 0);
        let pos = index(0, 4, 3).unwrap();
        b.matter[pos] = 8;
        let e = passage(&b, &route, request).unwrap_err();
        assert!(
            e.contains("block(0,4,3)=8") && e.contains("arch_cut(0,1,3,1,3,false)"),
            "{e}"
        );
        b.matter[pos] = 0;
        assert_eq!(passage(&b, &route, request).unwrap(), 7);
        b.matter[index(1, 2, 0).unwrap()] = 31;
        let turn = json!({"walk":{"path":[[0,1,6],[0,1,0],[1,2,0]]}});
        assert_eq!(passage(&b, &turn, request).unwrap(), 8);
        b.matter[index(0, 1, 5).unwrap()] = 25;
        assert!(
            passage(&b, &route, request)
                .unwrap_err()
                .contains("没有实心")
        );
        assert!(passage(&b, &json!({"walk":{"path":[[0,1,6],[1,2,0]]}}), request).is_err());
    }
    #[test]
    fn switches_restore_every_moved_tile_and_use_the_actual_trigger() {
        let base = r#"
        resource door { lifted:bool }
        fn build(){
            put(2,2,6,11)
            note(2,6,"机关")
            lamp(2,6,0,8)
            put(1,1,5,6)
            put(1,2,3,8)
        }
        fn action(){
            if touched_x()==2 and touched_y()==2 and touched_z()==6 {
                world.door.lifted=not world.door.lifted
                if world.door.lifted {erase(1,1,5)
                    put(1,2,3,6)}
                else {put(1,1,5,6)
                    put(1,2,3,8)}
            }
        }"#;
        let spec = json!({"toggle":{"at":[2,2,6],"block":[1,1,5]}});
        let check = |code: &str, spec: &Value, words: &str| -> Result<usize, String> {
            let mut j = Job {
                code: code.into(),
                trial: true,
                ..Default::default()
            };
            let w = evaluate(j.clone())?;
            for op in &w.effects {
                j.world.apply(op);
            }
            let site = designated_switch(&j.world, spec).unwrap();
            assert_eq!(site, (at(2, 6).unwrap(), None, Some(2)));
            assert_eq!(j.world.items[site.0], 0);
            assert!(designated_switch(&j.world, &json!({"toggle":{"at":[7,2,6]}})).is_none());
            j.mode = 2;
            j.state = w.state;
            j.world.touch = Some([2, 6]);
            j.world.touch_y = site.2;
            let first = evaluate(j.clone())?;
            let r = toggle(&j, &first, spec, words);
            assert_eq!(j.world.read(0, 1, 1, 5), 6);
            assert_eq!(j.world.read(0, 1, 2, 3), 8);
            r
        };
        assert_eq!(check(base, &spec, "").unwrap(), 2);
        let bad = base.replace(
            "put(1,1,5,6)\n                    put(1,2,3,8)",
            "put(1,1,5,6)",
        );
        assert!(check(&bad, &spec, "").unwrap_err().contains("(1,2,3)"));
        let trial = json!({"checks":[{"event":"tap","at":[2,2,6]}]});
        assert!(
            check(&bad, &trial, "再点放回去")
                .unwrap_err()
                .contains("没有还原")
        );
        assert_eq!(check(&bad, &trial, "只开一次").unwrap(), 0);
        let broken =
            format!("{base}\nfn verify_action(){{expect(world.door.lifted,\"没升起来\")}}");
        assert!(check(&broken, &spec, "").unwrap_err().contains("第二次点"));
        let pair = json!({"toggle":{"at":[2,6]}});
        assert_eq!(check(base, &pair, "").unwrap(), 2);
        let mut b = Board::default();
        let k = at(-2, 3).unwrap();
        b.items[k] = 193;
        b.labels.insert(k, "开关".into());
        b.matter[index(-2, -1, 3).unwrap()] = 31;
        let missing = json!({"toggle":{"at":[-2,1,3]}});
        assert!(designated_switch(&b, &missing).is_none());
        let reason = switch_error(&b, &missing);
        assert!(
            reason.contains("脚下是 y=-1") && reason.contains("[-2,3]"),
            "{reason}"
        );
        assert_eq!(
            designated_switch(&b, &json!({"toggle":{"at":[-2,3]}})),
            Some((k, None, Some(-1)))
        );
        let wrong = json!({"toggle":{"at":[2,2,6],"block":[1,4,5]}});
        assert!(
            check(base, &wrong, "")
                .unwrap_err()
                .contains("材料没有改变")
        );
    }
    #[test]
    fn controller_is_scoped_to_a_single_rehearsal_with_five_virtual_inputs() {
        let mut job = Job {
            trial: true,
            code: r#"
resource course { x:i32, z:i32, n:i32 }
fn build(){canvas(256,20,20)
 rect(1,1,18,18,rgb(51,132,170))
 actor(0,0,2,0,256,165,0)}
fn on_pad(){
    alias c=world.course
    c.x+=pad_x()
    c.z+=pad_z()
    if pad()==5 {c.n+=1}
    actor(0,c.x,2,c.z,256,165,90)
    score("得分",c.n,3)
}
fn verify_build(){expect(pad()==0,"其他回调不应看见方向")}
fn verify_pad(){expect(pad()>=1 and pad()<=5 and trial_stage()==5,"动作号")}
"#
            .into(),
            ..Default::default()
        };
        let w = evaluate(job.clone()).unwrap();
        assert!(w.has_pad && !w.state.is_empty() && !w.has_touch && w.interval == 0);
        for e in &w.effects {
            job.world.apply(e);
        }
        let spec = json!({"checks":[
          {"event":"pad","value":1,"expect":{"actor":0,"xz":[-1,1]}},
          {"event":"pad","value":2,"expect":{"actor":0,"xz":[-2,0]}},
          {"event":"pad","value":5,"expect":{"actor":0,"xz":[-2,0],"score":1}},
          {"event":"pad","value":3,"expect":{"actor":0,"xz":[-1,-1]}},
          {"event":"pad","value":4,"expect":{"actor":0,"xz":[0,0],"score":1}}
        ]});
        test(&job, &w, &spec, &context()).unwrap();
        let bad = json!({"checks":[{"event":"pad","value":6}]});
        assert!(test(&job, &w, &bad, &context()).is_err());
        assert_eq!(job.world.pad, 0);
        assert_eq!(job.world.read(29, 0, 0, 0), 0);
        job.mode = 5;
        assert!(evaluate(job).is_err());
    }
    #[test]
    fn fly_to_goal_checks_new_shapes_and_lamps_separately() {
        let mut job = Job {
            trial: true,
            code: r#"
resource trip {x:i32,z:i32,n:i32}
fn build(){
    canvas(256,10,10)
    rect(0,0,9,9,rgb(255,181,203))
    actor(0,0,5,0,256,125,0)
    score("投递",0,3)
}
fn on_pad(){
    alias p=world.trip
    p.x+=pad_x()
    p.z+=pad_z()
    actor(0,p.x,5,p.z,256,125,0)
    if pad()==5 {
        p.n+=1
        plant(p.x,p.z,256)
        lamp(p.x,p.z,4,9)
        score("投递",p.n,3)
        if p.n==3 {sky(4)}
    }
}
"#
            .into(),
            ..Default::default()
        };
        job.world.maker = 3;
        let work = evaluate(job.clone()).unwrap();
        for e in &work.effects {
            job.world.apply(e);
        }
        let trial = json!({"drive":{"keys":"XRXRX","placed":3,"lampHue":4,"color":[255,180,210],"expect":{"score":3,"sky":4}}});
        let actual = drive(&job, &work, &trial, &context()).unwrap();
        assert_eq!(actual["placed"], 3);
        assert_eq!(job.world.sky[1], 0);
        assert!(job.world.items.iter().all(|&i| i == 0));
        for (name, v, msg) in [
            ("keys", json!("XXXX"), "score"),
            ("keys", json!("XXX"), "新增"),
            ("keys", json!("X#"), "24"),
            ("keys", json!("R".repeat(25)), "24"),
            ("lampHue", json!(5), "灯光"),
            ("lampHue", json!(17), "15"),
            ("color", json!([102, 255, 200]), "可见像素"),
            ("color", json!([256, 0, 0]), "RGB"),
            ("placed", json!(5), "需新增"),
            ("expect", json!({"sky":3}), "sky"),
        ] {
            let mut wrong = trial.clone();
            wrong["drive"][name] = v;
            let e = drive(&job, &work, &wrong, &context()).unwrap_err();
            assert!(e.contains(msg), "{e}: {name}");
        }
        // 飞越已有的装饰物和灯，不计作种下的物件。占不到指定草地时不偷偷修改试做岛。
        let mut lawn = job.clone();
        for (x, z) in [(0, 0), (1, -1), (1, 1), (-1, 1), (-1, -1)] {
            lawn.world.matter[index(x, 1, z).unwrap()] = 1;
        }
        lawn.world.items[at(1, -1).unwrap()] = 55;
        lawn.world.lamps[at(1, 1).unwrap()] = 14;
        let mut auto = trial.clone();
        auto["drive"]["keys"] = json!("auto");
        auto["drive"]["ground"] = json!(1);
        let output = drive(&lawn, &work, &auto, &context()).unwrap();
        assert_eq!(output["score"], 3);
        assert_eq!(output["keys"].as_str().unwrap().matches('X').count(), 3);
        assert_eq!(lawn.world.items[at(1, -1).unwrap()], 55);
        assert_eq!(lawn.world.lamps[at(1, 1).unwrap()], 14);
        auto["drive"]["placed"] = json!(4);
        assert!(
            drive(&lawn, &work, &auto, &context())
                .unwrap_err()
                .contains("3 个空位")
        );
        auto["drive"]["keys"] = json!("XRX");
        auto["drive"]["placed"] = json!(5);
        assert!(
            drive(&job, &work, &auto, &context())
                .unwrap_err()
                .contains("路线太短")
        );
        let mut occluded = job.clone();
        occluded.code = job.code.replace(
            "    actor(0,0",
            "    rect(0,0,9,8,rgb(120,190,255))\n    actor(0,0",
        );
        let hidden = evaluate(occluded.clone()).unwrap();
        for e in &hidden.effects {
            occluded.world.apply(e)
        }
        assert!(
            drive(&occluded, &hidden, &trial, &context())
                .unwrap_err()
                .contains("10/100")
        );
    }
    #[test]
    fn new_material_events_are_verified_at_separate_phases() {
        let mut job = Job {
            trial: true,
            strict: true,
            code: r#"
            resource brick { m:i32 }
            fn build(){
                canvas(256,20,20)
                rect(0,0,19,19,rgb(22,31,68))
                canvas(257,20,12)
                rect(0,0,19,11,rgb(47,63,99))
                hatch(rgb(212,187,166),5,1)
                let m=material("光斑",256,257)
                world.brick.m=m
                put(0,0,0,m)
            }
            fn verify_build(){expect(block(0,0,0)==world.brick.m,"缺初始砖")}
            fn on_edit(){
                let x=edit_x(0)
                let z=edit_z(0)
                if edit_after(0)==world.brick.m {lamp(x,z,0,13)}
                if edit_before(0)==world.brick.m {lamp(x,z,0,0)}
            }
            fn verify_edit(){expect(edits()==1,"编辑次数")}
            fn verify(){expect(world.brick.m>=64,"没有新材料")}
        "#
            .into(),
            ..Job::default()
        };
        job.world.maker = 1;
        job.world.matter[index(4, 1, 0).unwrap()] = 1;
        let work = evaluate(job.clone()).unwrap();
        for e in &work.effects {
            job.world.apply(e)
        }
        let spec = json!({"lightTest":"光斑"});
        rehearse_tile(&job, &work, &spec, &context()).unwrap();
        let use_tile = json!({"checks":[{"event":"dig","at":[0,0,0],"expect":{"block":0}},
            {"event":"put","at":[4,2,0],"value":"光斑","expect":{"lit":true,"lampHue":0}},
            {"event":"dig","at":[4,2,0],"expect":{"lit":false}}]});
        test(&job, &work, &use_tile, &context()).unwrap();
        let bad = job.code.replace("lamp(x,z,0,0)", "lamp(x,z,0,1)");
        assert!(
            rehearse_tile(
                &Job {
                    code: bad,
                    ..job.clone()
                },
                &work,
                &spec,
                &context()
            )
            .unwrap_err()
            .contains("实测值为 true")
        );
        job.code.push_str("\nfn verify_update(){put(3,0,0,4)}");
        job.mode = 1;
        job.state = work.state;
        assert!(evaluate(job).unwrap_err().contains("不能修改"));
    }
    #[test]
    fn ordered_checks_do_not_mutate_island() {
        let mut job = Job {
            trial: true,
            code: r#"
            resource memory { amount:i32 }
            fn build(){put(0,1,0,1)}
            fn update(){
                if pointing(){put(cursor_x(),cursor_y(),cursor_z(),17)}
                if weather()==2 {hour(18)}
            }
            fn action(){
                world.memory.amount+=1
                score("次数",world.memory.amount,3)
            }
            fn on_edit(){
                if edit_kind(0)==1 {put(edit_x(0),edit_y(0),edit_z(0),22)}
            }
        "#
            .into(),
            ..Job::default()
        };
        let w = evaluate(job.clone()).unwrap();
        assert!(w.has_touch && w.has_edit);
        for e in &w.effects {
            job.world.apply(e)
        }
        let spec = json!({"checks":[
           {"event":"dig","at":[0,1,0],"expect":{"block":22}},
           {"event":"cursor","at":[5,1,4],"expect":{"block":17}},
           {"event":"sky","value":2,"expect":{"hour":18}},
           {"event":"tap","at":[5,1,4],"expect":{"score":1}},
           {"event":"tap","at":[5,1,4],"expect":{"score":2}}
        ]});
        let results = test(&job, &w, &spec, &context()).unwrap();
        assert_eq!(results[4]["score"], 2);
        assert_eq!(job.world.read(0, 0, 1, 0), 1);
        assert_eq!(job.world.read(0, 5, 1, 4), 0);
        assert_eq!(job.world.sky[0], 0);
        assert!(job.state.is_empty());
        let bad = json!({"checks":[{"event":"tap","at":[1,1,1],"expect":{"score":2}}]});
        assert!(
            test(&job, &w, &bad, &context())
                .unwrap_err()
                .contains("实测值为 1")
        );
    }
    #[test]
    fn exact_patch_rejects_missing_ambiguous_or_null_edits() {
        assert_eq!(
            patch(
                "红猫蓝鱼",
                &json!([{"old":"蓝鱼","new":"金鱼"},{"old":"红","new":"橘"}])
            )
            .unwrap(),
            "橘猫金鱼"
        );
        for edit in [
            json!([]),
            json!([{"new":null}]),
            json!([{"old":"a","new":"b"}]),
            json!([{"old":"普洱","new":""}]),
        ] {
            assert!(patch("aa", &edit).is_err())
        }
    }
}
