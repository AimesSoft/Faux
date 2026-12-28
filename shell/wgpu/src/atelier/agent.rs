use super::*;
use studio::{Context, Draft, Status};
pub fn compose(ctx: &Context, action: &str) -> Result<Status, String> {
    let text = ctx.request.trim();
    if text.is_empty() {
        return Err("还没收到想做的事".into());
    }
    if action == "run" || action == "revise" {
        let original = ctx
            .project
            .pieces
            .iter()
            .find(|p| p.id == ctx.slot as usize);
        let title = if action == "revise" {
            original
                .map(|p| p.title.as_str())
                .ok_or("原作品已找不到，请另存一件。")?
        } else {
            text.lines()
                .next()
                .unwrap_or("")
                .strip_prefix("// ")
                .filter(|s| s.chars().count() <= 16 && !s.trim().is_empty())
                .unwrap_or("手写的造物")
        };
        return prove(
            ctx,
            ctx.slot,
            title,
            &ctx.request,
            "做好了，你试试看。",
            None,
        )
        .map(Status::Complete);
    }
    if action == "sample" || ctx.network.is_none() {
        let example =
            ctx.catalogue.examples.iter().find(|e| {
                text == e.name || action != "sample" && e.tags.iter().any(|tag| text == tag)
            });
        if let Some(e) = example {
            ctx.stage(1, format!("翻开图纸《{}》", e.name));
            return prove(
                ctx,
                ctx.slot,
                &e.name,
                &e.source,
                "做好了，去岛上试试吧。",
                None,
            )
            .map(Status::Complete);
        }
        return Ok(Status::Speak(
            "现在只能用本地图纸。可以试试「猫灯塔」，或者写一段 Faux 给我。".into(),
        ));
    }
    request(ctx)
}

