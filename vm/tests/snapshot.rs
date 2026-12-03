//! 快照的跨引擎对照：`exec` 是裁判，快速 VM 是行为基准（PI 裁决 4）。
//!
//! 三件事：
//! 1. 快照夹在世界写和 `schedule` 之间时，exec 与快速 VM 存下的内容一致（世界值、
//!    帧号，且此时定时器还没出箱）。
//! 2. 快照在 `schedule` 之后时，定时动作也进了快照，与快速 VM 存下的一致。
//! 3. 同帧两次捕获的句柄不相等，两边一致。

use faux_exec::{
    abi::Names,
    ir::Program,
    reference::{FrameMeter, Session, Status},
};
use faux_vm::save::EncodedValue;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const CONFIG: &str = r#"{"session":"snapshot","entry":"game::noop","layouts":{"i32":"I32","i64":"I64","bool":"Bool","text":"Text","unit":{"Record":{}},"game::State":{"Record":{"score":"i32"}},"std.shell::SaveTicket":"SaveTicket","std.shell::WorldSnapshot":"Snapshot"},"resources":{"game::state":["game::State",{"score":0}],"slot_early":["text","slot_early"]},"components":{},"installed":[],"before_resume":null,"budget":100,"fuel":100}"#;

const REGIONS: &str = r#"
region game::noop {"signature":{"params":[],"result":"i32"},"slots":{"zero":{"Value":"i32"}},"owner":null,"lower":null}
np:0 - Int ["zero",0]
np:1 - Return "zero"
region game::on_timer {"signature":{"params":[["delta",{"Value":"i32"}]],"result":"i32"},"slots":{"st":{"Inout":"game::State"},"sf":{"Inout":"i32"},"cur":{"Value":"i32"},"next":{"Value":"i32"}},"owner":null,"lower":null}
t:0 - Resource ["st","game::state"]
t:1 ! Field ["sf","st","score"]
t:2 ! Read ["cur","sf"]
t:3 ! Add ["next","cur","delta"]
t:4 ! Write ["sf","next"]
t:5 - Return "next"
region game::snapshot_between {"signature":{"params":[],"result":"unit"},"slots":{"st":{"Inout":"game::State"},"sf":{"Inout":"i32"},"ten":{"Value":"i32"},"ninety9":{"Value":"i32"},"delta":{"Value":"i32"},"delay":{"Value":"i32"},"snap":{"Value":"std.shell::WorldSnapshot"},"slot_r":{"Inout":"text"},"slot":{"Value":"text"},"ticket":{"Value":"std.shell::SaveTicket"},"u":{"Value":"unit"}},"owner":null,"lower":null}
es:0 - Resource ["st","game::state"]
es:1 ! Field ["sf","st","score"]
es:2 - Int ["ten",10]
es:3 ! Write ["sf","ten"]
es:4 ! Snapshot "snap"
es:5 - Int ["delta",5]
es:6 - Int ["delay",2]
es:7 ! Schedule ["game::on_timer",{"delta":"delta"},"delay"]
es:8 - Int ["ninety9",99]
es:9 ! Write ["sf","ninety9"]
es:10 - Resource ["slot_r","slot_early"]
es:11 ! Read ["slot","slot_r"]
es:12 ! Builtin ["ticket","IssueTicket",["slot"],false]
es:13 ! Builtin ["u","WriteSave",["ticket","slot","snap"],false]
es:14 - Return "u"
region game::snapshot_after_schedule {"signature":{"params":[],"result":"unit"},"slots":{"st":{"Inout":"game::State"},"sf":{"Inout":"i32"},"ten":{"Value":"i32"},"ninety9":{"Value":"i32"},"delta":{"Value":"i32"},"delay":{"Value":"i32"},"snap":{"Value":"std.shell::WorldSnapshot"},"slot_r":{"Inout":"text"},"slot":{"Value":"text"},"ticket":{"Value":"std.shell::SaveTicket"},"u":{"Value":"unit"}},"owner":null,"lower":null}
as:0 - Resource ["st","game::state"]
as:1 ! Field ["sf","st","score"]
as:2 - Int ["ten",10]
as:3 ! Write ["sf","ten"]
as:4 - Int ["delta",5]
as:5 - Int ["delay",2]
as:6 ! Schedule ["game::on_timer",{"delta":"delta"},"delay"]
as:7 ! Snapshot "snap"
as:8 - Int ["ninety9",99]
as:9 ! Write ["sf","ninety9"]
as:10 - Resource ["slot_r","slot_early"]
as:11 ! Read ["slot","slot_r"]
as:12 ! Builtin ["ticket","IssueTicket",["slot"],false]
as:13 ! Builtin ["u","WriteSave",["ticket","slot","snap"],false]
as:14 - Return "u"
"#;

