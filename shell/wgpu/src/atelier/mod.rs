//! A Faux studio runs detached from the player. Only the virtual board and the
//! submitted script cross the pipe. No game save path, API key, UI or networking
//! is exposed to that interpreter. No dynamic library or external compiler.
use faux::{SourceFile, lexer::Tok, run::Session};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;
mod agent;
mod search;
mod bench;
mod board;
mod project;
mod proof;
mod revision;
mod sketch;
mod studio;
pub(crate) use project::Project;
pub(crate) use studio::Studio;
mod limits;
mod legacy;
mod relay;
use board::*;
const LAST_MODE: i32 = 5;
const SDK: &str = include_str!("sdk.fox");
const CORE: &str = include_str!("../../../../std/core.fox");

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Job {
    pub code: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub world: Board,
    #[serde(default)]
    pub mode: i32,
    #[serde(default)]
    pub trial: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub sketch: bool,
    // Existing workshop rate when the author supplies a live revise() callback.
    #[serde(default)]
    pub retune: Option<i32>,
}
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Work {
    pub effects: Vec<Effect>,
    pub state: String,
    pub interval: i32,
    pub has_touch: bool,
    #[serde(default)]
    pub has_edit: bool,
    #[serde(default)]
    pub has_pad: bool,
    #[serde(default)]
    pub gift: Option<Gift>,
    pub seed: u32,
    #[serde(default)]
    pub used: Vec<i32>,
}
#[derive(Serialize, Deserialize, Default)]
pub struct Response {
    #[serde(default)]
    pub result: Option<Work>,
    #[serde(default)]
    pub error: String,
}

fn source_error(message: String, text: &str) -> String {
    if let Some((head, tail)) = message
        .strip_prefix("island.fox:")
        .and_then(|s| s.split_once(':'))
        && let Ok(line) = head.parse::<usize>()
        && let Some((col, reason)) = tail.split_once(':')
    {
        let n = line.saturating_sub(2).max(1);
        let mut hint = format!("第 {n} 行 第 {col} 列 · {}", reason.trim());
        if let Some(row) = text.lines().nth(n - 1) {
            let row = row.trim();
            hint.push_str(&format!(
                "。原文「{}」",
                row.chars().take(150).collect::<String>()
            ));
            let mut found = Vec::new();
            for def in SDK
                .lines()
                .filter_map(|s| s.trim_start().strip_prefix("fn "))
            {
                let Some((name, _)) = def.split_once('(') else {
                    continue;
                };
                if row
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|s| s == name)
                {
                    found.push(def.split('{').next().unwrap_or(def).trim());
                }
            }
            if !found.is_empty() {
                hint.push_str(&format!(
                    "。声明：{}",
                    found.into_iter().take(4).collect::<Vec<_>>().join("、")
                ));
            }
        }
        return hint;
    }
    message
}
fn assemble(text: &str) -> Result<faux::code::Program, String> {
    if text.trim().is_empty() || text.len() > MAX_SOURCE {
        return Err("请将作品控制在 24 KiB 内".into());
    }
    let tokens =
        faux::lexer::lex(text).map_err(|e| format!("第 {} 行：{}", e.pos.line, e.message))?;
    if tokens.len() > 8500 {
        return Err("这篇作品太长了，请拆分".into());
    }
    for t in &tokens {
        if let Tok::Ident(name) = &t.tok
            && matches!(
                name.as_str(),
                "extern" | "module" | "use" | "extend" | "replace" | "wrap" | "shell" | "snapshot"
            )
        {
            return Err(format!(
                "第 {} 行：岛内作品不能声明 {name}，已自动导入 studio",
                t.pos.line
            ));
        }
    }
    let program = legacy::upgrade(text, &tokens);
    let source = |path: &str, text: String| SourceFile {
        path: path.to_string(),
        text,
        is_mod: false,
    };
    let code = faux::build(&[
        source("core.fox", CORE.into()),
        source("studio.fox", SDK.into()),
        source(
            "island.fox",
            format!("module made.island : sim\nuse studio.*; use std.game.system\n{program}\n"),
        ),
    ])
    .map_err(|errors| {
        errors
            .into_iter()
            .take(6)
            .map(|e| source_error(e, text))
            .collect::<Vec<_>>()
            .join("\n")
    })?
    .code;
    if code.systems.iter().any(|s| s.view) {
        return Err("只接受模拟域作品".into());
    }
    Ok(code)
}
fn compile(text: &str) -> Result<Session, String> {
    let code = relay::instructions(text)?;
    Session::with_shared_limits(
        code,
        &[
            ("studio.ink", board::ink),
            ("studio.read_cell", board::read_cell),
            ("studio.roll", board::roll),
            ("studio.negative", board::negative),
        ],
        260_000,
        120_000,
    )
    .map_err(|e| e.message)
}

