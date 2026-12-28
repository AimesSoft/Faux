//! Independent observable checks for opt-in live programs. All samples run
//! against disposable snapshots. No test data ever lands in the player's save.
use super::*;
use serde_json::Value;

// 把刚画出的样品放到归属不同、图号和坐标完全相同的副本里。
// 不能用画册编号代替归属，反画时要同时保留原有摆件和独立挂上的灯。
pub(super) fn foreign_copy(sample: &Job) -> Result<bool, String> {
    let mut copy = sample.clone();
    let mut untouched = Vec::new();
    let mut fixed = Vec::new();
    for &[x, y, z, _, _] in &sample.world.brush {
        if let Some(pos) = index(x, y, z)
            && let Some(row) = copy.world.fixtures.get_mut(&pos)
        {
            row[2] = 0;
            row[3] = 0;
            fixed.push((pos, *row));
        }
        let Some(k) = at(x, z) else {
            continue;
        };
        if sample.world.items[k] == 0 && sample.world.lamps[k] == 0 {
            continue;
        }
        copy.world.owners.remove(&k);
        copy.world.lighting.remove(&k);
        untouched.push(k);
    }
    if untouched.is_empty() && fixed.is_empty() {
        return Ok(false);
    }
    #[cfg(test)]
    let next = evaluate(copy.clone())?;
    #[cfg(not(test))]
    let next = run(copy.clone())?;
    for op in &next.effects {
        copy.world.apply(op);
    }
    if fixed
        .into_iter()
        .any(|(pos, row)| copy.world.fixtures.get(&pos) != Some(&row))
    {
        return Err("反画时误改了其它作品在这一层的摆件或灯。请使用 reclaim_at(x,y,z) 只收回自己的摆件和灯。".into());
    }
    if untouched.into_iter().any(|k| {
        copy.world.items[k] != sample.world.items[k] || copy.world.lamps[k] != sample.world.lamps[k]
    }) {
        return Err("反画时误删或改动了相同图号的其它摆件或灯。请用 reclaim(x,z) 仅清理属于这件作品的东西。无需 overwrite_others。".into());
    }
    Ok(true)
}

pub(super) fn brush_art(gift: &Gift, effects: &[Effect], related: &str) -> Result<(), String> {
    for img in effects.iter().filter(|op| op.k == "paint") {
        // 允许按钮本身换帧，但发下来的笔不能无意中被刚种的物件替换掉。
        let object = effects.iter().any(|op| match op.k.as_str() {
            "prop" => op.v % 1024 == img.v,
            "shelf" => op.v % 512 == img.v,
            "actor" => op.s.parse::<i32>().is_ok_and(|v| v % 1024 == img.v),
            _ => false,
        });
        if !object {
            continue;
        }
        if img.v == gift.picture {
            return Err(format!(
                "试画时把手里工具的图标 {} 改成了地面造物。请把要用的图都在 build 里做好，每件用独立的 free_art()，把图号记到 resource 供 on_use 使用。匹配原画：{related}。可用 dyed(新编号,原画编号,rgb(...)) 保留轮廓和明暗。",
                img.v
            ));
        }
    }
    Ok(())
}