fn shortened(text: &str, max: usize) -> String {
    text.chars().filter(|x| !x.is_control()).take(max).collect()
}
// Scalar assignments and scratch arrays can increment VM tags without
// changing the game. A no-op on an unrelated tile must not end the search
// before the actual button is tried.
fn observable_state_change(before: &str, after: &str) -> bool {
    if before == after {
        return false;
    }
    let unpack = serde_json::from_str::<faux::save::SaveData>;
    let (Ok(a), Ok(b)) = (unpack(before), unpack(after)) else {
        return false;
    };
    a.resources != b.resources || a.entities != b.entities || a.timers != b.timers
}
/// Check actual writes on private copies. The creator can add read-only
/// assertions in Faux and opt in to medium and interaction checks.
pub(super) fn prove(
    ctx: &Context,
    slot: i32,
    name: &str,
    code: &str,
    report: &str,
    contract: Option<&Value>,
) -> Result<Draft, String> {
    if ctx.cancelled() {
        return Err("这次委托已收回".into());
    }
    if !(0..128).contains(&slot) {
        return Err("岛上已有 128 件作品。在手记的原稿里归档一件，或指定要改的原作。".into());
    }
    let mut world = ctx.project.board.clone();
    world.maker = slot + 1;
    world.bindings = ctx.project.bindings(slot);
    world.neighbours = ctx
        .project
        .actors
        .iter()
        .filter(|(id, _, _)| *id / 32 != slot)
        .map(|&(_, pos, dress)| {
            let (x, y, z) = coords(pos as usize);
            [x, y, z, dress % 1024]
        })
        .collect();
    world.players.clear();
    let old = ctx.project.pieces.iter().find(|p| p.id == slot as usize);
    let retune = old.is_some() && revision::has_revise(code);
    if let Some(piece) = old
        && (retune || ctx.project.target == slot || ctx.project.mark < 0)
        && (0..2304).contains(&piece.focus)
    {
        piece.anchor(&mut world);
    }
    let origin = world.footing;
    let plot = world.area;
    world.tick = 0;
    let strict = contract.is_some();
    if strict
        && ![
            "故意遮",
            "蒙眼",
            "蒙面",
            "遮眼帽",
            "只露出嘴",
            "想让它遮",
            "盖住整张脸",
        ]
        .iter()
        .any(|t| ctx.request.contains(t))
    {
        for s in &ctx.catalogue.stamps {
            if let Some(rect) = s.eyes {
                world.portraits.insert(s.id, rect);
            }
            if s.hat {
                world.hats.push(s.id);
            }
            if s.wing {
                world.wings.push(s.id);
            }
        }
    }
    let at_sea = contract.is_some_and(|v| string(v, "medium") == "sea");
    let interactive = contract.is_some_and(|v| v["interactive"].as_bool() == Some(true));
    let mut job = Job {
        code: code.into(),
        world,
        trial: true,
        strict,
        ..Job::default()
    };
    let record = old.map_or("", |p| p.ledger.as_str());
    let previous = revision::Ledger::decode(record)?;
    let live = job.world.clone();
    if let Some(p) = old.filter(|_| retune) {
        job.state = p.state.clone();
        job.world.players = ctx.project.players(slot);
        job.world.tick = p.tick;
        job.retune = Some(p.interval);
        ctx.stage(3, "把原来的进度和角色一起带去试做。");
    } else {
        previous.prepare(&mut job.world);
        ctx.stage(
            3,
            if record.is_empty() {
                "在岛屿副本上试做"
            } else {
                "翻出施工前的底图，核对后来改过的地方。"
            },
        );
    }
    let mut result=run(job.clone()).map_err(|msg|{
        if retune && (msg.contains("快照") || msg.contains("存档") || msg.contains("资源")) {
            format!("原有进度不适配新稿，保留原 resource、component 结构，或去掉 revise 让 build 重建。{msg}")
        }else{msg}
    })?;
    let ledger = if retune {
        record.to_owned()
    } else {
        let (s, kept) = previous.combine(&live, &mut result)?;
        if kept > 0 {
            ctx.stage(4, format!("有 {kept} 处后来动过，我给你留着。"));
        }
        job.world = live;
        s
    };
    let start_tick = job.world.tick;
    let mut art = std::collections::HashSet::new();
    let mut copies = 0;
    for op in result.effects.iter().filter(|e| e.k == "paint") {
        if !art.insert(&op.s) {
            copies += 1
        }
    }
    if copies >= 2 {
        return Err("有多张一模一样的图，动画实际不会变化。只在 build 里做一张，移除无用的逐帧重复。组合动物建议直接用 costume(id,动物编号,帽子编号,背饰编号,翅膀编号)，缺项填0。".into());
    }
    if strict
        && !contract.is_some_and(|spec| spec["_referenceVerified"] == true)
        && !art.is_empty()
        && !result.used.iter().any(|id| (1..=255).contains(id))
        && !result.effects.iter().any(|op| {
            matches!(op.k.as_str(), "prop" | "shelf" | "actor")
                && match op.k.as_str() {
                    "prop" => (1..256).contains(&(op.v % 1024)),
                    "shelf" => (1..256).contains(&(op.v % 512)),
                    _ => {
                        op.s.parse::<i32>()
                            .is_ok_and(|n| (1..256).contains(&(n % 1024)))
                    }
                }
        })
    {
        let matches = motif_matches(ctx);
        if !matches.is_empty() {
            return Err(format!(
                "画面没有使用任何手绘原件。原画库中有 {matches}。请用 decal、fit 或 stamp 拼合它们，tile_art 只提供底纹，其他不足才用画笔补齐，保留明显轮廓和明暗。"
            ));
        }
    }
    if interactive
        && !result.has_touch
        && !result.has_edit
        && !result.has_pad
        && result.gift.is_none()
    {
        return Err("这件作品承诺能点击，但没有 fn action()。请实现响应并验收。".into());
    }
    if strict && contract.is_some_and(|v| v["controller"] == true) && !result.has_pad {
        return Err(
            "会长指定了按键玩法，请补 fn on_pad()。pad() 为 1 左 2 上 3 右 4 下 5 空格。".into(),
        );
    }
    if contract.is_some_and(|s| !s["toggle"].is_null() && s["toggle"] != false) && !result.has_touch
    {
        return Err("地形机关需要 fn action() 响应开关。".into());
    }
    let mut candidates = Vec::<usize>::new();
    let mut marked = Vec::new();
    let mut replay = |board: &mut Board, w: &Work, stage: &str| -> Result<(), String> {
        for op in &w.effects {
            board.apply(op);
            if op.k == "note" && op.v >= 0 && (op.v as usize) < AREA {
                marked.push(op.v as usize);
            }
            if op.k == "prop" {
                let k = (op.v / 65536) as usize;
                if k >= AREA {
                    continue;
                }
                candidates.retain(|x| *x != k);
                if op.v % 1024 == 0 {
                    continue;
                }
                candidates.push(k);
                if at_sea && (board.wet[k] == 0 || board.top(k) >= board.sky[2]) {
                    let (x, _, z) = coords(k * 32);
                    return Err(format!(
                        "{stage}的海上作品在 ({x},{z}) 搁浅。请用 sail_x(i),sail_z(i) 取得前景航线，i 在 -9..9 来回，移动前检查 open_sea。"
                    ));
                }
            }
        }
        Ok(())
    };
    replay(&mut job.world, &result, "刚完成时")?;
    job.world.seed = result.seed;
    if let Some(spec) = contract {
        let distance = bench::passage(&job.world, spec, &ctx.request)?;
        if distance > 0 {
            ctx.stage(
                4,
                format!("沿路查了 {distance} 格，脚下有支撑，上方都通了。"),
            )
        }
    }
    if strict
        && let Some(pic) = result.effects.iter().find(|op| op.k == "paint")
        && let Ok(im) = crate::thumbnail::decode(&pic.s)
    {
        let _ = ctx.send.send(Status::Sketch(
            pic.s.clone(),
            (im.width() * 128 + im.height()) as i32,
        ));
    }
    let checks = if let Some(v) = contract {
        bench::test(&job, &result, v, ctx)?
    } else {
        Value::Null
    };
    if let Some(spec) = contract {
        bench::rehearse_tile(&job, &result, spec, ctx)?;
    }
    if result.has_pad {
        ctx.stage(4, "我来试试方向键和空格。");
        let spec = json!({"checks":[{"event":"pad","value":3},{"event":"pad","value":2},{"event":"pad","value":1},{"event":"pad","value":4},{"event":"pad","value":5}]});
        bench::test(&job, &result, &spec, ctx)?;
    }
    let drive = if let Some(spec) = contract {
        bench::drive(&job, &result, spec, ctx)?
    } else {
        Value::Null
    };
    let wants_boat = ctx.request.contains("船")
        && ["经过", "路过", "靠近", "驶过", "有船来"]
            .iter()
            .any(|w| ctx.request.contains(w));
    if strict
        && (wants_boat && (ctx.request.contains("眼") || code.contains("passing("))
            || contract.is_some_and(|v| v["shipTest"] == true))
    {
        ctx.stage(4, "请邮船试航，看看有船和没船时的区别。");
        proof::ship_signal(&job, &result, ctx.request.contains("眼"))?;
        ctx.stage(4, "邮船从岛前驶过，反应正常。");
    }
    let notes = if contract.is_some_and(|c| string(c, "tool") == "try") {
        let count = |k: &str| result.effects.iter().filter(|e| e.k == k).count();
        let actors = job
            .world
            .players
            .iter()
            .map(|(&key, &(p, d))| {
                let (x, y, z) = coords(p as usize);
                [key, x, y, z, job.world.local(d % 1024)]
            })
            .collect::<Vec<_>>();
        json!({"actors_key_x_y_z_pic":actors,"cells":count("cell"),"props":count("prop")+count("shelf"),"lamps":count("lamp")+count("beam"),
            "art":count("paint"),"tap":result.has_touch,"pad":result.has_pad,"edits":result.has_edit,"gift":result.gift,"pace":result.interval,
            "hour":job.world.sky[0],"sky":job.world.sky[1],"checks":checks,"drive":drive})
    } else {
        Value::Null
    };
    if let Some(gift) = &result.gift {
        ctx.stage(4, format!("我用「{}」画一笔，再反过来试试。", gift.name));
        let [x, z] = job.world.focus;
        let alt = if x < 23 { x + 1 } else { x - 1 };
        let y = job.world.footing.y.clamp(-8, 23);
        let mut trial = job.clone();
        trial.state = result.state.clone();
        trial.mode = 4;
        for right in [0, 1] {
            trial.world.brush = vec![[x, y, z, 0, right], [alt, y, z, 0, right]];
            if right == 1 && strict {
                let protected = contract
                    .and_then(|v| v.get("protect"))
                    .and_then(Value::as_bool)
                    .unwrap_or(!code.contains("overwrite_others("));
                if protected && proof::foreign_copy(&trial)? {
                    ctx.stage(4, "拿相同的野生摆件和灯试了一遍，没有误擦。");
                }
            }
            let effect = run(trial.clone()).map_err(|err| format!("新工具试画时出错：{err}"))?;
            if strict {
                proof::brush_art(gift, &effect.effects, &motif_matches(ctx))?;
            }
            for op in &effect.effects {
                trial.world.apply(op);
            }
            trial.world.seed = effect.seed;
            trial.state = effect.state;
        }
    }
    let timing = if let Some(v) = contract {
        proof::Rhythm::watch(v, &ctx.request, &result, &job.world)?
    } else {
        None
    };
    let initial = timing.and_then(|c| c.value(&job.world));
    if result.interval > 0 || result.has_touch {
        ctx.stage(
            4,
            match (result.interval > 0, result.has_touch) {
                (true, true) => "先让它跑一会儿，再试着碰一下",
                (false, true) => "正在检查点击时的反应",
                _ => "让它在岛上试着跑几个回合",
            },
        );
        job.state = result.state.clone();
        if let Some(spec) = contract
            && proof::contest(&job, spec, || ctx.cancelled())?
        {
            ctx.stage(4, "在副本里实点了一轮，玩法通过了。");
        }
        if result.interval > 0 {
            let steps = timing
                .map_or(0, |g| g.steps())
                .max(if at_sea { 6 } else { 3 });
            let interactive_cursor = timing.is_some()
                && (code.contains("cursor_x(")
                    || code.contains("cursor_z(")
                    || code.contains("pointing(")
                    || code.contains("follow_cursor("));
            if interactive_cursor {
                ctx.stage(4, "移动光标，看看它跟不跟得上。")
            }
            for t in 1..=steps {
                if interactive_cursor && let Some(check) = timing {
                    check.move_cursor(&mut job.world, t);
                }
                if ctx.cancelled() {
                    return Err("这次委托已收回".into());
                }
                job.mode = 1;
                job.world.tick = start_tick.saturating_add(t);
                let next =
                    run(job.clone()).map_err(|s| format!("update 第 {t} 次运行失败：{s}"))?;
                if next.effects.len() > 1536 {
                    return Err("每次 update 只调整小范围，不能重做整座岛".into());
                }
                replay(&mut job.world, &next, "巡游时")?;
                if let Some(check) = timing {
                    check.check(t, initial, &job.world)?;
                }
                job.state = next.state;
                job.world.seed = next.seed;
            }
        }
        if result.has_touch {
            job.mode = 2;
            let default = at(job.world.focus[0], job.world.focus[1]).unwrap_or(1176);
            let mut touches = Vec::new();
            let mut reacted = false;
            let mut probes = Vec::new();
            let explicit = contract.is_some_and(|s| !s["toggle"].is_null() && s["toggle"] != false);
            if let Some(point) = contract.and_then(|v| bench::designated_switch(&job.world, v)) {
                probes.push(point);
            } else if explicit {
                return Err(bench::switch_error(&job.world, contract.unwrap()));
            }
            let ground = |k: usize| {
                let obj = job.world.items[k];
                (
                    k,
                    None,
                    Some(if obj < 1024 {
                        job.world.top(k)
                    } else {
                        obj / 1024 - 9
                    }),
                )
            };
            // 地形、灯光可单独作为开关。铭牌比无关的装饰更能指明点击位置。
            for &k in marked
                .iter()
                .filter(|&&k| job.world.labels.contains_key(&k))
                .take(6)
            {
                let point = ground(k);
                if !probes.contains(&point) {
                    probes.push(point);
                }
            }
            for &k in candidates.iter().rev().chain([default].iter()) {
                if job.world.items[k] > 0 && !touches.contains(&k) && touches.len() < 6 {
                    touches.push(k);
                }
            }
            for op in result
                .effects
                .iter()
                .filter(|e| e.k == "lamp" && e.v % 16 > 0)
                .take(6)
            {
                let k = (op.v / 256) as usize;
                if k < AREA && !touches.contains(&k) {
                    touches.push(k);
                }
            }
            if !touches.contains(&default) {
                touches.push(default);
            }
            probes.extend(
                job.world
                    .players
                    .iter()
                    .take(10)
                    .map(|(&actor, &(pos, _))| {
                        (pos as usize / 32, Some(actor), Some(pos % 32 - 8))
                    }),
            );
            probes.extend(
                job.world
                    .fixtures
                    .iter()
                    .filter(|&(_, p)| p[2] == job.world.maker || p[3] == job.world.maker)
                    .take(6)
                    .map(|(&pos, _)| (pos / 32, None, Some(coords(pos).1))),
            );
            for point in touches.into_iter().map(ground) {
                if !probes.contains(&point) {
                    probes.push(point)
                }
            }
            for (k, actor, y) in probes {
                job.world.touch_y = y;
                job.world.tapped = actor;
                if ctx.cancelled() {
                    return Err("这次委托已收回".into());
                }
                let (x, _, z) = coords(k * 32);
                job.world.touch = Some([x, z]);
                let reply = run(job.clone()).map_err(|s| format!("在 ({x},{z}) 试触失败：{s}。如只允许点指定开关，请用 note(x,z,名称) 或 checks 的首个 tap 指明它，verify_action 需要兼容其他位置。"))?;
                if let Some(v) = contract {
                    let n = bench::toggle(&job, &reply, v, &ctx.request)?;
                    if n > 0 {
                        ctx.stage(4, format!("试了两次开关，{n} 格都能复位。"));
                    }
                }
                if reply
                    .effects
                    .iter()
                    .any(|e| !matches!(e.k.as_str(), "say" | "step"))
                    || observable_state_change(&job.state, &reply.state)
                {
                    reacted = true;
                    if strict && result.interval > 0 {
                        for op in &reply.effects {
                            job.world.apply(op);
                        }
                        job.mode = 1;
                        job.world.tick += 1;
                        job.world.touch = None;
                        job.world.touch_y = None;
                        job.world.tapped = None;
                        job.state = reply.state;
                        run(job.clone()).map_err(|s| format!("点击后的下一步报错：{s}"))?;
                    }
                    break;
                }
            }
            if interactive && !reacted && !result.has_edit && result.gift.is_none() {
                return Err("点了作品和选址，没有改变任何状态，检查 touched_x、touched_z 是否跟得上移动位置。".into());
            }
            if reacted {
                ctx.stage(4, "碰到它了，反应正常。");
            }
        }
    }
    if result.has_edit {
        ctx.stage(4, "在副本上挖一格，看看它怎么回应");
        let mut test = job.clone();
        test.world.touch = None;
        test.world.tapped = None;
        test.world.touch_y = None;
        test.mode = 3;
        let [x, z] = test.world.focus;
        let k = at(x, z).unwrap_or(1176);
        let y = test.world.top(k).max(-8);
        let p = k * 32 + (y + 8) as usize;
        let m = test.world.matter[p];
        test.world.apply(&Effect::num("cell", pack_cell(p, 0)));
        test.world.edits = vec![[x, y, z, 1, m as i32, 0]];
        if !result.has_touch && result.interval == 0 {
            test.state = result.state.clone();
        }
        let after=run(test).map_err(|s|format!("试挖 ({x},{y},{z}) 时，材料 {m} 已被挖掉。on_edit 或验收出错：{s}。只检查建成初态请将 verify 改成 verify_build。"))?;
        if after.effects.len() > 1536 {
            return Err("手工编辑后的连锁反应太大了".into());
        }
    }
    let title = shortened(
        if name == "手写的造物" {
            result
                .gift
                .as_ref()
                .map(|g| g.name.as_str())
                .unwrap_or(name)
        } else {
            name
        },
        16,
    );
    let report = shortened(report, 94);
    if strict && !report.is_empty() {
        result.effects.retain(|e| e.k != "say");
    }
    let site = studio::Site {
        focus: ctx.project.focus,
        mark: ctx.project.mark,
        target: ctx.project.target,
        area: ctx.project.region,
        pin: ctx.project.board.pin,
        footing: ctx.project.board.footing,
        origin,
        plot,
        ledger,
        retune,
        cells: ctx.project.selection.clone(),
        request: ctx.request.clone(),
        contract: contract.cloned(),
    };
    Ok(Draft {
        slot,
        title,
        code: code.to_string(),
        report,
        work: result,
        notes,
        site: Some(site),
    })
}