fn diagnostic(record: &faux::run::Record) -> String {
    FIELD.with_borrow(|s| s.fault.clone()).unwrap_or_else(|| {
        let line = if record.file == "island.fox" {
            record.line.saturating_sub(2)
        } else {
            record.line
        };
        format!(
            "{} 第 {} 行 · {} {}",
            record.file, line, record.kind, record.message
        )
    })
}
fn test_diagnostic(src: &str, name: &str, detail: String) -> String {
    let phase = name.strip_prefix("made.island.").unwrap_or(name);
    let Some((reason, _)) = detail
        .strip_prefix("试做验收没通过「")
        .and_then(|msg| msg.split_once('」'))
    else {
        return detail;
    };
    let literal = format!("{reason:?}");
    let mut lines = src
        .lines()
        .enumerate()
        .filter(|(_, s)| s.contains("expect") && s.contains(&literal));
    if !reason.is_empty()
        && let Some((index, line)) = lines.next()
        && lines.next().is_none()
    {
        return format!(
            "{phase} 第 {} 行「{}」{detail}",
            index + 1,
            line.trim().chars().take(155).collect::<String>()
        );
    }
    format!("{phase} {detail}")
}
fn evaluate(job: Job) -> Result<Work, String> {
    if !job.world.valid() || job.state.len() > MAX_STATE {
        return Err("创作区快照超出了限制".into());
    }
    FIELD.with_borrow_mut(|s| {
        *s = Scene {
            world: job.world,
            strict: job.strict,
            mode: job.mode,
            ..Scene::default()
        }
    });
    let mut sim = compile(&job.code)?;
    let found = |name: &str| sim.code().funcs.iter().any(|f| f.name == name);
    let start = found("made.island.build");
    let tick = found("made.island.update");
    let touch = found("made.island.action");
    let edit = found("made.island.on_edit");
    let pad = found("made.island.on_pad");
    if pad && job.mode != 0 {
        FIELD.with_borrow_mut(|s| s.guided = true)
    }
    let use_tool = found("made.island.on_use");
    let verify = found("made.island.verify");
    let phase = match job.mode {
        0 if job.retune.is_some() => "made.island.verify_revise",
        0 => "made.island.verify_build",
        1 => "made.island.verify_update",
        2 => "made.island.verify_action",
        3 => "made.island.verify_edit",
        4 => "made.island.verify_use",
        5 => "made.island.verify_pad",
        _ => "",
    };
    let phase_check = found(phase);
    let can_revise = found("made.island.revise");
    let systems = !sim.code().systems.is_empty();
    if !(start || tick || systems || touch || edit || pad) {
        return Err(
            "请定义 fn build()、fn update()、fn action()、fn on_edit()、fn on_pad() 或 animate 阶段的系统"
                .into(),
        );
    }
    if !job.state.is_empty() {
        let mut snapshot: faux::save::SaveData = serde_json::from_str(&job.state).map_err(|_| "小世界快照无法读取")?;
        faux_wgpu::host::upgrade_legacy_resources(&mut snapshot.resources);
        sim.import_save(&snapshot)?;
    }
    let retuning = job.mode == 0 && job.retune.is_some();
    if retuning && !can_revise {
        return Err("原稿缺少 revise()。".into());
    }
    let callback = match job.mode {
        0 if retuning => Some("made.island.revise"),
        0 if start => Some("made.island.build"),
        1 if tick => Some("made.island.update"),
        2 if touch => Some("made.island.action"),
        3 if edit => Some("made.island.on_edit"),
        5 if pad && FIELD.with_borrow(|s| (1..=5).contains(&s.world.pad)) => {
            Some("made.island.on_pad")
        }
        5 => return Err("方向键需要 fn on_pad() 与 1 到 5 之间的按键编号。".into()),
        _ => None,
    };
    if let Some(name) = callback {
        sim.call(name, vec![]).map_err(|e| diagnostic(&e))?;
    }
    if job.sketch {
        if !start || job.mode != 0 {
            return Err("预览只取建造步骤".into());
        }
        let mut scene = FIELD.take();
        scene.finish_art()?;
        let effects = scene
            .output
            .into_iter()
            .filter(|e| matches!(e.k.as_str(), "paint" | "cell"))
            .collect();
        return Ok(Work {
            effects,
            ..Work::default()
        });
    }
    if job.mode == 4 {
        if !use_tool {
            return Err("这份工具缺少 fn on_use()。".into());
        }
        let len = FIELD.with_borrow(|s| s.world.brush.len());
        if len == 0 {
            return Err("没有落笔的位置。".into());
        }
        for i in 0..len {
            FIELD.with_borrow_mut(|s| s.stroke = i);
            sim.call("made.island.on_use", vec![])
                .map_err(|e| diagnostic(&e))?;
            if let Some(e) = FIELD.with_borrow(|s| s.fault.clone()) {
                return Err(e);
            }
        }
    }
    if systems && job.mode < 2 && !retuning && !sim.step(vec![]) {
        return Err(sim
            .fault()
            .map(diagnostic)
            .unwrap_or_else(|| "作品运行失败".into()));
    }
    if let Some(e) = FIELD.with_borrow(|s| s.fault.clone()) {
        return Err(e);
    }
    let mut state = String::new();
    if systems || tick || touch || edit || use_tool || pad {
        let snapshot = sim.export_save()?;
        if snapshot.dropped_tasks > 0 {
            return Err("请在 update 里分步运行，不能挂起跨帧调用栈".into());
        }
        state = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
        if state.len() > MAX_STATE {
            return Err("请把持久化的 ECS 状态缩减至 128 KiB 内".into());
        }
    }
    if job.trial && (phase_check || verify) {
        FIELD.with_borrow_mut(|s| s.verifying = true);
        for name in [
            verify.then_some("made.island.verify"),
            phase_check.then_some(phase),
        ]
        .into_iter()
        .flatten()
        {
            FIELD.with_borrow_mut(|s| s.measured = None);
            sim.call(name, vec![])
                .map_err(|e| test_diagnostic(&job.code, name, diagnostic(&e)))?;
            if let Some(e) = FIELD.with_borrow(|s| s.fault.clone()) {
                return Err(test_diagnostic(&job.code, name, e));
            }
        }
    }
    let mut scene = FIELD.take();
    scene.finish_art()?;
    if job.mode == 0 && use_tool != scene.gift.is_some() {
        return Err(
            "请在 build 中用 gift(名称,图标) 交付新工具，并用 fn on_use() 实现落笔时的效果。"
                .into(),
        );
    }
    if job.mode == 4 && scene.output.len() > 4096 {
        return Err("一次落笔的改动太大。请缩短笔画或减少每格的改动。".into());
    }
    Ok(Work {
        effects: scene.output,
        state,
        has_touch: touch,
        has_edit: edit,
        has_pad: pad,
        gift: scene.gift,
        used: scene.used,
        interval: if systems || tick {
            scene.interval.unwrap_or(if job.mode == 0 {
                job.retune.filter(|p| *p > 0).unwrap_or(4)
            } else {
                -1
            })
        } else {
            0
        },
        seed: scene.world.seed,
    })
}
const MAX_PACKET: u64 = 8 * 1024 * 1024;
pub fn worker_entry() -> ExitCode {
    limits::enable();
    if std::env::args_os()
        .nth(2)
        .is_some_and(|arg| arg == "--callbacks")
    {
        return relay::listen();
    }
    let run = std::panic::catch_unwind(|| -> Result<Work, String> {
        let mut bytes = Vec::new();
        io::stdin()
            .lock()
            .take(MAX_PACKET)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let job: Job = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        evaluate(job)
    });
    let response = match run {
        Ok(Ok(result)) => Response {
            result: Some(result),
            ..Response::default()
        },
        Ok(Err(e)) => Response {
            error: e.chars().take(1024).collect(),
            ..Response::default()
        },
        Err(_) => Response {
            error: "作品未通过沙盒检查，请简化语句后重试".into(),
            ..Response::default()
        },
    };
    if serde_json::to_writer(io::stdout().lock(), &response).is_err() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
/// A worker has no ambient environment, stdio handles from the user or writable
/// plugin folder. Its optional host functions are defined entirely in board.rs.
pub fn run(job: Job) -> Result<Work, String> {
    let bytes = serde_json::to_vec(&job).map_err(|e| e.to_string())?;
    if bytes.len() as u64 >= MAX_PACKET {
        return Err("作品数据过大".into());
    }
    let mut worker = relay::spawn(false)?;
    let mut input = worker.stdin.take().unwrap();
    let output = worker.stdout.take().unwrap();
    let reader = std::thread::spawn(move || -> Result<Vec<u8>, String> {
        input.write_all(&bytes).map_err(|_| "作品传送中断")?;
        drop(input);
        let mut raw = Vec::new();
        output
            .take(MAX_PACKET)
            .read_to_end(&mut raw)
            .map_err(|_| "没有收到预演结果")?;
        Ok(raw)
    });
    let begin = std::time::Instant::now();
    loop {
        match worker.try_wait() {
            Ok(Some(status)) => {
                let raw = reader.join().map_err(|_| "试做进程异常")??;
                if !status.success() {
                    return Err("试做进程超出内存或异常退出".into());
                }
                let response: Response =
                    serde_json::from_slice(&raw).map_err(|_| "试做结果无法读取")?;
                return response.result.ok_or(response.error);
            }
            Ok(None) if begin.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(2))
            }
            _ => {
                let _ = worker.kill();
                let _ = worker.wait();
                let _ = reader.join();
                return Err("作品计算超时，请缩小循环并分段试做".into());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn demo(script: &str) -> Result<Work, String> {
        evaluate(Job {
            code: script.into(),
            ..Job::default()
        })
    }
    #[test]
    fn sprite_path_and_outer_ink_run_as_faux() {
        let r=demo(r#"fn build(){
            canvas(256,24,28)
            shape(rgb(247,174,86),"4,25 12,2 19,25")
            oval(12,20,3,4,rgb(245,234,201))
            outline(rgb(36,21,11))
            plant(0,0,256)
        }"#).unwrap();
        let icon=r.effects.iter().find(|e|e.k=="paint").unwrap();
        let image=crate::thumbnail::decode(&icon.s).unwrap().into_rgba8();
        assert_eq!(image.get_pixel(12,1).0,[36,21,11,255]);
        assert_eq!(image.get_pixel(12,2).0,[247,174,86,255]);
        assert_eq!(image.get_pixel(12,20).0,[245,234,201,255]);
        assert_eq!(image.get_pixel(0,0).0,[0;4]);
    }
    #[test]
    fn full_size_local_image_survives_faux_and_does_not_overwrite_neighbours() {
        let image = image::RgbaImage::from_fn(96, 96, |x,y| {
            image::Rgba([(x*2) as u8, (y*2) as u8, (x*y) as u8, if x%7==0 {0} else {255}])
        });
        let art = crate::visual::indexed(&image, 96, 64).unwrap();
        let src = art.manuscript();
        assert!(src.len() < MAX_SOURCE);
        let work = demo(&src).unwrap();
        let icon = work.effects.iter().find(|e| e.k=="paint").unwrap();
        assert_eq!(crate::thumbnail::decode(&icon.s).unwrap().into_rgba8(), art.image);
        let mut job = Job {code: src, ..Job::default()};
        let [x,z] = job.world.focus;
        job.world.items[at(x,z).unwrap()] = 7;
        assert!(evaluate(job).unwrap_err().contains("摆件"));
    }
    #[test]
    fn indexed_rows_respect_canvas_limits_and_transparency() {
        let work = demo(r#"fn build(){
            canvas(256,4,1)
            let hues="001122FAbcDe"
            art_line(0,hues,".10.")
            plant(0,0,256)
        }"#).unwrap();
        let icon = work.effects.iter().find(|e| e.k == "paint").unwrap();
        let img = crate::thumbnail::decode(&icon.s).unwrap().into_rgba8();
        assert_eq!(img.as_raw(), &[0,0,0,0, 250,188,222,255, 0,17,34,255, 0,0,0,0]);
        let mut scene = Scene::default();
        let op = |y| [44, y, 0, 0, 0, 0, 0, 0];
        assert!(scene.op(op(0), "010203:0").is_err());
        scene.op([10,256,4,2,0,0,0,0],"").unwrap();
        for (y,row) in [(0,""),(0,"ffffff:"),(0,":."),(0,"ffffff:1"),(0,"zzzzzz:0"),(0,"白色:0"),
                        (0,"ffffff:00☁"), (0,"ffffff:....."),(2,"ffffff:0"),(-1,"ffffff:0")] {
            assert!(scene.op(op(y),row).is_err());
        }
        assert!(scene.op(op(1), &format!("{}:0","000000".repeat(65))).is_err());
        scene.op(op(1), &format!("{}:-+","123abc".repeat(64))).unwrap();
    }
    #[test]
    fn genuine_faux_edits_detached_world() {
        let r =
            demo("fn build(){\n for x in -3..4 {put(x,0,1,5)}\n lamp(0,1,2)\n step(\"架桥\")\n}")
                .unwrap();
        assert_eq!(r.effects.iter().filter(|e| e.k == "cell").count(), 7);
        assert_eq!(r.effects.last().unwrap().s, "架桥");
    }
    #[test]
    fn touch_and_state_survive_another_session() {
        let text = "resource score { n:i32 }\nfn build(){world.score.n=7}\nfn action(){world.score.n+=1\n put(touched_x(),3,touched_z(),world.score.n)}";
        let mut job = Job {
            code: text.into(),
            ..Job::default()
        };
        let first = evaluate(job.clone()).unwrap();
        assert!(first.has_touch);
        job.mode = 2;
        job.state = first.state;
        job.world.touch = Some([3, -4]);
        let second = evaluate(job).unwrap();
        assert_eq!(
            second.effects[0].v,
            index(3, 3, -4).unwrap() as i32 * 64 + 8
        );
    }
    #[test]
    fn layered_fixtures_keep_height_lighting_scale_and_owner() {
        let code = r#"fn build(){
            canvas(256,4,4)
            rect(0,0,3,3,255)
            put(0,2,0,4)
            plant(0,0,256)
            lamp(0,0,4,8)
            furnish(0,-5,0,256,166)
            illuminate(0,-5,0,3,12)
            place(0,-2,0,256)
            illuminate(0,-2,0,2,3)
        }
        fn action(){reclaim_at(touched_x(),touched_y(),touched_z())}
        fn verify(){
            expect(owns_fixture(0,-2,0) and owns_beam(0,-2,0),"归属")
            expect(fixture(0,-5,0)==256 and size_at(0,-5,0)==166,"尺寸")
            expect(prop(0,0)==256 and glow(0,0)==72 and light_at(0,-5,0)==60,"各层灯光")
        }"#;
        let mut job = Job {
            code: code.into(),
            ..Job::default()
        };
        job.world.maker = 4;
        let first = evaluate(job.clone()).unwrap();
        for e in first.effects {
            job.world.apply(&e);
        }
        assert!(job.world.valid());
        assert_eq!(job.world.fixtures.len(), 2);
        job.state = first.state;
        job.mode = 2;
        job.world.touch = Some([0, 0]);
        job.world.touch_y = Some(-2);
        job.world.maker = 7;
        let foreign = evaluate(job.clone()).unwrap();
        assert!(foreign.effects.is_empty());
        job.world.maker = 4;
        let reply = evaluate(job.clone()).unwrap();
        for e in reply.effects {
            job.world.apply(&e);
        }
        assert_eq!(job.world.fixtures.len(), 1);
        assert_eq!(job.world.read(72, 0, -2, 0), 0);
        assert_eq!(job.world.read(73, 0, -5, 0), 60);
        assert_eq!(job.world.read(77, 0, -5, 0), 166);
        assert_eq!(job.world.read(21, 0, 0, 0), 72);
    }
    #[test]
    fn actor_hops_are_scoped_to_the_tapped_role() {
        let mut job = Job {
            code: r#"fn build(){
                canvas(256,4,4)
                pixel(2,2,1)
                actor(0,1,2,-2,256)
                actor(1,1,6,-2,256)
            }
            fn action(){
                hop(1,-2,2)
                hop_actor(0,3)
                hop(1,-1,4)
            }"#.into(),
            ..Job::default()
        };
        let first = evaluate(job.clone()).unwrap();
        for op in &first.effects { job.world.apply(op); }
        job.state = first.state;
        job.mode = 2;
        job.world.tapped = Some(1);
        let result = evaluate(job.clone()).unwrap();
        let events: Vec<_> = result.effects.iter().map(|e| (e.k.as_str(),e.v)).collect();
        assert_eq!(events, [("leap",34),("leap",3),("jump",at(1,-1).unwrap() as i32*32+4)]);
        job.code = job.code.replace("hop_actor(0,3)", "hop_actor(2,3)");
        assert!(evaluate(job).unwrap_err().contains("hop_actor"));
    }
    #[test]
    fn overlapping_actors_are_addressable() {
        let code = r#"fn build(){
            canvas(256,4,4)
            disc(2,2,1,rgb(254,200,1))
            actor(0,1,2,-2,256)
            actor(1,1,6,-2,256)
            score("找到了",0,2)
        }
        fn action(){
            let j=touched_actor()
            if actor_pic(j)==256 and actor_y(j)==6 {
                retire(j)
                score("找到了",1,2)
            }
        }
        fn verify(){expect(actor_x(0)==1 and actor_z(0)==-2,"角色位置")}"#;
        let mut job = Job {
            code: code.into(),
            trial: true,
            ..Job::default()
        };
        job.world.stamps.insert(256, "previous".into());
        let first = evaluate(job.clone()).unwrap();
        for op in &first.effects {
            job.world.apply(op);
        }
        assert_eq!(job.world.read(32, 1, 0, 0), 256);
        assert_eq!(job.world.players[&0].1 % 1024, 257);
        assert_eq!(job.world.stamps[&256], "previous");
        job.mode = 2;
        job.world.tapped = Some(1);
        job.state = first.state;
        let second = evaluate(job).unwrap();
        assert_eq!(second.effects[0].k, "retire");
        assert_eq!(second.effects[0].v, 1);
        assert_eq!(second.effects[1].v, 10002);
    }
    #[test]
    fn exported_work_preserves_virtual_slots() {
        let mut b = Board::default();
        for id in [256, 257, 260, 291] {
            b.stamps.insert(id, "taken".into());
        }
        for id in [256, 258, 257, 259, 290, 291, 260] {
            b.claim(id).unwrap();
            for key in 256..512 {
                assert_eq!(b.local(b.physical(key)), key);
            }
        }
    }
    #[test]
    fn authored_pixels_are_transparent_not_background_keys() {
        let r = demo("fn build(){canvas(256,5,4)\n row(0,2,\".YYW.\")\n plant(2,3,256)}").unwrap();
        let img = crate::thumbnail::decode(&r.effects[0].s)
            .unwrap()
            .to_rgba8();
        assert_eq!(img.get_pixel(0, 2)[3], 0);
        assert_eq!(img.get_pixel(1, 2)[3], 255);
    }
    #[test]
    fn faulty_edits_do_not_emit_partial_work() {
        assert!(
            demo("fn build(){put(0,1,1,3)\n put(24,0,0,1)}")
                .unwrap_err()
                .contains("越界")
        );
        assert!(
            demo("fn build(){for i in 0..5000000 {let j=i+1}}")
                .unwrap_err()
                .contains("Abandoned")
        );
        assert!(demo("extern fn other()\nfn build(){ other() }").is_err());
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    fn check(src: &str) -> Result<Work, String> {
        evaluate(Job {
            code: src.to_owned(),
            strict: true,
            trial: true,
            ..Job::default()
        })
    }
    #[test]
    fn wrong_arguments_show_the_call_and_the_exact_signature() {
        let e = check("fn build(){\n    lamp(1,2,3,0,11)\n}").unwrap_err();
        assert!(
            e.contains("第 2 行")
                && e.contains("lamp(1,2,3,0,11)")
                && e.contains("lamp(x:i32,z:i32,hue:i32,power:i32=6)"),
            "{e}"
        );
        assert!(
            check("fn build(){canvas(256,4,4)\n row(3,0,\"YY\")}")
                .unwrap_err()
                .contains("超过")
        );
    }
    #[test]
    fn cannot_draw_entire_propeller_off_the_canvas() {
        let result = check("fn build(){canvas(256,64,40)\n pixel(25,7,12)\n rect(64,19,65,27,9)}");
        assert!(result.unwrap_err().contains("画布之外"));
    }
    #[test]
    fn read_only_preview_can_block_and_cannot_add_mutations() {
        assert!(
            check("fn build(){put(0,1,0,3)}\nfn verify(){expect(afloat(0,0),\"船搁浅了\")}")
                .unwrap_err()
                .contains("船搁浅")
        );
        assert!(
            check("fn build(){put(0,1,0,3)}\nfn verify(){put(0,0,0,9)}")
                .unwrap_err()
                .contains("不能修改")
        );
        assert!(
            check("fn build(){spring(1,3,2)}\nfn verify(){expect(current_at(1,3,2)==8,\"水源\")}")
                .is_ok()
        );
    }
    #[test]
    fn checks_report_the_actual_grid_and_do_not_reuse_previous_observations() {
        let e = check(
            r#"fn build(){put(-1,3,3,8)}
fn verify_build(){
    expect(block(0,3,3)==8,"城墙没砌起来")
}"#,
        )
        .unwrap_err();
        for needle in [
            "verify_build 第 3 行",
            "block(0,3,3)==8",
            "block(0,3,3)=0",
            "(-1,3,3)=8",
        ] {
            assert!(e.contains(needle), "{e}");
        }
        let old = check(
            r#"fn build(){}
fn verify(){expect(block(0,1,2)==0,"格子")}
fn verify_build(){
    expect(top(0,2)<9,"正常")
    expect(false,"独立条件")
}"#,
        )
        .unwrap_err();
        assert!(
            old.contains("独立条件") && !old.contains("最近实测"),
            "{old}"
        );
        let outside = check(
            r#"fn build(){}
fn verify(){expect(block(2147483647,0,0)==8,"越界")}"#,
        )
        .unwrap_err();
        assert!(outside.contains("可编辑区外"), "{outside}");
        let ambiguous =
            check("fn build(){}\nfn verify(){expect(false,\"错\")\n expect(false,\"错\")}")
                .unwrap_err();
        assert!(
            ambiguous.contains("没通过") && !ambiguous.contains("第 "),
            "{ambiguous}"
        );
        assert!(check("fn on_pad(){put(0,0,0,pad())}").unwrap().has_pad);
    }
    #[test]
    fn masonry_is_hollow_and_hinges_move_existing_material_in_all_four_directions() {
        check(
            r#"fn build(){
    put(0,7,0,7)
    put(0,-4,0,18)
    put(4,1,1,22)
    level_site(-3,0,-2,3,2,31)
    wall_ring(-3,1,-2,3,4,2,8)
    arch_cut(0,0,2,1,3)
    arch_cut(-3,0,0,1,4,true)
    spire_roof(0,5,0,2,10)
}
fn verify_build(){
    expect(block(0,0,0)==31 and block(0,-4,0)==18 and block(4,1,1)==22,"地基边界")
    expect(block(0,1,0)==0 and block(3,3,1)==8,"空心")
    expect(block(0,3,2)==0 and block(1,2,2)==0 and block(1,3,2)==8,"前门")
    expect(block(-3,4,0)==0 and block(-3,4,1)==8,"侧门")
    expect(block(2,5,2)==10 and block(2,6,2)==0 and block(2,6,1)==10,"出檐")
    expect(block(0,9,0)==10 and block(1,9,0)==0,"塔尖")
}"#,
        )
        .unwrap();
        for (dir, x, z) in [(0, 0, 1), (1, 1, 0), (2, 0, -1), (3, -1, 0)] {
            let src = r#"fn build(){
    lay_panel(0,2,0,1,5,6,DIR)
    let dx=UX
    let dz=UZ
    put(3*dx,2,3*dz,11)
    put(0,6,0,8)
    expect(not pivot_panel(0,2,0,1,5,true,DIR),"不可穿墙")
    expect(block(3*dx,2,3*dz)==11 and block(0,5,0)==0,"遇阻时保持原样")
    erase(0,6,0)
    erase(dx,2,dz)
    expect(pivot_panel(0,2,0,1,5,true,DIR),"升起")
    expect(block(0,5,0)==11 and block(0,3,0)==0 and block(0,2,0)==6,"保留孔洞与转轴")
    expect(block(dz,6,dx)==6 and block(4*dx,2,4*dz)==0,"板宽")
    expect(pivot_panel(0,2,0,1,5,false,DIR),"放下")
    expect(block(3*dx,2,3*dz)==11 and block(dx,2,dz)==0 and block(0,5,0)==0,"原样放回")
}"#
            .replace("DIR", &dir.to_string())
            .replace("UX", &x.to_string())
            .replace("UZ", &z.to_string());
            check(&src).unwrap();
        }
    }
    #[test]
    fn shipping_avoids_a_new_pier() {
        let mut job = Job {
            code: "fn build(){put(8,0,8,6)\n put(sail_x(0),2,sail_z(0),1)}".into(),
            ..Job::default()
        };
        job.world.wet.fill(1);
        let r = evaluate(job).unwrap();
        assert_eq!(r.effects[1].v / 64, index(9, 2, 9).unwrap() as i32);
    }
}