pub(super) fn period(text: &str) -> Option<i32> {
    let after = text.rsplit_once('每')?.1.trim_start();
    let after = after
        .strip_prefix('隔')
        .or_else(|| after.strip_prefix('过'))
        .unwrap_or(after)
        .trim_start();
    let raw = after.split_once('秒')?.0.trim();
    let n = match raw {
        "半" => 2,
        "一" => 4,
        "两" | "二" => 8,
        "三" => 12,
        "四" => 16,
        "五" => 20,
        "六" => 24,
        "七" => 28,
        "八" => 32,
        "九" => 36,
        "十" => 40,
        "" => 4,
        _ => {
            let value = raw.parse::<f64>().ok()? * 4.;
            if !(1.0..=240.0).contains(&value) || (value - value.round()).abs() > 0.001 {
                return None;
            }
            value.round() as i32
        }
    };
    Some(n)
}
#[derive(Clone, Copy)]
pub(super) struct Rhythm {
    key: i32,
    after: i32,
    field: u8,
    quarter: i32,
}
impl Rhythm {
    pub(super) fn watch(
        contract: &Value,
        text: &str,
        w: &Work,
        b: &Board,
    ) -> Result<Option<Self>, String> {
        let Some(target) = period(text) else {
            return Ok(None);
        };
        if b.players.is_empty() {
            return Ok(None);
        }
        let test = &contract["watch"];
        if test.is_null() || test == false {
            return Ok(None);
        }
        let key = test["key"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or("watch 需要给出要观察的 actor key")?;
        let field = match test["change"].as_str() {
            Some("position") => 1,
            Some("picture") => 2,
            Some("height") => 3,
            _ => 0,
        };
        let pulse = w.interval;
        if pulse <= 0 || pulse > target || target % pulse != 0 {
            return Err(format!(
                "每次变化应间隔 {target} 个四分之一秒，当前 pulse_every({pulse})。请用 pulse_every({target}) 并让每次 update 都发生目标变化。"
            ));
        }
        let after = target / pulse;
        if after > 24 {
            return Err(format!(
                "一次检查需要 {after} 次更新，请调低频率，优先 pulse_every({target})。"
            ));
        }
        Ok(Some(Self {
            key,
            after,
            field,
            quarter: target,
        }))
    }
    pub(super) fn steps(self) -> i32 {
        self.after
    }
    /// Supply world input for reactive motion even when the real player has
    /// left the cursor in the letterbox. Never carry this pointer onto the island.
    pub(super) fn move_cursor(self, b: &mut Board, tick: i32) {
        let (x, _, z) = b
            .players
            .get(&self.key)
            .map(|p| coords(p.0 as usize))
            .unwrap_or((b.focus[0], 0, b.focus[1]));
        let destination = if tick % 2 == 1 {
            [(4, 1), (-4, -1), (1, 3), (-1, -3)]
        } else {
            [(-4, -1), (4, 1), (-1, -3), (1, 3)]
        };
        for allow_wet in [false, true] {
            for (dx, dz) in destination {
                let Some(k) = at(x + dx, z + dz) else {
                    continue;
                };
                if !allow_wet && (b.wet[k] != 0 || b.items[k] != 0) {
                    continue;
                }
                let y = b.top(k).max(if b.wet[k] != 0 { b.sky[2] } else { -8 });
                if y > 17 {
                    continue;
                }
                b.hand = Some([x + dx, y, z + dz]);
                return;
            }
        }
        b.hand = Some([0, b.top(1176).max(-8), 0]);
    }
    pub(super) fn value(self, b: &Board) -> Option<(i32, i32)> {
        let (pos, dress) = *b.players.get(&self.key)?;
        Some(match self.field {
            1 => (pos / 32, 0),
            2 => (0, dress % 1024),
            3 => (pos % 32, 0),
            _ => (pos, dress % 1024),
        })
    }
    pub(super) fn check(self, t: i32, before: Option<(i32, i32)>, b: &Board) -> Result<(), String> {
        if t != self.after {
            return Ok(());
        }
        if self.value(b) == before {
            return Err(format!(
                "模拟了 {} 秒，角色 {} 的指定变化还没有发生。pulse_every 的单位是 0.25 秒。可改成 pulse_every({})，在每次 update 里直接做一次变化，不用再计时。",
                self.quarter as f64 / 4.,
                self.key,
                self.quarter
            ));
        }
        Ok(())
    }
}

pub(super) fn valid_size(b: &Board, key: i32) -> Result<(), String> {
    let Some(&(_, dress)) = b.players.get(&key) else {
        return Err(format!("要点的 actor({key},…) 没有出现。"));
    };
    let id = dress % 1024;
    let scale = dress / 1024 % 1024;
    let Some(img) = b
        .stamps
        .get(&id)
        .and_then(|s| crate::thumbnail::decode(s).ok())
    else {
        return Ok(());
    };
    let mut lo = (img.width(), img.height());
    let mut hi = (0, 0);
    for (x, y, pixel) in img.to_rgba8().enumerate_pixels() {
        if pixel[3] > 63 {
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x + 1), hi.1.max(y + 1));
        }
    }
    let w = hi.0.saturating_sub(lo.0) as i32;
    let h = hi.1.saturating_sub(lo.1) as i32;
    if w.min(h) * scale < 1550 {
        return Err(format!(
            "actor {key} 的实际有色部分只有 {w}×{h} 像素，按 {scale}% 显示不方便点中。请用手绘原件放大，并把 scale 设到 {}% 或更高。",
            (1900 / w.min(h).max(1) + 1).min(600)
        ));
    }
    Ok(())
}