fn motif_matches(ctx: &Context) -> String {
    let mut matches = Vec::new();
    for s in &ctx.catalogue.stamps {
        let pieces: Vec<char> = s.name.chars().collect();
        let related = s
            .tags
            .iter()
            .any(|word| word.chars().count() >= 2 && ctx.request.contains(word));
        if related
            || pieces
                .windows(2)
                .any(|p| ctx.request.contains(&p.iter().collect::<String>()))
        {
            matches.push(format!("{}{}({}×{})", s.id, s.name, s.w, s.h));
        }
        if matches.len() >= 10 {
            break;
        }
    }
    matches.join("、")
}

use serde_json::{Value, json};
use std::{
    fmt::Write as FmtWrite,
    fs,
    io::{BufRead, BufReader},
};
fn reference(ctx: &Context) -> String {
    let catalog = &ctx.catalogue;
    let mut out = String::from("\n材料编号：");
    for (i, s) in catalog.materials.iter().enumerate() {
        let _ = write!(out, "{i}{s} ");
    }
    out.push_str("\n可拼装原画 id 名称(宽x高)，背景透明：");
    for stamp in &catalog.stamps {
        let _ = write!(out, "{}{}({}x{}) ", stamp.id, stamp.name, stamp.w, stamp.h);
    }
    out
}
fn landscape(world: &Board, center: [i32; 2], extent: i32, detail: bool) -> String {
    let [x, z] = center;
    let span = extent.clamp(1, 23);
    let (x0, x1) = ((x - span).max(-24), (x + span).min(23));
    let mut out = format!("逐行 z 从小到大，行内 x={x0}..{x1}。");
    if detail {
        out.push_str("每格为 地面高度:材料:摆件:灯。");
    } else {
        out.push_str("~海水 .空洞 数字/字母为高度(0-9,A-N) ^负高干坑。");
    }
    for j in (z - span).max(-24)..=(z + span).min(23) {
        let _ = write!(out, "\n{j}|");
        for i in x0..=x1 {
            let k = at(i, j).unwrap();
            let h = world.top(k);
            if detail {
                let _ = write!(
                    out,
                    "{h}:{}:{}:{} ",
                    world.read(0, i, h, j),
                    world.items[k] % 1024,
                    world.lamps[k]
                );
            } else {
                out.push(if world.wet[k] != 0 && h < world.sky[2] {
                    '~'
                } else if h < -8 {
                    '.'
                } else if h < 0 {
                    '^'
                } else {
                    char::from_digit(h as u32, 36)
                        .unwrap_or('?')
                        .to_ascii_uppercase()
                });
            }
        }
    }
    out
}
// A layer map reports the material in the requested plane, including air.
fn slice_map(board: &Board, center: [i32; 2], radius: i32, y: i32) -> String {
    let [x, z] = center;
    let s = (x - radius).max(-24);
    let e = (x + radius).min(23);
    let mut map = format!("y={y}，行首为 z，按 x={s}..{e} 列材料，0 为空气。");
    for v in (z - radius).max(-24)..=(z + radius).min(23) {
        let _ = write!(map, "\n{v}|");
        for u in s..=e {
            let _ = write!(map, "{} ", board.read(0, u, y, v));
        }
    }
    map
}
// Reuse a full, tested sketch only if the artist requests it by name. The
// language model may inspect any example, edit it, or write a new program.
fn recommendation<'a>(text: &str, library: &'a [studio::Example]) -> Option<&'a studio::Example> {
    library
        .iter()
        .filter_map(|e| {
            let n = std::iter::once(&e.name)
                .chain(e.tags.iter())
                .filter(|name| name.chars().count() >= 2 && text.contains(name.as_str()))
                .map(|name| name.chars().count())
                .max()?;
            Some((n, e))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, e)| e)
}
fn example_source<'a>(catalogue: &'a studio::Catalog, key: &str) -> Option<&'a studio::Example> {
    catalogue.examples.iter().find(|e| e.name == key)
}
const CHECKS: &[&str] = &[
    "lightTest",
    "controller",
    "drive",
    "toggle",
    "walk",
    "checks",
    "shipTest",
    "watch",
    "playtest",
    "protect",
    "interactive",
    "medium",
];
#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Rework {
    name: String,
    request: String,
    reason: String,
    requirements: Value,
    #[serde(skip)]
    code: String,
    #[serde(skip)]
    slot: i32,
}
impl Rework {
    pub(super) fn recover(
        source: &str,
        slot: i32,
        paper: &str,
        pieces: &[project::Piece],
    ) -> Option<Self> {
        if source.is_empty()
            || source.len() > MAX_SOURCE
            || paper.is_empty()
            || paper.len() > 32 * 1024
        {
            return None;
        }
        let mut saved = serde_json::from_str::<Self>(paper).ok()?;
        if saved.name.chars().count() > 24
            || saved.request.chars().count() > 550
            || saved.reason.chars().count() > 640
        {
            return None;
        }
        if slot != -1 && !pieces.iter().any(|p| p.id as i32 == slot) {
            return None;
        }
        saved.code = source.to_string();
        saved.slot = slot;
        Some(saved)
    }
    fn summary(&self) -> Value {
        json!({"name":self.name,"request":self.request,"error":self.reason,"replace":self.slot})
    }
    fn read(&self) -> Value {
        let mut v = self.summary();
        v["source"] = json!(model_source(&self.code));
        v["requirements"] = self.requirements.clone();
        v
    }
}
// 连续返工失败后也保留会长刚刚说的新要求，原委托和最新改动共用信封限额。
fn updated_brief(previous: Option<&str>, letter: &str) -> String {
    let Some(old) = previous else {
        return letter.to_owned();
    };
    let next = letter.trim();
    if next.is_empty()
        || old.ends_with(next)
        || matches!(
            next,
            "接着修" | "接着修上次的试稿，保留原来的要求。" | "重试" | "继续"
        )
    {
        return old.to_owned();
    }
    let tail = next.chars().take(266).collect::<String>();
    let prefix = old
        .chars()
        .take(540 - tail.chars().count())
        .collect::<String>();
    format!("{prefix}。补充要求：{tail}")
}
pub(super) fn draft_note(name: &str, request: &str, reason: &str, goals: &Value) -> String {
    let mut requirements = json!({});
    for &k in CHECKS {
        if let Some(item) = goals.get(k) {
            requirements[k] = item.clone();
        }
    }
    if requirements.to_string().len() > 20 * 1024 {
        requirements = json!({})
    }
    serde_json::to_string(&Rework {
        name: shortened(name, 24),
        request: request.chars().take(550).collect(),
        reason: shortened(reason, 640),
        requirements,
        ..Default::default()
    })
    .unwrap_or_default()
}
// Keep the common prompt compact. Pages are authored with the game's
// catalogue, never loaded from user-supplied paths. A second letter can
// still find the right chapter by referring to its target or previous draft.
fn relevant_pages<'a>(guides: &'a [studio::Example], text: &str) -> Vec<&'a studio::Example> {
    let mut room = 18 * 1024;
    guides
        .iter()
        .filter(|g| {
            if g.source.len() > room || !g.tags.iter().any(|t| !t.is_empty() && text.contains(t)) {
                return false;
            }
            room -= g.source.len();
            true
        })
        .collect()
}
// Preserve the editable code around a locally imported bitmap, including the
// placement and callbacks below it. Expanding 96 full rows would otherwise
// hide those controls beyond the normal 4,000-character survey boundary.
const LOCAL_ROWS: &str = "// 此处保留本地像素行。用 changes 只改其他行，配色与轮廓可用 swatch 查。";
fn model_source(source: &str) -> std::borrow::Cow<'_, str> {
    if !source.contains("art_line(") {
        return std::borrow::Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len().min(4096));
    let mut folded = false;
    for line in source.split_inclusive('\n') {
        let row = line.trim();
        if row.starts_with("art_line(") && row.ends_with("\")") {
            if !folded {
                let _ = writeln!(out, "    {LOCAL_ROWS}");
            }
            folded = true;
        } else {
            folded = false;
            out.push_str(line);
        }
    }
    std::borrow::Cow::Owned(out)
}
fn survey(ctx: &Context) -> Value {
    let p = &ctx.project;
    let b = &p.board;
    let [x, z] = b.focus;
    let mut items = String::new();
    let mut count = 0;
    for k in 0..AREA {
        let (a, _, c) = coords(k * 32);
        if (b.items[k] > 0 || b.lamps[k] > 0)
            && count < 112
            && ((a - x).abs() + (c - z).abs() < 19 || k == p.focus as usize)
        {
            let _ = write!(items, "({a},{c})#{} ", b.items[k] % 1024);
            count += 1;
        }
    }
    let mut library = vec![];
    for piece in p
        .pieces
        .iter()
        .rev()
        .filter(|e| e.id == p.latest || e.id as i32 == p.target || e.id + 12 >= p.pieces.len())
    {
        let anchor = piece.focus;
        let mut desc = json!({"slot":piece.id,"name":piece.title,"active":piece.active,
            "focus":[anchor/48-24,anchor%48-24],"foundation":piece.footing,"region":piece.area,"gift":piece.gift,"intent":shortened(&piece.notes,84),"age":piece.tick});
        if piece.id == p.latest || p.target == piece.id as i32 {
            desc["activeActors"] = json!(
                p.players(piece.id as i32)
                    .iter()
                    .map(|(&id, &(pos, dress))| {
                        let (x, y, z) = coords(pos as usize);
                        json!({"key":id,"x":x,"y":y,"z":z,"picture":dress%1024})
                    })
                    .collect::<Vec<_>>()
            );
            let maker = piece.id as i32 + 1;
            let ownership = b
                .owners
                .iter()
                .filter(|&(_, id)| *id == maker)
                .take(64)
                .map(|(&k, _)| {
                    let (x, _, z) = coords(k * 32);
                    [x, b.read(61, x, 0, z), z, b.items[k] % 1024]
                })
                .collect::<Vec<_>>();
            desc["placedByThisWork"] = json!(ownership);
            if !b.fixtures.is_empty() {
                desc["fixtures_x_y_z_pic_lamp"] = json!(
                    b.fixtures
                        .iter()
                        .filter(|&(_, p)| p[2] == maker || p[3] == maker)
                        .take(64)
                        .map(|(&p, f)| {
                            let (x, y, z) = coords(p);
                            [x, y, z, f[0], f[1]]
                        })
                        .collect::<Vec<_>>()
                );
            }
            desc["pictureBindings"] = json!(p.bindings(piece.id as i32));
            desc["source"] = json!(model_source(&piece.source).chars().take(4000).collect::<String>());
        }
        library.push(desc);
    }
    let free: Vec<_> = (256..512)
        .filter(|k| !b.stamps.contains_key(k))
        .take(16)
        .collect();
    let mut assets = Vec::new();
    for (id, art) in b.stamps.range(256..) {
        if let Ok(im) = crate::thumbnail::decode(art) {
            assets.push(format!("{id}({}x{})", im.width(), im.height()));
        }
    }
    let book = &ctx.catalogue.examples;
    let manuals = &ctx.catalogue.guides;
    let mut query = ctx.request.clone();
    if let Some(draft) = &p.unfinished
        && ["继续", "接着", "再修", "重试", "试稿", "返工"]
            .iter()
            .any(|key| query.contains(key))
    {
        query.push_str(&draft.request);
        query.push_str(&draft.code);
    }
    if let Some(t) = p.pieces.iter().find(|t| t.id as i32 == p.target) {
        query.push_str(&t.source)
    }
    let pages = relevant_pages(manuals, &query);
    let sample =
        recommendation(&ctx.request, book).map(|e| json!({"blueprint":e.name,"code":e.source}));
    json!({"guideIndex":manuals.iter().map(|m| &m.name).collect::<Vec<_>>(),
        "guides":pages.iter().map(|m|json!({"name":m.name,"text":m.source})).collect::<Vec<_>>(),
        "blueprints":book.iter().map(|e|&e.name).collect::<Vec<_>>(),"reference":sample,"focus":b.focus,"marked":p.mark>=0,"region":p.region,"selectedCells":p.selection.len(),
        "pin":b.pin,"foundation":b.footing,"section":if b.footing.cap<23{Some(slice_map(b,b.focus,4,b.footing.cap))}else{None},
        "fixtures_x_y_z_pic_lamp":b.fixtures.iter().filter_map(|(&p,f)|{
            let (a,h,c)=coords(p);
            ((a-x).abs()+(c-z).abs()<12).then_some([a,h,c,f[0],f[1]])
        }).take(60).collect::<Vec<_>>(),
        "matchingStamps":motif_matches(ctx),"focusHeight":b.top(p.focus as usize),"focusProp":b.items[p.focus as usize]%1024,
        "alice":[b.signs[7],b.signs[8]],"snowCover":b.signs[0],"hour":b.sky[0],"minute":b.minute,"day":b.day,"cursor":b.hand,"weather":b.sky[1],"sea":b.sky[2],"map":landscape(b,b.focus,13,false),
        "newMaterials":b.masonry,"placed":items,"freeArtIds":free,"custom":assets,"nearbyCode":library,"latestSlot":p.latest,"editSlot":p.target,
        "periodInQuarterSeconds":proof::period(&ctx.request),
        "unfinished":p.unfinished.as_ref().map(Rework::summary),
        "spaceForNewWork":ctx.slot>=0,"previous":p.conversation,"request":ctx.request})
}