#[cfg(test)]
mod gifted_tools {
    use super::*;
    const MAKE: &str = r#"resource strokes{n:i32}
fn build(){
    canvas(256,16,16)
    disc(8,8,4,448844)
    gift("玻璃笔",256)
}
fn on_use(){
    if first_dot(){world.strokes.n+=1}
    let x=brush_x()
    let z=brush_z()
    put(x,brush_y(),z,if reverse(){0}else{14})
    if last_dot(){save(8,world.strokes.n*100+stroke_size())}
}"#;
    #[test]
    fn one_invocation_per_dot_and_one_snapshot_per_gesture() {
        let mut j = Job {
            code: MAKE.to_owned(),
            trial: true,
            ..Job::default()
        };
        let w = evaluate(j.clone()).unwrap();
        assert_eq!(
            w.gift.unwrap(),
            Gift {
                name: "玻璃笔".into(),
                picture: 256,
                radius: 0
            }
        );
        for e in &w.effects {
            j.world.apply(e)
        }
        j.state = w.state;
        j.mode = 4;
        j.world.brush = vec![[1, 0, -1, 0, 0], [2, 1, -1, 0, 0], [3, 2, -1, 0, 0]];
        let w = evaluate(j.clone()).unwrap();
        assert_eq!(w.effects.iter().filter(|e| e.k == "cell").count(), 3);
        for e in &w.effects {
            j.world.apply(e)
        }
        assert_eq!(j.world.read(0, 2, 1, -1), 14);
        assert_eq!(j.world.read(13, 8, 0, 0), 103);
        j.state = w.state;
        j.world.brush = vec![[2, 1, -1, 0, 1]];
        let w = evaluate(j.clone()).unwrap();
        for e in &w.effects {
            j.world.apply(e)
        }
        assert_eq!(j.world.read(0, 2, 1, -1), 0);
        assert_eq!(j.world.read(13, 8, 0, 0), 201);
        j.world.brush = vec![[1, 0, 0, 0, 0]; 129];
        assert!(evaluate(j).is_err());
    }
    #[test]
    fn idle_tools_not_delivered() {
        for code in [
            "fn build() { gift(\"工具\",77) }",
            "fn build(){}\nfn on_use(){}",
        ] {
            assert!(
                evaluate(Job {
                    code: code.to_string(),
                    ..Job::default()
                })
                .is_err()
            );
        }
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    fn apply(job: &mut Job) {
        let w = evaluate(job.clone()).unwrap();
        for e in w.effects {
            job.world.apply(&e);
        }
        job.state = w.state;
    }
    #[test]
    fn exact_same_picture_may_belong_to_two_different_people() {
        let mut j = Job {
            code: r#"
            fn build(){
                canvas(256,12,12)
                disc(5,5,4,rgb(240,128,80))
                dyed(257,256,rgb(70,200,180))
                gift("工具",256)
            }
            fn on_use(){
                let x=brush_x()
                if reverse(){reclaim(x,0)}
                else {plant(x,0,257)
                    lamp(x,0,0,12)}
            }"#
            .into(),
            trial: true,
            ..Job::default()
        };
        j.world.maker = 12;
        apply(&mut j);
        j.mode = 4;
        j.world.brush = vec![[0, 1, 0, 0, 0], [1, 1, 0, 0, 0]];
        apply(&mut j);
        let left = at(0, 0).unwrap();
        let right = at(1, 0).unwrap();
        assert_eq!(j.world.owners[&left], 12);
        assert_eq!(j.world.lighting[&right], 12);
        j.world.owners.remove(&left);
        j.world.lighting.insert(right, 16);
        j.world.brush = vec![[0, 1, 0, 0, 1], [1, 1, 0, 0, 1]];
        assert!(proof::foreign_copy(&j).unwrap());
        let mut mistake = j.clone();
        mistake.code = mistake.code.replace("reclaim(x,0)", "purge(x,0)");
        assert!(proof::foreign_copy(&mistake).unwrap());
        mistake.code = mistake
            .code
            .replace("purge(x,0)", "overwrite_others(true)\n purge(x,0)");
        assert!(proof::foreign_copy(&mistake).is_err());
        apply(&mut j);
        assert_eq!((j.world.items[left], j.world.lamps[left]), (257, 0));
        assert_eq!((j.world.items[right], j.world.lamps[right]), (0, 12));
    }
}

#[cfg(test)]
mod brush_pressure {
    use super::*;
    #[test]
    fn held_icon_and_placed_flower_need_separate_canvases() {
        let raw = Effect::num("prop", 1176 * 65536 + 256 + 1024 * 10);
        let pen = Gift {
            name: "花笔".into(),
            picture: 256,
            radius: 0,
        };
        let paint = Effect::num("paint", 256);
        assert!(proof::brush_art(&pen, &[raw.clone(), paint.clone()], "花卉").is_err());
        assert!(proof::brush_art(&pen, &[raw, Effect::num("paint", 257)], "花卉").is_ok());
        assert!(proof::brush_art(&pen, &[paint], "").is_ok());
    }
}
