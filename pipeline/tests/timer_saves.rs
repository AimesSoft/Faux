//! 持续接单的实例在每项工作里都能看到此前提交的定时动作。
use faux::SourceFile;
use faux_exec::{
    reference::{FrameMeter, Session},
    snapshot::WorldSnapshot,
};
use faux_pipeline::{evolution::Error, release::Release};

fn release() -> Release {
    Release::compile(&[SourceFile {
        path: "timer.fox".into(),
        is_mod: false,
        text: r#"module std.shell : sim
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
extern fn SaveSlot.custom(path:Text)->SaveSlot
extern fn snapshot()->WorldSnapshot
extern fn save_ticket(slot:SaveSlot)->SaveTicket
extern fn write_save(ticket:own SaveTicket, slot:SaveSlot, state:WorldSnapshot)
var total:i32=0
action add(n:i32) { total+=n }
fn queue() { schedule(add(5),frames:2) }
fn save() {
    schedule(add(7),frames:1)
    let early=snapshot()
    schedule(add(11),frames:2)
    let slot=SaveSlot.custom("early")
    with t=save_ticket(slot) { write_save(move t,slot,early) }
}
fn fault() { save(); total=1/(total-total) }"#
            .into(),
    }])
    .unwrap()
}

#[test]
fn snapshot_includes_earlier_roots_and_only_the_schedule_before_capture() {
    let mut instance = release().instantiate().unwrap();
    instance.call("std.shell::queue").unwrap();
    assert!(matches!(
        instance.call("std.shell::fault"),
        Err(Error::Fault(_))
    ));
    assert!(instance.take_saves().is_empty());
    instance.call("std.shell::save").unwrap();
    let requests = instance.take_saves();
    assert_eq!(requests.len(), 1);
    let saved: WorldSnapshot =
        serde_json::from_str(requests[0].snapshot.as_deref().unwrap()).unwrap();
    assert_eq!(saved.world.frame, 0);
    assert_eq!(saved.timers.len(), 2, "{:?}", saved.timers);
    for (timer, (due, n)) in saved.timers.iter().zip([(2, 5), (1, 7)]) {
        assert_eq!(timer.target, "std.shell::add");
        assert_eq!(timer.due, due);
        assert_eq!(timer.args["n"], n);
        assert!(!timer.metered);
    }
    // 拍照本身不发起定时动作，也不丢掉拍照之后安排的第三项。
    for expected in [0, 7, 23] {
        instance.drain_once().unwrap();
        assert_eq!(instance.value("std.shell::total").unwrap(), expected);
    }
    assert!(instance.blockers().is_empty());
}

#[test]
fn frame_roots_keep_their_existing_snapshot_scope() {
    let loaded = release().load_program(Default::default()).unwrap();
    let config = &loaded.program.config;
    let mut session = Session::new(&loaded.program).unwrap();
    for root in ["std.shell::queue", "std.shell::save"] {
        let meter = FrameMeter {
            budget: config.budget,
            fuel: config.fuel,
        };
        session.root(root, 0, false, meter).unwrap().unwrap();
    }
    let snapshot = session.saves[0].snapshot.as_ref().unwrap();
    assert_eq!(snapshot.timers.len(), 1);
    assert_eq!(snapshot.timers[0].args["n"], 7);
    assert_eq!(session.timers().len(), 3);
}

#[test]
fn host_cannot_export_a_raw_snapshot_or_reenter_with_one() {
    let files = [SourceFile {
        path: "local.fox".into(),
        is_mod: false,
        text: r#"module std.shell : sim
extern struct WorldSnapshot
extern fn snapshot()->WorldSnapshot
struct Item { old:WorldSnapshot }
enum Envelope { Captured(Item), Skip }
var n:i32=0
fn early()->WorldSnapshot { n+=1; snapshot() }
fn pack()->Envelope { Envelope.Captured(Item { old:early() }) }
fn use_item(item:Envelope) { n+=10 }
fn run()->i32 { use_item(pack()); n }"#
            .into(),
    }];
    let release = Release::compile(&files).unwrap();
    let release = Release::decode(&release.encode().unwrap()).unwrap();
    let loaded = release.load_program(Default::default()).unwrap();
    let mut session = Session::new(&loaded.program).unwrap();
    let mut live = release.instantiate().unwrap();
    for (name, args) in [
        ("std.shell::early", vec![]),
        ("std.shell::pack", vec![]),
        ("std.shell::use_item", vec![serde_json::json!({"Skip":{}})]),
    ] {
        assert!(loaded.value_entry(name, false).is_none(), "{name}");
        assert!(matches!(live.invoke(name, &args), Err(Error::Failed(_))));
        let work = live.begin("test").unwrap();
        assert!(matches!(work.submit(name), Err(Error::Failed(_))));
        let meter = FrameMeter {
            budget: 100,
            fuel: 100,
        };
        let message = session
            .root_values(name, &args, 0, false, meter)
            .unwrap_err();
        assert!(message.contains("快照"), "{message}");
    }
    assert_eq!(live.invoke("std.shell::run", &[]).unwrap(), 11);
    assert_eq!(
        session
            .root_values(
                "std.shell::run",
                &[],
                0,
                false,
                FrameMeter {
                    budget: 100,
                    fuel: 100
                }
            )
            .unwrap()
            .unwrap(),
        Some(11.into())
    );
}

#[test]
fn linking_an_older_snapshot_declaration_rechecks_closure_environments() {
    let files = [SourceFile {
        path: "saved.fox".into(),
        is_mod: false,
        text: "module std.shell : sim
            struct WorldSnapshot {}
            var retained:[fn()->WorldSnapshot]=[]
            fn hold<T>(old:T)->[fn()->T] { [fn(){old}] }
            fn store(old:WorldSnapshot){ retained=hold(old) }"
            .into(),
    }];
    let mut modules = faux::emit_artifacts(&files).unwrap();
    faux_pipeline::link::link(modules.clone(), None).unwrap();
    // 现代制品可显式标记普通空记录。同名的旧制品按标准快照协议解释。
    let record = modules[0]
        .decls
        .iter_mut()
        .find(|d| d.id.name == "WorldSnapshot")
        .unwrap();
    assert_eq!(record.extern_record, Some(false));
    record.extern_record = None;
    let message = faux_pipeline::link::link(modules, None).err().unwrap();
    assert!(
        message.contains("WorldSnapshot") && message.contains("存储"),
        "{message}"
    );
}

#[test]
fn closure_results_keep_local_snapshots_within_the_synchronous_call() {
    let files = [SourceFile {
        path: "capture.fox".into(),
        is_mod: false,
        text: "module std.shell : sim
            extern struct WorldSnapshot
            extern fn snapshot()->WorldSnapshot
            fn read()->[fn()->WorldSnapshot] { let old=snapshot(); [fn(){old}] }
            fn consume(old:WorldSnapshot)->i32 { 7 }
            fn sync()->i32 { consume(read()[0]()) }"
            .into(),
    }];
    let release = Release::compile(&files).unwrap();
    let mut live = Release::decode(&release.encode().unwrap())
        .unwrap()
        .instantiate()
        .unwrap();
    assert!(matches!(
        live.invoke("std.shell::read", &[]),
        Err(Error::Failed(_))
    ));
    assert_eq!(live.invoke("std.shell::sync", &[]).unwrap(), 7);
}