fn program(entry: &str) -> Program {
    let config = CONFIG.replace(r#""entry":"game::noop""#, &format!(r#""entry":"{entry}""#));
    format!("{config}{REGIONS}").parse().unwrap()
}

fn meter() -> FrameMeter {
    FrameMeter {
        budget: 100,
        fuel: 100,
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "faux_snapshot_{}_{}_{}",
        tag.replace("::", "_"),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 快速 VM 跑一帧 `system` 并落盘，再从盘上读回世界视图。
fn vm_save(
    system: &str,
) -> (u64, Names<Value>, BTreeMap<u64, Names<Value>>, faux_vm::save::SaveData) {
    let program = program("game::noop");
    let code = faux_vm::compile(&program).unwrap();
    let dir = temp_dir(system);
    let mut sim = code.simulation();
    sim.set_save_dir(Some(dir.clone()));
    sim.step::<true>(&[system.to_owned()], vec![], meter())
        .unwrap()
        .unwrap();
    let mut restored = code.simulation();
    restored.set_save_dir(Some(dir.clone()));
    restored.load_slot_from_disk("slot_early").unwrap();
    let save = restored.export_save().unwrap();
    let view = (restored.frame(), restored.resources(), restored.entities(), save);
    let _ = std::fs::remove_dir_all(&dir);
    view
}

/// 快照夹在世界写和 `schedule` 之间：存下的是写之后、`schedule` 之前的世界，
/// 而且定时器还没出箱。
#[test]
fn snapshot_between_world_write_and_schedule_matches_fast_vm() {
    let program = program("game::snapshot_between");
    let mut session = Session::new(&program).unwrap();
    session
        .step(&["game::snapshot_between".to_owned()], vec![], meter())
        .unwrap()
        .unwrap();
    assert_eq!(session.log.last().unwrap(), "第 0 帧：已存档到「slot_early」");
    let saved = &session.saves[0];
    assert_eq!(saved.slot, "slot_early");
    let snapshot = saved.snapshot.as_ref().expect("同帧句柄必须解析得到内容");
    // 快照拍在 score=10 之后、99 之前。
    assert_eq!(snapshot.world.frame, 0);
    assert_eq!(snapshot.world.resources["game::state"]["score"], json!(10));
    // `schedule` 在快照之后，所以快照里没有定时动作。
    assert!(snapshot.timers.is_empty());
    assert!(snapshot.world.entities.is_empty());

    let (frame, resources, entities, save) = vm_save("game::snapshot_between");
    assert_eq!(frame, snapshot.world.frame);
    assert_eq!(resources, snapshot.world.resources);
    assert_eq!(entities, snapshot.world.entities);
    assert_eq!(save.frame, snapshot.world.frame);
    assert_eq!(save.born, snapshot.world.born);
    assert_eq!(save.timers.len(), snapshot.timers.len());
}

/// 快照在 `schedule` 之后：定时动作进快照，与快速 VM 存下的一致。
#[test]
fn snapshot_after_schedule_carries_timers_like_fast_vm() {
    let program = program("game::snapshot_after_schedule");
    let mut session = Session::new(&program).unwrap();
    session
        .step(&["game::snapshot_after_schedule".to_owned()], vec![], meter())
        .unwrap()
        .unwrap();
    let snapshot = session.saves[0].snapshot.as_ref().unwrap();
    assert_eq!(snapshot.world.resources["game::state"]["score"], json!(10));
    assert_eq!(snapshot.timers.len(), 1);
    let timer = &snapshot.timers[0];
    assert_eq!(timer.due, 2);
    assert_eq!(timer.target, "game::on_timer");
    assert_eq!(timer.args["delta"], json!(5));
    assert!(!timer.metered);

    let (_, resources, _, save) = vm_save("game::snapshot_after_schedule");
    assert_eq!(resources, snapshot.world.resources);
    assert_eq!(save.timers.len(), snapshot.timers.len());
    for (actual, expected) in save.timers.iter().zip(&snapshot.timers) {
        assert_eq!(actual.due_frame, expected.due);
        assert_eq!(faux_vm::save::to_colon_name(&actual.func), expected.target);
        assert_eq!(actual.metered, expected.metered);
        assert_eq!(actual.args.len(), expected.args.len());
        for (arg, (_name, value)) in actual.args.iter().zip(&expected.args) {
            let EncodedValue::Int(text) = arg else {
                panic!("定时器实参应当是整数：{arg:?}");
            };
            assert_eq!(text.parse::<i64>().unwrap(), value.as_i64().unwrap());
        }
    }
}

/// 同帧两次捕获的句柄不相等：`Equal` 比较的是句柄，两边一致。
#[test]
fn two_captures_compare_unequal_on_both_sides() {
    let source = format!(
        r#"{}{}
region game::two_captures {{"signature":{{"params":[],"result":"bool"}},"slots":{{"a":{{"Value":"std.shell::WorldSnapshot"}},"b":{{"Value":"std.shell::WorldSnapshot"}},"same":{{"Value":"bool"}}}},"owner":null,"lower":null}}
tc:0 ! Snapshot "a"
tc:1 ! Snapshot "b"
tc:2 - Equal ["same","a","b",false]
tc:3 - Return "same"
"#,
        CONFIG.replace(r#""entry":"game::noop""#, r#""entry":"game::two_captures""#),
        REGIONS
    );
    let program: Program = source.parse().unwrap();
    let (_, status) = program.run().unwrap();
    assert_eq!(status, Status::Done(json!(false)));
    let code = faux_vm::compile(&program).unwrap();
    assert_eq!(code.run_fast().status, Status::Done(json!(false)));
}