fn try_tap(job: &mut Job, key: i32) -> Result<Work, String> {
    valid_size(&job.world, key)?;
    let (x, _, z) = coords(job.world.players[&key].0 as usize);
    job.mode = 2;
    job.world.tapped = Some(key);
    job.world.touch = Some([x, z]);
    let reply = run(job.clone())?;
    job.state = reply.state.clone();
    job.world.seed = reply.seed;
    for op in &reply.effects {
        job.world.apply(op);
    }
    Ok(reply)
}

pub(super) fn contest(
    job: &Job,
    contract: &Value,
    mut stop: impl FnMut() -> bool,
) -> Result<bool, String> {
    let test = &contract["playtest"];
    let Some(turns) = test["hit"].as_array() else {
        return Ok(false);
    };
    if turns.is_empty() || turns.len() > 10 {
        return Err("playtest.hit 需要 1 至 10 个按顺序点击的角色编号".into());
    }
    let mut copy = job.clone();
    let mut score = None;
    for (i, target) in turns.iter().enumerate() {
        if stop() {
            return Err("试做已停止".into());
        }
        let key = target
            .as_i64()
            .and_then(|x| i32::try_from(x).ok())
            .ok_or("playtest.hit 内必须是整数角色编号")?;
        // A hit may hide the target until its next appearance. Advance only
        // the private rehearsal and never skip a failed callback.
        for _ in 0..3 {
            if copy.world.players.contains_key(&key) || stop() {
                break;
            }
            copy.mode = 1;
            copy.world.tapped = None;
            copy.world.touch = None;
            copy.world.tick += 1;
            let event = run(copy.clone())?;
            copy.state = event.state;
            copy.world.seed = event.seed;
            for op in &event.effects {
                copy.world.apply(op);
            }
        }
        let reply = try_tap(&mut copy, key).map_err(|e| format!("第 {} 次点击时，{e}", i + 1))?;
        if let Some(change) = reply.effects.iter().rev().find(|e| e.k == "score") {
            score = Some(change.v / 10000);
        }
    }
    if let Some(won) = test["points"].as_i64()
        && score.map(i64::from) != Some(won)
    {
        return Err(format!(
            "依次点击后计分牌为 {score:?}，未达到 {won}。请检查点击目标是否正确，完成时调用 score 更新计分牌。"
        ));
    }
    if let Some(again) = test["again"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .filter(|&v| v >= 0)
    {
        let reply = try_tap(&mut copy, again)?;
        if !reply
            .effects
            .iter()
            .any(|op| op.k == "score" && op.v / 10000 == 0)
        {
            return Err(format!(
                "点了编号 {again} 仍无法重新开始。先显示重玩目标，点击时重置角色与分数，并调用 score 清零。"
            ));
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_mouse_driven_character_receives_a_moving_test_cursor() {
        let mut b = Board::default();
        let pos = index(0, 2, 0).unwrap() as i32;
        b.players.insert(1, (pos, 129));
        let watch = Rhythm {
            key: 1,
            after: 1,
            field: 1,
            quarter: 2,
        };
        let initial = watch.value(&b);
        watch.move_cursor(&mut b, 1);
        let [x, _, z] = b.hand.unwrap();
        assert_ne!((x, z), (0, 0));
        assert!(watch.check(1, initial, &b).is_err());
        b.players.insert(1, (index(x, 3, z).unwrap() as i32, 129));
        assert!(watch.check(1, initial, &b).is_ok());
        watch.move_cursor(&mut b, 2);
        assert_ne!(b.hand.unwrap()[0], x);
    }
    #[test]
    fn words_to_quarter_seconds() {
        assert_eq!(period("每秒浮起来"), Some(4));
        assert_eq!(period("每隔两秒换一朵"), Some(8));
        assert_eq!(period("每 1.5 秒一轮"), Some(6));
        assert_eq!(period("每张纸写四秒"), None);
        assert_eq!(period("每隔半秒"), Some(2));
    }
    #[test]
    fn bobbing_in_place_is_not_a_horizontal_jump() {
        let mut b = Board::default();
        b.players.insert(2, (0, 256));
        let w = Work {
            interval: 4,
            ..Work::default()
        };
        let v = serde_json::json!({"watch":{"key":2,"change":"position"}});
        let test = Rhythm::watch(&v, "每两秒移动", &w, &b).unwrap().unwrap();
        let before = test.value(&b);
        b.players.insert(2, (1, 257));
        assert!(test.check(1, before, &b).is_ok());
        assert!(test.check(2, before, &b).is_err());
        b.players.insert(2, (32, 257));
        assert!(test.check(2, before, &b).is_ok());
    }
}

// 同一时刻、同一随机种子、同一座岛。只有两份副本所看到的邮船不同。
// 避免把内部 awake 标志或两张完全相同的画误认成会长能看到的变化。
pub(super) fn ship_signal(job: &Job, work: &Work, eyes: bool) -> Result<(), String> {
    if work.interval <= 0 {
        return Err("要让邮船经过时起反应，请写 fn update() 并检查 passing(x,z,9)。".into());
    }
    let mut here = job.clone();
    here.mode = 1;
    here.state = work.state.clone();
    here.world.seed = work.seed;
    let mut away = here.clone();
    away.world.sky[12..14].fill(88);
    let [x, z] = here.world.focus;
    let point = work
        .effects
        .iter()
        .rev()
        .find_map(|e| match e.k.as_str() {
            "prop" if e.v % 1024 > 0 => Some(e.v as usize / 65536),
            "actor" => Some(e.v as usize / 1024),
            _ => None,
        })
        .map_or([x, z], |k| {
            let (x, _, z) = coords(k * 32);
            [x, z]
        });
    here.world.sky[12..14].copy_from_slice(&point);
    fn tick(job: &mut Job) -> Result<(), String> {
        job.world.tick += 1;
        #[cfg(test)]
        let next = evaluate(job.clone())?;
        #[cfg(not(test))]
        let next = run(job.clone())?;
        for change in &next.effects {
            job.world.apply(change);
        }
        job.world.seed = next.seed;
        job.state = next.state;
        Ok(())
    }
    for _ in 0..3 {
        tick(&mut here)?;
        tick(&mut away)?;
        let a = &here.world;
        let b = &away.world;
        let changed = |left: i32, right: i32| {
            let (x, y) = (left % 1024, right % 1024);
            if x == 0 || y == 0 {
                return x != y;
            }
            match (a.stamps.get(&x), b.stamps.get(&y)) {
                (Some(u), Some(v)) => u != v,
                _ => x != y,
            }
        };
        if a.items.iter().zip(&b.items).any(|(&u, &v)| changed(u, v))
            || a.players.len() != b.players.len()
            || a.players.iter().any(|(k, &(_, pic))| {
                b.players
                    .get(k)
                    .is_none_or(|&(_, other)| changed(pic, other))
            })
            || a.fixtures
                .iter()
                .any(|(k, p)| changed(p[0], b.fixtures.get(k).map_or(0, |f| f[0])))
            || b.fixtures
                .iter()
                .any(|(k, p)| p[0] != 0 && !a.fixtures.contains_key(k))
        {
            return Ok(());
        }
        if !eyes
            && (a.lamps != b.lamps
                || a.matter != b.matter
                || a.players != b.players
                || a.fixtures != b.fixtures)
        {
            return Ok(());
        }
    }
    Err(if eyes{"邮船试航：船经过和离开，连续三步都没看见换图。只改 awake 或开灯不会睁眼。请准备两张看得出区别的原画，update 用 passing(x,z,9) 判断并换图，必要时直接利用 reference 提供的图纸。"}
        else{"邮船试航：有船和无船时没有可见差异，请在 update 里用 passing 判断，再更新灯、摆件或角色。 "}.into())
}

#[cfg(test)]
mod passing_checks {
    use super::*;
    #[test]
    fn flags_and_glow_are_not_the_same_as_open_eyes() {
        for (image, ok) in [
            ("", false),
            ("plant(0,0,257)", true),
            ("plant(0,0,258)", false),
        ] {
            let code = format!(
                "fn build(){{\n canvas(256,8,8)\n pixel(0,0,255)\n canvas(257,8,8)\n pixel(4,0,255)\n canvas(258,8,8)\n pixel(0,0,255)\n plant(0,0,256)\n}}\nfn update(){{if passing(0,0){{lamp(0,0,4,5)\n {image}\n}}}}"
            );
            let mut job = Job {
                code,
                ..Job::default()
            };
            let work = evaluate(job.clone()).unwrap();
            for e in &work.effects {
                job.world.apply(e);
            }
            assert!(ship_signal(&job, &work, false).is_ok());
            assert_eq!(ship_signal(&job, &work, true).is_ok(), ok);
        }
    }
}