fn number(v: &Value, field: &str, default: i32) -> i32 {
    v[field]
        .as_i64()
        .and_then(|v| v.try_into().ok())
        .unwrap_or(default)
}
fn string<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or("")
}
fn inspect(ctx: &Context, ask: &Value) -> Value {
    let b = &ctx.project.board;
    match string(ask, "tool") {
        "read" => {
            if ask["draft"] == true {
                return ctx
                    .project
                    .unfinished
                    .as_ref()
                    .map(Rework::read)
                    .unwrap_or_else(|| json!({"error":"没有上封试稿"}));
            }
            if let Some(name) = ask["guide"].as_str() {
                return ctx
                    .catalogue
                    .guides
                    .iter()
                    .find(|g| g.name == name)
                    .map(|g| json!({"name":g.name,"text":g.source}))
                    .unwrap_or_else(
                        || json!({"error":"没有这一页。请按 guideIndex 中的名称读取。"}),
                    );
            }
            if let Some(blueprint) = ask["blueprint"].as_str() {
                return example_source(&ctx.catalogue, blueprint)
                    .map(|e| json!({"blueprint":e.name,"source":e.source}))
                    .unwrap_or_else(|| json!({"error":"没有这张图纸，检查 blueprints 中的名称"}));
            }
            let slot = number(ask, "slot", ctx.project.latest as i32);
            let Some(p) = ctx.project.pieces.iter().find(|p| p.id as i32 == slot) else {
                return json!({"error":"没有这份源稿"});
            };
            json!({"slot":p.id,"name":p.title,"source":model_source(&p.source),"age":p.tick,"active":p.active})
        }
        "swatch" => {
            let id = number(ask, "id", -1);
            let Some(img) = b
                .stamps
                .get(&id)
                .and_then(|s| crate::thumbnail::decode(s).ok())
            else {
                return json!({"error":"没有这张画"});
            };
            let im = img.to_rgba8();
            let mut colors = std::collections::BTreeMap::<[u8; 4], usize>::new();
            for color in im.pixels() {
                if color[3] > 0 {
                    *colors.entry(color.0).or_default() += 1;
                }
            }
            let mut by_count: Vec<_> = colors.into_iter().collect();
            by_count.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            let mut rows = vec![];
            let step = im.width().max(im.height()).div_ceil(36) as usize;
            let tones: Vec<_> = by_count
                .iter()
                .take(12)
                .map(|(p, _)| [p[0], p[1], p[2]])
                .collect();
            for y in (0..im.height()).step_by(step) {
                let mut pixels = String::new();
                for x in (0..im.width()).step_by(step) {
                    let p = im.get_pixel(x, y);
                    let ix = tones.iter().position(|s| *s == [p[0], p[1], p[2]]);
                    pixels.push(if p[3] == 0 {
                        '.'
                    } else if let Some(i) = ix {
                        char::from_digit(i as u32, 16).unwrap()
                    } else {
                        '+'
                    });
                }
                rows.push(pixels);
            }
            json!({"id":id,"w":im.width(),"h":im.height(),"paletteRGB":tones,"step":step,"grid":rows})
        }
        _ => {
            let x = number(ask, "x", b.focus[0]).clamp(-24, 23);
            let z = number(ask, "z", b.focus[1]).clamp(-24, 23);
            let map = landscape(b, [x, z], number(ask, "radius", 3).clamp(1, 7), true);
            let column: Vec<_> = (-8..=23).map(|y| b.read(0, x, y, z)).collect();
            let y = number(ask, "y", b.footing.cap).clamp(-8, 23);
            let layer = if y < 23 || ask.get("y").is_some() {
                Some(slice_map(
                    b,
                    [x, z],
                    number(ask, "radius", 3).clamp(1, 7),
                    y,
                ))
            } else {
                None
            };
            json!({"map":map,"x":x,"z":z,"column_from_y_minus_8":column,"wet":b.read(9,x,0,z),
                "section":layer,"propY":b.read(61,x,0,z),"visibleTop":b.read(55,x,y,z)})
        }
    }
}
// Surface only visible craft progress. Never forward the raw provider response,
// model diagnostics, or private deliberation to the player.
fn first_line(fragment: &str) -> Option<String> {
    let (_, part) = fragment.split_once("\"line\"")?;
    let part = part.trim_start().strip_prefix(':')?.trim_start();
    let mut decoder = serde_json::Deserializer::from_str(part);
    let line = String::deserialize(&mut decoder).ok()?;
    let text = shortened(&line, 34);
    (!text.is_empty()).then_some(text)
}
// Only surface references to public catalogue numbers in the output code.
// The player never receives a partial provider message or executable fragment.
fn collect_motifs(fragment: &str, seen: &mut std::collections::BTreeSet<i32>) -> Vec<i32> {
    let mut art = Vec::new();
    for (op, offset, n) in [
        ("stamp(", 0, 1),
        ("decal(", 0, 1),
        ("fit(", 0, 1),
        ("enlarge(", 0, 1),
        ("crop(", 0, 1),
        ("dyed(", 1, 1),
        ("costume(", 1, 4),
        ("plant(", 2, 1),
        ("place(", 3, 1),
        ("actor(", 4, 1),
        ("furnish(", 3, 1),
    ] {
        for (_, tail) in fragment
            .match_indices(op)
            .map(|(i, op)| (i, &fragment[i + op.len()..]))
        {
            let Some((args, _)) = tail.split_once(')') else {
                continue;
            };
            if args.contains('(') {
                continue;
            }
            for a in args.split(',').skip(offset).take(n) {
                if let Ok(id) = a.trim().parse::<i32>()
                    && (1..=255).contains(&id)
                    && seen.len() < 12
                    && seen.insert(id)
                {
                    art.push(id);
                }
            }
        }
    }
    art
}
fn ask_flash(ctx: &Context, messages: &[Value]) -> Result<String, String> {
    let net = ctx.network.as_ref().ok_or("现在没有接通工坊。")?;
    if ctx.cancelled() {
        return Err("已停止".into());
    }
    let secret = fs::read_to_string(&net.key).map_err(|_| "没有读到本机的创作凭据。")?;
    let key = secret.trim();
    if key.is_empty() || key.len() > 256 || !key.is_ascii() || key.bytes().any(|b| b <= 32) {
        return Err("本机的创作凭据格式不对。".into());
    }
    let payload = json!({"model":"deepseek-flash","thinking":{"type":"disabled"},"stream":true,
        "response_format":{"type":"json_object"},"messages":messages,"max_tokens":4352,"temperature":0.52});
    let mut response = net
        .http
        .post("https://api.deepseek.com/chat/completions")
        .header("Authorization", format!("Bearer {key}"))
        .send_json(&payload)
        .map_err(|e| match e {
            ureq::Error::StatusCode(401 | 403) => "创作凭据没有通过验证。图纸和手作仍可用。",
            ureq::Error::StatusCode(402) => "创作账户余额不足。图纸和手作仍可用。",
            ureq::Error::StatusCode(429) => "工坊有点挤，稍等片刻再寄一次吧。",
            _ => "没接通创作工坊。信留着了，稍后可以重试。",
        })?;
    if !response.status().is_success() {
        return Err("工坊暂时没有回信。".into());
    }
    let mut text = String::new();
    let mut spoke = false;
    let mut seen = std::collections::BTreeSet::new();
    let mut pencil = sketch::Live::default();
    let mut motifs = std::collections::BTreeSet::new();
    let mut truncated = false;
    let reader = BufReader::new(response.body_mut().with_config().limit(2_500_000).reader());

    for line in reader.lines() {
        if ctx.cancelled() {
            return Err("已停止".into());
        }
        let line = line.map_err(|_| "信在途中断了，原稿还在。")?;
        let Some(row) = line.strip_prefix("data:") else {
            continue;
        };
        if row.trim() == "[DONE]" {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(row) else {
            continue;
        };
        let entry = &v["choices"][0];
        if entry["finish_reason"] == "length" {
            truncated = true;
        }
        let delta = entry["delta"]["content"].as_str().unwrap_or("");
        if delta.is_empty() {
            continue;
        }
        text.push_str(delta);
        if text.len() > 72 * 1024 {
            return Err("收到的作品太大了，试着分两步来。".into());
        }
        if !spoke && let Some(message) = first_line(&text) {
            ctx.stage(2, message);
            spoke = true;
        }
        let start = text.floor_char_boundary(text.len().saturating_sub(delta.len() + 32));
        let tail = &text[start..];
        if (delta.contains('n') || delta.contains('}')) && text.contains("\"code\"") {
            pencil.feed(ctx, &text);
        }
        if delta.contains(')') && text.contains(r#""code""#) {
            let from = text.floor_char_boundary(text.len().saturating_sub(delta.len() + 190));
            for id in collect_motifs(&text[from..], &mut motifs) {
                if ctx.catalogue.stamps.iter().any(|p| p.id == id) {
                    let _ = ctx.send.send(Status::Motif(id));
                }
            }
        }
        for (i, (word, hint)) in [
            ("dyed(", "给手绘原件换颜色"),
            ("wash(", "给刚拼好的画配色"),
            ("reclaim(", "在分辨哪些东西可以收回"),
            ("stamp(", "正在拼手绘零件"),
            ("canvas(", "展开新的点阵画布"),
            ("shape(", "正沿着外形勾像素轮廓"),
            ("outline(", "给画好的边缘收一圈线"),
            ("fn update(", "给它写会自己运转的规则"),
            ("fn action(", "在设计点击后的反应"),
            ("fn build(", "开始写造物程序"),
            ("actor(", "在排角色的位置和动作"),
            ("score(", "在做可以互动的计分牌"),
            ("fn verify", "给作品写自检"),
            ("tile_art(", "在给新方块挑底纹"),
            ("decal(", "把画册里的图案印上去"),
            ("hatch(", "在一像素一像素铺斜纹"),
            ("mold(", "正给原地形拓一张立体底稿"),
            ("imprint(", "在看新位置放不放得下"),
            ("demolish(", "核对要挖走的这片范围"),
            ("material(", "把新砖放进你的工具箱"),
            ("fn revise(", "在原稿上保留进度再改"),
            ("fn on_pad(", "在试着接上方向键"),
            ("fn on_edit(", "在写你动手时会发生的事"),
            ("furnish(", "给这一层布置陈设"),
            ("illuminate(", "在给每层接灯"),
            ("level_site(", "修平地基，收好地上的摆件"),
            ("arch_cut(", "凿门洞，给拱顶留好支撑"),
            ("wall_ring(", "量好四边，留出中庭"),
            ("spire_roof(", "从屋檐一层层铺到尖顶"),
            ("lay_panel(", "在拼接能翻动的板面"),
            ("pivot_panel(", "给转轴留出活动的空间"),
            ("fill(", "圈出准备动土的地方"),
            ("spring(", "在接活水的源头"),
            ("gift(", "在装配你能亲手使用的工具"),
            ("fn on_use(", "在写落笔和拖动时的反应"),
        ]
        .iter()
        .enumerate()
        {
            if tail.contains(word) && seen.insert(i) {
                ctx.stage(2, *hint);
            }
        }
    }
    if truncated {
        return Ok(String::from("{\"error\":\"代码太长，写一版更精简的\"}"));
    }
    if text.is_empty() {
        return Err("收到了空白回信，请再试一次。".into());
    }
    Ok(text)
}
// Only repair generated drafts, never silently rewrite a player's source.
// Fix an immutable local when the compiler points to a write in this scope.
// Keep literals and comments byte-for-byte intact, then run the full trial.
fn repair_let(code: &str, errors: &str) -> Option<String> {
    let tokens = faux::lexer::lex(code).ok()?;
    let mut repairs = std::collections::BTreeSet::new();
    for err in errors
        .lines()
        .filter(|l| l.contains("左边不是一个可写的位置"))
    {
        let mut fields = err.split_whitespace();
        let line = fields.nth(1)?.parse::<u32>().ok()?;
        let col = fields.nth(2)?.parse::<u32>().ok()?;
        let at = tokens
            .iter()
            .position(|t| t.pos.line == line && t.pos.col >= col)?;
        let op = (0..tokens.len())
            .filter(|&i| {
                tokens[i].pos.line == line
                    && matches!(
                        tokens[i].tok,
                        Tok::Sym("=" | "+=" | "-=" | "*=" | "/=" | "%=")
                    )
            })
            .min_by_key(|i| i.abs_diff(at))?;
        let mut begin = op;
        while begin > 0
            && tokens[begin - 1].pos.line == line
            && !matches!(tokens[begin - 1].tok, Tok::Sym("{" | "}" | ";"))
        {
            begin -= 1;
        }
        let Tok::Ident(name) = &tokens[begin].tok else {
            continue;
        };
        let mut depth = 0;
        for i in (0..begin).rev() {
            match &tokens[i].tok {
                Tok::Ident(s) if s == "fn" => break,
                Tok::Sym("}") => depth += 1,
                Tok::Sym("{") => depth = (depth - 1).max(0),
                Tok::Ident(s)
                    if depth == 0
                        && matches!(s.as_str(), "alias" | "let" | "var")
                        && matches!(&tokens[i+1].tok,Tok::Ident(id) if id==name) =>
                {
                    if s != "let" {
                        break;
                    }
                    let resource = matches!(tokens.get(i + 2)?.tok, Tok::Sym("="))
                        && matches!(&tokens.get(i+3)?.tok,Tok::Ident(n)if n=="world")
                        && matches!(tokens.get(i + 4)?.tok, Tok::Sym("."))
                        && matches!(tokens.get(i + 6)?.tok, Tok::Newline | Tok::Sym(";" | "}"));
                    let pos = tokens[i].pos;
                    let offset = code
                        .split_inclusive('\n')
                        .take(pos.line.saturating_sub(1) as usize)
                        .map(str::len)
                        .sum::<usize>();
                    let byte = offset
                        + code[offset..]
                            .char_indices()
                            .nth(pos.col.saturating_sub(1) as usize)?
                            .0;
                    if code.get(byte..byte + 3) == Some("let") {
                        repairs.insert((byte, resource));
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    if repairs.is_empty() {
        return None;
    }
    let mut edited = code.to_string();
    for (i, resource) in repairs.into_iter().rev() {
        edited.replace_range(i..i + 3, if resource { "alias" } else { "var" });
    }
    Some(edited)
}
// Recognise only a self-contained, literal assembly. Never alter a
// hand-authored blueprint or move other marks on the same canvas.
fn repair_outfit(code: &str, catalogue: &studio::Catalog) -> Option<String> {
    fn args<'a>(line: &'a str, op: &str) -> Option<Vec<&'a str>> {
        let raw = line
            .trim()
            .strip_prefix(op)?
            .trim_start()
            .strip_prefix('(')?
            .strip_suffix(')')?;
        Some(raw.split(',').map(str::trim).collect())
    }
    let lines = code.lines().collect::<Vec<_>>();
    let mut result = vec![];
    let mut i = 0;
    let mut touched = false;
    while i < lines.len() {
        let first = lines[i];
        result.push(first.to_string());
        i += 1;
        let Some(paper) = args(first, "canvas") else {
            continue;
        };
        if paper.len() != 3
            || paper[0].is_empty()
            || !paper[0]
                .chars()
                .all(|c| c == '_' || c.is_ascii_alphanumeric())
        {
            continue;
        }
        let mut j = i;
        let (mut base, mut hat, mut wing, mut pair) = (0, 0, 0, 0);
        let mut ok = true;
        while j < lines.len() {
            let Some(p) = args(lines[j], "stamp") else {
                break;
            };
            if !(3..=4).contains(&p.len())
                || p[1].parse::<i32>().is_err()
                || p[2].parse::<i32>().is_err()
                || (p.len() == 4 && !matches!(p[3], "true" | "false"))
            {
                ok = false;
                break;
            }
            let Some(id) = p[0]
                .parse::<i32>()
                .ok()
                .and_then(|id| catalogue.stamps.iter().find(|s| s.id == id))
            else {
                ok = false;
                break;
            };
            if id.eyes.is_some() && base == 0 && !p.contains(&"true") {
                base = id.id;
            } else if id.hat && hat == 0 {
                hat = id.id;
            } else if id.wing && (wing == 0 || wing == id.id) {
                wing = id.id;
                pair += 1;
            } else {
                ok = false;
                break;
            }
            j += 1;
        }
        if !ok || j == i || base == 0 || (hat == 0 && wing == 0) || !(pair == 0 || pair == 2) {
            continue;
        }
        let terminal = lines.get(j).map_or("", |s| s.trim_start());
        if ![
            "actor(",
            "plant(",
            "place(",
            "note(",
            "}",
            "pulse_every(",
            "step(",
            "canvas(",
        ]
        .iter()
        .any(|s| terminal.starts_with(s))
        {
            continue;
        }
        result.pop();
        let indent = &first[..first.len() - first.trim_start().len()];
        result.push(format!(
            "{indent}costume({},{base},{hat},0,{wing})",
            paper[0]
        ));
        i = j;
        touched = true;
    }
    touched.then(|| result.join("\n"))
}
fn request(ctx: &Context) -> Result<Status, String> {
    let net = ctx.network.as_ref().ok_or("未联网")?;
    ctx.stage(1, "在看岛上的地形和已有作品");
    let _guard = net.running.lock().unwrap_or_else(|e| e.into_inner());
    let mut research = search::Research::default();
    let can_search = search::enabled(&ctx.request);
    let wants_search = can_search && search::required(&ctx.request);
    let rules = if can_search {
        search::RULES
    } else {
        "\n本信不开放 search，不可联网查资料，也不要声称做过查询。"
    };
    let mut messages = vec![
        json!({"role":"system","content":format!("{}{}{}",net.prompt,reference(ctx),rules)}),
        json!({"role":"user","content":survey(ctx).to_string()}),
    ];
    if wants_search {
        messages.push(json!({"role":"user","content":"会长明确要求联网检索。先用 search 查本次信中的公开主题词，再按原要求回答或动手。没有明确的公开主题就用 talk 询问。"}));
    }
    let mut last = String::new();
    let mut reads = 0;
    let mut candidate: Option<Draft> = None;
    if ctx.slot < 0 {
        messages.push(json!({"role":"user","content":"岛上已有 128 件作品。可以交谈，可以按要求指定 replace 改原作。要另做新作品时请用 talk 提示在手记里打开一篇原稿点归档，不要擅自替换其他作品。"}));
    }
    let mut previous: Option<(i32, String, String)> = None;
    let mut raw_draft = String::new();
    let mut original_request = None;
    let mut read_draft = false;
    let mut goals = Value::Null;
    for turn in 0..4 {
        if ctx.cancelled() {
            return Err("已停止".into());
        }
        if turn == 3 {
            messages.push(json!({"role":"user","content":"最后一轮，不再允许 search、look、read、swatch、try。请用 make 修好并交付，或直接 keep 已通过的 try。可直接使用匹配要求的 blueprint 加 changes。"}));
        }
        let response = match ask_flash(ctx, &messages) {
            Ok(r) => r,
            Err(e) if previous.is_some() => {
                last = e;
                break;
            }
            Err(e) => return Err(e),
        };
        let raw = response
            .trim()
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim();
        let v = serde_json::from_str::<Value>(raw).unwrap_or(Value::Null);
        let kind = string(&v, "tool");
        let report = string(&v, "report");
        messages.push(json!({"role":"assistant","content":response}));
        if kind == "search" {
            if turn == 3 {
                if previous.is_some() { break; }
                return Ok(Status::Speak("这封信没查完，能再告诉我一次要查的名字吗？".into()));
            }
            let evidence = research.consult(ctx, string(&v, "query"));
            messages.push(json!({"role":"user","content":evidence}));
            continue;
        }
        if wants_search && !research.attempted && turn == 0 {
            messages.push(json!({"role":"user","content":"还没有进行实际查询，上一条没有执行。若信中有明确的公开主题，先用 search，只有主题不明或需要会长提供原图时才用 talk。"}));
            continue;
        }
        if kind == "talk" && !report.is_empty() {
            return Ok(Status::Speak(research.reply(report)));
        }
        if wants_search && !research.attempted {
            return Ok(Status::Speak("还没查到资料。请在信里写清要查的事物名称吧。".into()));
        }
        if matches!(kind, "read" | "look" | "swatch") && reads < 2 && turn < 3 {
            if kind == "read" && v["draft"] == true && ctx.project.unfinished.is_some() {
                read_draft = true;
            }
            ctx.stage(
                1,
                match kind {
                    "read" if v["draft"] == true => "我去取上回的试稿和报错。",
                    "read" => "找到了上一次的源稿",
                    "swatch" => "在量原画的尺寸和颜色",
                    _ => "正在逐格核对这块地方",
                },
            );
            reads += 1;
            messages.push(json!({"role":"user","content":format!("工具实测结果 {}，拿到数据后尽快 make。",inspect(ctx,&v))}));
            continue;
        }
        if kind == "keep"
            && let Some(mut success) = candidate.take()
        {
            if !report.is_empty() {
                success.report = shortened(report, 94);
            }
            research.cite(&mut success);
            ctx.stage(4, "复核好啦，就用这份原稿。");
            return Ok(Status::Complete(success));
        }
        candidate = None;
        let input = string(&v, "code")
            .trim()
            .trim_start_matches("```faux")
            .trim_end_matches("```")
            .trim();
        let input = if input.contains('\n') {
            input.to_owned()
        } else {
            input.replace("\\n", "\n")
        };
        let slot = number(&v, "replace", -1);
        let slot = if slot >= 0 && ctx.project.pieces.iter().any(|p| p.id == slot as usize) {
            slot
        } else {
            ctx.slot
        };
        let patching = v["changes"].is_array();
        // 取回退稿后即使对方交来一份完整的新源码，也要按原委托重新试验。
        let from_previous =
            read_draft && string(&v, "blueprint").is_empty() && string(&v, "base").is_empty();
        let prior =
            (patching || !input.is_empty()) && (string(&v, "base") == "draft" || from_previous);
        if !prior && !string(&v, "blueprint").is_empty() {
            read_draft = false;
        }
        if prior
            && previous.is_none()
            && let Some(m) = &ctx.project.unfinished
        {
            let target = if m.slot >= 0 { m.slot } else { ctx.slot };
            previous = Some((target, m.name.clone(), m.code.clone()));
            raw_draft = m.code.clone();
            goals = m.requirements.clone();
            original_request = Some(m.request.clone());
            ctx.stage(2, "接着上封试稿修，原来的要求也一起再验。");
        }
        if !prior && !input.is_empty() {
            original_request = None;
        }
        let slot = if prior {
            previous.as_ref().map_or(slot, |q| q.0)
        } else {
            slot
        };
        let part = ctx.project.pieces.iter().find(|p| p.id as i32 == slot);
        let template = string(&v, "blueprint");
        let drawing = example_source(&ctx.catalogue, template);
        let from_book = !prior && !template.is_empty() && (patching || input.is_empty());
        if from_book && let Some(e) = drawing {
            ctx.stage(2, format!("翻出「{}」的图纸，核对需要改的地方。", e.name));
            for id in collect_motifs(&e.source, &mut Default::default()) {
                if ctx.catalogue.pictures.contains_key(&id) {
                    let _ = ctx.send.send(Status::Motif(id));
                }
            }
        }
        let fallback = if from_book {
            drawing.map(|e| e.name.as_str())
        } else if prior {
            previous.as_ref().map(|p| p.1.as_str())
        } else {
            part.map(|p| p.title.as_str())
        };
        let title = match string(&v, "name") {
            "" => fallback.unwrap_or("岛上的小发明"),
            s => s,
        }
        .to_owned();
        let name = title.as_str();
        let source = if patching {
            let original = if prior {
                previous.as_ref().map(|p| p.2.as_str())
            } else if from_book {
                drawing.map(|e| e.source.as_str())
            } else {
                part.map(|p| p.source.as_str())
            };
            ctx.stage(2, "只改动相关的几处，再试一遍。");
            original
                .ok_or_else(|| "没有找到基础原稿，请明确 replace 或给完整 code。".to_string())
                .and_then(|src| {
                    bench::patch(src, &v["changes"]).or_else(|reason| {
                        if prior && raw_draft != src {
                            bench::patch(&raw_draft, &v["changes"])
                        } else {
                            Err(reason)
                        }
                    })
                })
        } else if from_book {
            drawing
                .map(|e| e.source.clone())
                .ok_or_else(|| "未找到指定的蓝图，请检查 blueprints 中的名字。".to_string())
        } else {
            Ok(input)
        };
        if turn == 3 && matches!(kind, "read" | "swatch" | "look") && !last.is_empty() {
            break;
        }
        let source = source.and_then(|code| {
            if code.contains(LOCAL_ROWS) {
                Err("原图的像素行只在本地保留。请在原作品上用 replace 和 changes 修改可见的其他行，不能把折叠注释作为 code。".to_string())
            } else {
                Ok(code)
            }
        });
        let check = if let Err(e) = source {
            Err(e)
        } else if let Ok(code) = source
            && !code.is_empty()
            && matches!(kind, "make" | "try")
        {
            raw_draft = code.clone();
            // The previous draft's tests still apply after a small change.
            // A new script starts a fresh contract. Never inherit the tool or code.
            let mut trial = v.clone();
            // Only the host can attest to a real lookup, even after a retry.
            trial["_referenceVerified"] = json!(research.verified());
            if prior {
                for &key in CHECKS {
                    if trial.get(key).is_none()
                        && let Some(value) = goals.get(key)
                    {
                        trial[key] = value.clone();
                    }
                }
            }
            goals = trial;
            previous = Some((slot, name.to_string(), code.clone()));
            let mut source = code;
            let continued = original_request.as_ref().map(|old| Context {
                request: format!("{old}。后续来信：{}", ctx.request),
                ..ctx.clone()
            });
            let author = continued.as_ref().unwrap_or(ctx);
            let mut attempt = prove(author, slot, name, &source, report, Some(&goals));
            for _ in 0..2 {
                let Err(reason) = &attempt else { break };
                let (edit, line) = if reason.contains("左边不是一个可写的位置") {
                    (repair_let(&source, reason), "有个变量没法更新，改完再试。")
                } else if reason.starts_with("头饰") || reason.starts_with("翅膀") {
                    (
                        repair_outfit(&source, &ctx.catalogue),
                        if reason.starts_with("头饰") {
                            "眼睛挡住了，我把帽子往上挪。"
                        } else {
                            "把翅膀往外挪，露出白羽毛。"
                        },
                    )
                } else {
                    break;
                };
                let Some(edited) = edit else { break };
                ctx.stage(5, line);
                previous = Some((slot, name.to_string(), edited.clone()));
                source = edited;
                attempt = prove(author, slot, name, &source, report, Some(&goals));
            }
            attempt
        } else {
            Err("没有可执行的代码。请用一份简短、完整的 JSON 交付 code 或用 talk 回应。".into())
        };
        match check {
            Ok(mut d) => {
                let changed = d
                    .work
                    .effects
                    .iter()
                    .any(|e| !matches!(e.k.as_str(), "step" | "say" | "value"));
                if changed
                    || d.work.interval > 0
                    || d.work.has_touch
                    || d.work.has_pad
                    || d.work.has_edit
                    || d.work.gift.is_some()
                {
                    if kind == "try" && turn < 3 {
                        ctx.stage(4, "试完啦，核对一下结果。");
                        previous = Some((d.slot, d.title.clone(), d.code.clone()));
                        messages.push(json!({"role":"user","content":format!("草稿通过。实测记录 {}。符合要求就用 keep 交付，否则用 base=draft 和 changes 改好后 make。",d.notes)}));
                        candidate = Some(d);
                        continue;
                    }
                    if kind == "make" {
                        research.cite(&mut d);
                        return Ok(Status::Complete(d));
                    }
                    return Err("试做完成了，还没收到交付决定。".into());
                }
                last = "检查后岛屿没有任何变化，请重新核对位置或判断是否已完成。".into();
            }
            Err(e) => last = e,
        }
        if turn < 3 {
            let info = if last.contains("第二次点击后") {
                "来回拨了两次，有几块没归位。"
            } else if last.contains("第二次点开关") {
                "第一次能动，第二次卡住了。"
            } else if last.contains("计分牌") || last.contains("点击时") {
                "戳了一轮没按预想计分，改一下。"
            } else if last.contains("四分之一秒") || last.contains("秒，角色") {
                "动作时机不对，再调一次。"
            } else if last.starts_with("翅膀") {
                "羽毛被挡住了，我把两边往外挪。"
            } else if last.contains("遮住了") {
                "糟糕，挡住眼睛了。把头饰抬高些。"
            } else if last.contains("没有出现") {
                "有个角色没出场，我检查一下。"
            } else if last.contains("点中") {
                "点不到目标，我把它做大点。"
            } else if last.contains("工具的图标") {
                "笔和图案用混了，我给它们换两张画纸。"
            } else if last.contains("误删") {
                "擦掉了不该动的东西，重新分一下归属。"
            } else if last.contains("多出来的参数") || last.contains("缺少参数") {
                "调用的参数不对，我核一下工具用法。"
            } else if last.contains("越界") {
                "量错边界了，换个落点。"
            } else if last.contains("邮船") {
                "邮船经过时没反应，我去调一下。"
            } else if last.contains("通路被挡") || last.contains("实心地板") {
                "这段路还走不通，我来修一下。"
            } else if last.contains("开关下方") {
                "开关的高度不对，我来量一下。"
            } else if last.contains("材料没有改变") {
                "转轴和板面得分开查，再试一次。"
            } else if last.contains("最近实测") {
                "我去对照原稿，看看这格实际放了什么。"
            } else if last.contains("verify_edit") {
                "放回去和挖掉得分开验，我再试一轮。"
            } else if last.contains("搁浅") {
                "船搁浅了，我另找一条航线。"
            } else {
                "试做发现问题，我改好再试一次。"
            };
            ctx.stage(5, info);
            messages.push(json!({"role":"user","content":format!("这次没有上岛，沙盒诊断：{}。行号已按原稿标注。请对照委托和实测修复。若自检选错格，将条件移到正确的格子，保留必要验收。返回 make JSON。小修可指定 base=draft 并精确替换 changes，原稿不明确时发送完整 code。最后一轮必须 make。",shortened(&last,640))}));
        }
    }
    if let Some((slot, name, code)) = previous
        && !code.is_empty()
        && code.len() <= MAX_SOURCE
    {
        let target = if ctx.project.pieces.iter().any(|p| p.id as i32 == slot) {
            slot
        } else {
            -1
        };
        let paper = draft_note(
            &name,
            &updated_brief(original_request.as_deref(), &ctx.request),
            &last,
            &goals,
        );
        let _ = ctx.send.send(Status::Unfinished(code, target, paper));
    }
    Err(format!("试做没通过，岛还是原样。{}", shortened(&last, 76)))
}

#[cfg(test)]
mod repair_tests {
    use super::*;
    #[test]
    fn imported_rows_stay_local_and_the_callback_stays_editable() {
        let img = image::RgbaImage::from_pixel(96,96,image::Rgba([1,2,3,255]));
        let art = crate::visual::indexed(&img,96,64).unwrap();
        let src = art.manuscript()+"fn action(){hop(0,0)}";
        assert!(src.len()>9000);
        let code = model_source(&src);
        assert!(code.len()<500 && !code.contains("00000000"));
        assert!(code.contains("plant(") && code.contains("fn action()"));
        let patch = json!([{"old":"hop(0,0)","new":"hop(0,0,3)"}]);
        assert_eq!(bench::patch(&src,&patch).unwrap(),art.manuscript()+"fn action(){hop(0,0,3)}");
    }
    #[test]
    fn assigning_the_same_value_is_not_click_feedback() {
        let mut job=Job{code:"resource lamp_test{on:bool}\nfn build(){}\nfn action(){world.lamp_test.on=touched_x()==1}".into(),..Job::default()};
        job.state = evaluate(job.clone()).unwrap().state;
        job.mode = 2;
        job.world.touch = Some([0, 0]);
        let no = evaluate(job.clone()).unwrap();
        assert_ne!(no.state, job.state);
        assert!(!observable_state_change(&job.state, &no.state));
        job.world.touch = Some([1, 0]);
        let yes = evaluate(job.clone()).unwrap();
        assert!(observable_state_change(&job.state, &yes.state));
    }
    #[test]
    fn instructions_are_retrieved_by_task_and_capped() {
        let pages: Vec<studio::Example> = serde_json::from_value(json!([
            {"name":"船","source":"water","tags":["海上","sail_x("]},
            {"name":"房间","source":"brick","tags":["阁楼","砌墙"]},
            {"name":"超限","source":"x".repeat(19000),"tags":["海上"]}
        ]))
        .unwrap();
        assert_eq!(
            relevant_pages(&pages, "海上船屋的阁楼")
                .iter()
                .map(|e| &e.name)
                .collect::<Vec<_>>(),
            vec!["船", "房间"]
        );
        assert_eq!(relevant_pages(&pages, "sail_x(0)")[0].name, "船");
        assert!(relevant_pages(&pages, "小碗").is_empty());
    }
    #[test]
    fn failed_letter_can_continue_without_overwriting_a_new_neighbour() {
        let code = "fn build(){put(2,1,2,6)}";
        let paper = draft_note(
            "落灯",
            "造架灯",
            "还没有光",
            &json!({"code":"ignored","shipTest":true,"checks":[{"event":"tap"}],"base":"ignored"}),
        );
        assert!(!paper.contains("ignored"));
        let pending = Rework::recover(code, -1, &paper, &[]).unwrap();
        assert!(pending.summary().get("source").is_none());
        assert_eq!(pending.read()["source"], code);
        assert_eq!(pending.requirements["shipTest"], true);
        assert_eq!(pending.read()["replace"], -1);
        assert!(Rework::recover(code, 7, &paper, &[]).is_none());
        assert!(
            Rework::recover(
                code,
                7,
                &paper,
                &[project::Piece {
                    id: 7,
                    ..Default::default()
                }]
            )
            .is_some()
        );
        assert!(Rework::recover(code, -1, "broken", &[]).is_none());
    }
    #[test]
    fn rework_keeps_later_directions_when_another_trial_fails() {
        let mut text = updated_brief(Some("在桥边点一盏灯"), "接着修，要紫色的光");
        let first = text.clone();
        for word in ["接着修", "继续", "接着修，要紫色的光"] {
            text = updated_brief(Some(&text), word);
        }
        assert_eq!(text, first);
        let contract = json!({"toggle":{"at":[2,2,6],"block":[1,1,5]}});
        let paper = draft_note("桥", &text, "没复位", &contract);
        let saved = Rework::recover("fn build(){put(1,1,5,6)}", -1, &paper, &[]).unwrap();
        assert!(saved.request.starts_with("在桥边") && saved.request.ends_with("紫色的光"));
        assert_eq!(saved.requirements, contract);
        let more = updated_brief(Some(&"甲".repeat(550)), &"乙".repeat(550));
        assert!(more.starts_with('甲') && more.ends_with('乙') && more.chars().count() <= 550);
    }
    #[test]
    fn can_reseat_a_pair_of_hidden_wings() {
        let catalog: studio::Catalog = serde_json::from_value(json!({
            "materials":[],
            "stamps":[
                {"id":133,"name":"龙","eyes":[9,10,19,13],"w":28,"h":31,"path":""},
                {"id":131,"name":"冠","hat":true,"w":21,"h":17,"path":""},
                {"id":63,"name":"翼","wing":true,"w":15,"h":14,"path":""}
            ]
        }))
        .unwrap();
        let prior = "fn build(){\n    canvas(256,34,42)\n    stamp(63,3,10)\n    stamp(63,16,10,true)\n    stamp(133,3,8)\n    stamp(131,7,0)\n    actor(0,0,3,0,256)\n}";
        let expected = "fn build(){\n    costume(256,133,131,0,63)\n    actor(0,0,3,0,256)\n}";
        assert_eq!(repair_outfit(prior, &catalog).unwrap(), expected);
        let complex = prior.replace("actor(", "pixel(12,3,0)\n    actor(");
        assert!(repair_outfit(&complex, &catalog).is_none());
    }
    #[test]
    fn only_repairs_correct_local() {
        let raw = "fn build(){\n let a=3\n let text=\"let a=3\"\n if a>2 {a+=1}\n}";
        let fixed = repair_let(raw, &compile(raw).err().unwrap()).unwrap();
        assert_eq!(fixed, raw.replacen("let a=3", "var a=3", 1));
        assert!(compile(&fixed).is_ok());
    }
    #[test]
    fn recognizes_resource_borrow() {
        let raw = "resource play { p:i32 }\nfn build(){\n let s=world.play\n s.p+=1\n}";
        let fixed = repair_let(raw, &compile(raw).err().unwrap()).unwrap();
        assert!(fixed.contains("alias s=world.play"));
        assert!(compile(&fixed).is_ok());
    }
}
