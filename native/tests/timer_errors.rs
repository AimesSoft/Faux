//! 旧枚举的变体表在单独的元数据里。错误的表不影响动作执行，但无法无损存档。
use faux_exec::{model::Fault, reference::FrameMeter};
use faux_native::program::run::MixedScheduler;
use faux_vm::save::SaveMeta;

fn program() -> faux_vm::Code {
    faux_vm::compile_text(r#"
{"session":"timers","entry":"queue","layouts":{"i32":"I32","bool":"Bool","old":{"Record":{"$tag":"i32"}},"snap":"Snapshot"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":40,"fuel":40}
region queue {"signature":{"params":[],"result":"i32"},"slots":{"delay":{"Value":"i32"},"item":{"Value":"old"}}}
queue:0 - Int ["delay",2]
queue:1 - Const ["item",{"$tag":1}]
queue:2 ! Schedule ["run",{"item":"item"},"delay"]
queue:3 - Return "delay"
region run {"signature":{"params":[["item",{"Value":"old"}]],"result":"i32"},"slots":{"p":{"Inout":"i32"},"n":{"Value":"i32"}}}
run:0 - Resource ["p","total"]
run:1 - Int ["n",7]
run:2 ! Write ["p","n"]
run:3 - Return "n"
region save {"signature":{"params":[],"result":"i32"},"slots":{"s":{"Value":"snap"},"n":{"Value":"i32"}}}
save:0 ! Snapshot "s"
save:1 - Int ["n",1]
save:2 - Return "n"
"#).unwrap()
}

fn meta() -> SaveMeta {
    SaveMeta {
        unit_enums: [("old".into(), vec!["zero".into()])].into(),
        ..Default::default()
    }
}
fn meter() -> FrameMeter {
    FrameMeter {
        budget: 40,
        fuel: 40,
    }
}

#[test]
fn root_and_frame_snapshots_cannot_silently_drop_an_active_timer() {
    let code = program();
    let mut session = code.mixed_session();
    session.set_save_meta(meta());
    let queue = session.link("queue").unwrap();
    let save = session.link("save").unwrap();
    let mut scheduler = MixedScheduler::new(session);
    let attempt = scheduler
        .step(vec![], &mut meter(), 2, |frame, i| {
            frame.enter_root(if i == 0 { &queue } else { &save })
        })
        .unwrap();
    assert!(matches!(attempt,Err(e) if e.kind==Fault::HostError));
    assert_eq!(scheduler.frame(), 0);
    assert!(scheduler.export_save().unwrap().timers.is_empty());
    scheduler.kickoff(&queue, &mut meter()).unwrap().unwrap();
    assert!(scheduler.export_save().unwrap_err().contains("变体索引"));
    let attempt = scheduler.kickoff(&save, &mut meter()).unwrap();
    assert!(matches!(attempt,Err(e) if e.kind==Fault::HostError));
    let attempt = scheduler
        .step(vec![], &mut meter(), 1, |frame, _| frame.enter_root(&save))
        .unwrap();
    assert!(matches!(attempt,Err(e) if e.kind==Fault::HostError));
    assert_eq!(scheduler.frame(), 0);
    for _ in 0..2 {
        scheduler
            .step(vec![], &mut meter(), 0, |_, _| unreachable!())
            .unwrap()
            .unwrap();
    }
    scheduler
        .step(vec![], &mut meter(), 1, |frame, _| frame.enter_root(&save))
        .unwrap()
        .unwrap();
    assert_eq!(scheduler.session().snapshot().resources["total"], 7);
    assert!(scheduler.export_save().unwrap().timers.is_empty());
}

#[test]
fn direct_vm_snapshot_rejects_the_same_timer_without_cancelling_it() {
    let code = program();
    let mut sim = code.simulation();
    sim.set_save_meta(meta());
    let attempt = sim
        .step::<false>(&["queue".into(), "save".into()], vec![], meter())
        .unwrap();
    assert!(matches!(attempt,Err(e) if e.kind==Fault::HostError));
    assert!(sim.export_save().unwrap().timers.is_empty());
    sim.step::<true>(&["queue".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert!(sim.export_save().unwrap_err().contains("变体索引"));
    let attempt = sim.step::<true>(&["save".into()], vec![], meter()).unwrap();
    assert!(matches!(attempt,Err(e) if e.kind==Fault::HostError));
    assert_eq!(sim.frame(), 1);
    sim.step::<false>(&[], vec![], meter()).unwrap().unwrap();
    sim.step::<true>(&["save".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert_eq!(sim.resources()["total"], 7);
    assert!(sim.export_save().unwrap().timers.is_empty());
}
