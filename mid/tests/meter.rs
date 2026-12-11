mod common;

use faux_exec::{ir::Program, reference::Status};
use faux_mid::{
    build,
    eval::Differ,
    effects::effect,
    ir::{Inst, Module, Op},
    meter,
    sweep::{self, EntryMeter},
    verify,
};
use serde_json::json;

fn instructions(module: &Module) -> impl Iterator<Item = &Inst> {
    module
        .functions
        .values()
        .flat_map(|function| function.blocks.iter().flat_map(|block| &block.body))
}

fn count(module: &Module, predicate: impl Fn(&Op) -> bool) -> usize {
    instructions(module)
        .filter(|inst| predicate(&inst.op))
        .count()
}

fn localized(program: &Program) -> Module {
    let mut module = build::module(program).unwrap();
    verify::verify(&module).unwrap();
    assert!(meter::localize(&mut module) > 0);
    verify::verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    meter::verify(&module).unwrap();
    module
}

#[test]
fn charges_between_observers_use_one_read_and_write() {
    let program: Program = r#"
{"session":"local_balance","entry":"main","layouts":{"bool":"Bool","fix":{"Number":"Fix"},"i32":"I32","text":"Text"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"digits":{"Value":"i32"},"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"},"s":{"Value":"text"},"x":{"Value":"fix"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",1]
init:3 - Int ["digits",4]
init:4 - Const ["x",4294967296]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Charge {"node":"body","ordinal":0}
fmt:0 ! Builtin ["s","Format",["x","digits"],false]
body:1 ! Add ["i","i","one"]
again:0 ! Back "head:0"
done:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = localized(&program);

    assert_eq!(count(&module, |op| matches!(op, Op::ReadLedger)), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::WriteLedger(..))), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::ChargeLocal(..))), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::Charge(..))), 0);

    let report = sweep::sweep(&program, &module).unwrap();
    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 5);
    assert_eq!(off.frames[0].exact_fuel, 1);
    assert_eq!(off.frames[0].outcome, Ok(Status::Done(json!(1))));
    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 5);
    assert_eq!(on.frames[0].exact_fuel, 2);
    assert_eq!(on.frames[0].outcome, Ok(Status::Done(json!(1))));
}

#[test]
fn call_observer_reloads_the_callee_balance() {
    let program: Program = r#"
{"session":"call_balance","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
before:0 ! Charge {"node":"before","ordinal":0}
main:1 ! Call ["v","callee",{}]
after:0 ! Charge {"node":"after","ordinal":0}
done:0 - Return "v"
region callee {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
inside:0 ! Charge {"node":"inside","ordinal":0}
callee:1 - Int ["v",7]
callee:2 - Return "v"
"#
    .parse()
    .unwrap();
    let module = localized(&program);

    assert_eq!(count(&module, |op| matches!(op, Op::ReadLedger)), 3);
    assert_eq!(count(&module, |op| matches!(op, Op::WriteLedger(..))), 3);
    assert_eq!(count(&module, |op| matches!(op, Op::ChargeLocal(..))), 4);
    assert!(
        module.functions["main"]
            .blocks
            .iter()
            .any(|block| block.body.len() == 1 && matches!(block.body[0].op, Op::ReadLedger))
    );

    let report = sweep::sweep(&program, &module).unwrap();
    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 4);
    assert_eq!(off.frames[0].exact_fuel, 3);
    assert_eq!(off.frames[0].outcome, Ok(Status::Done(json!(7))));
    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 4);
    assert_eq!(on.frames[0].exact_fuel, 4);
}

#[test]
fn suspension_reloads_balance_without_extending_frame_state() {
    let program: Program = r#"
{"session":"suspend_balance","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["v",9]
first:0 ! Charge {"node":"first","ordinal":0}
main:2 - Yield
second:0 ! Charge {"node":"second","ordinal":0}
main:4 - Return "v"
"#
    .parse()
    .unwrap();
    let module = localized(&program);

    assert_eq!(count(&module, |op| matches!(op, Op::ReadLedger)), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::WriteLedger(..))), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::ChargeLocal(..))), 2);

    let report = sweep::sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frames = &report.mode(mode).unwrap().frames;
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].outcome, Ok(Status::Suspended));
        assert_eq!(frames[1].outcome, Ok(Status::Done(json!(9))));
        assert_eq!(frames[0].exact_budget, 1);
        assert_eq!(frames[1].exact_budget, 1);
    }
}

#[test]
fn fault_before_an_observer_does_not_write_back() {
    let program: Program = r#"
{"session":"fault_balance","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"}},"owner":null,"lower":null}
charge:0 ! Charge {"node":"charge","ordinal":0}
main:1 - Int ["a",2147483647]
main:2 - Int ["b",1]
main:3 ! Add ["a","a","b"]
main:4 - Return "a"
"#
    .parse()
    .unwrap();
    let module = localized(&program);
    let body = &module.functions["main"].blocks[0].body;
    let charge = body
        .iter()
        .position(|inst| matches!(inst.op, Op::ChargeLocal(..)))
        .unwrap();
    let check = body
        .iter()
        .position(|inst| matches!(inst.op, Op::Check(..)))
        .unwrap();
    let write = body
        .iter()
        .position(|inst| matches!(inst.op, Op::WriteLedger(..)))
        .unwrap();
    assert!(charge < check && check < write);

    let report = sweep::sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frame = &report.mode(mode).unwrap().frames[0];
        assert_eq!(frame.exact_budget, 1);
        assert_eq!(frame.exact_fuel, 1);
        assert_eq!(
            frame.outcome,
            Err(faux_exec::reference::ExecutionFault {
                kind: faux_exec::model::Fault::Overflow,
                frame: 0,
                segment: 0,
                site: "main:3".parse().unwrap(),
            })
        );
    }
}

#[test]
fn verifier_rejects_missing_duplicate_and_stale_balance_operations() {
    let program: Program = r#"
{"session":"bad_balance","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["v",1]
charge:0 ! Charge {"node":"charge","ordinal":0}
main:2 - Return "v"
"#
    .parse()
    .unwrap();
    let module = localized(&program);

    let mut missing_read = module.clone();
    missing_read.functions.get_mut("main").unwrap().blocks[0]
        .body
        .remove(0);
    assert!(verify::verify(&missing_read).is_err());

    let mut duplicate_read = module.clone();
    let read = duplicate_read.functions["main"].blocks[0].body[0].clone();
    duplicate_read.functions.get_mut("main").unwrap().blocks[0]
        .body
        .insert(1, read);
    assert!(verify::verify(&duplicate_read).is_err());

    let mut missing_write = module.clone();
    let write = missing_write.functions.get_mut("main").unwrap().blocks[0]
        .body
        .iter()
        .position(|inst| matches!(inst.op, Op::WriteLedger(..)))
        .unwrap();
    missing_write.functions.get_mut("main").unwrap().blocks[0]
        .body
        .remove(write);
    assert!(verify::verify(&missing_write).is_err());

    let mut stale_charge = module.clone();
    let charge = stale_charge.functions.get_mut("main").unwrap().blocks[0]
        .body
        .iter_mut()
        .find(|inst| matches!(inst.op, Op::ChargeLocal(..)))
        .unwrap();
    if let Op::ChargeLocal(_, budget, fuel) = &mut charge.op {
        *budget = *fuel;
    }
    assert!(verify::verify(&stale_charge).is_err());
}

#[test]
fn verifier_rejects_duplicate_writes_and_missing_observer_reloads() {
    let program: Program = r#"
{"session":"observer_balance","entry":"main","layouts":{"bool":"Bool","i32":"I32","text":"Text"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"digits":{"Value":"i32"},"n":{"Value":"i32"},"text":{"Value":"text"}},"owner":null,"lower":null}
main:0 - Int ["n",7]
main:1 - Int ["digits",1]
charge:0 ! Charge {"node":"charge","ordinal":0}
format:0 ! Builtin ["text","Format",["n","digits"],false]
main:3 - Return "n"
"#
    .parse()
    .unwrap();
    let module = localized(&program);
    let body = &module.functions["main"].blocks[0].body;
    let write_at = body
        .iter()
        .position(|inst| matches!(inst.op, Op::WriteLedger(..)))
        .unwrap();
    let observer_at = body
        .iter()
        .position(|inst| effect(&inst.op).observes_ledger)
        .unwrap();
    let reload_at = (observer_at + 1..body.len())
        .find(|&at| matches!(body[at].op, Op::ReadLedger))
        .unwrap();
    assert!(write_at < observer_at && observer_at < reload_at);

    let mut duplicate_write = module.clone();
    let write = duplicate_write.functions["main"].blocks[0].body[write_at].clone();
    duplicate_write.functions.get_mut("main").unwrap().blocks[0]
        .body
        .insert(write_at, write);
    assert!(verify::verify(&duplicate_write).is_err());

    let mut missing_reload = module.clone();
    missing_reload.functions.get_mut("main").unwrap().blocks[0]
        .body
        .remove(reload_at);
    assert!(verify::verify(&missing_reload).is_err());

    let mut stale_write = module.clone();
    let write = stale_write.functions.get_mut("main").unwrap().blocks[0]
        .body
        .iter_mut()
        .find(|inst| matches!(inst.op, Op::WriteLedger(..)))
        .unwrap();
    if let Op::WriteLedger(budget, fuel) = &mut write.op {
        *budget = *fuel;
    }
    assert!(verify::verify(&stale_write).is_err());
}

#[test]
fn localized_sample_matches_direct_charge_across_ledger_boundaries() {
    let program: Program = r#"
{"session":"balance","entry":"main","layouts":{"bool":"Bool","i32":"I32","u64":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"Check"}}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main.charge:0 ! Charge {"node":"main.charge","ordinal":0}
main:1 - Int ["v",0]
main:2 - Return "v"
"#
    .parse()
    .unwrap();
    let module: Module = include_str!("../samples/balance.mid").parse().unwrap();
    verify::verify(&module).unwrap();
    meter::verify(&module).unwrap();

    let report = sweep::sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frame = &report.mode(mode).unwrap().frames[0];
        assert_eq!(frame.exact_budget, 1);
        assert_eq!(frame.exact_fuel, 1);
        assert_eq!(frame.outcome, Ok(Status::Done(json!(0))));
    }
}

#[test]
fn localization_is_idempotent_and_text_round_trips() {
    let mut module: Module = include_str!("../samples/meter.mid").parse().unwrap();
    verify::verify(&module).unwrap();
    assert_eq!(meter::localize(&mut module), 3);
    verify::verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    meter::verify(&module).unwrap();
    assert_eq!(
        count(&module, |op| matches!(op, Op::MeterGuardLocal(..))),
        1
    );
    assert_eq!(count(&module, |op| matches!(op, Op::MeterGuard(..))), 0);

    let once = module.clone();
    assert_eq!(meter::localize(&mut module), 0);
    assert_eq!(module, once);
    let text = module.to_string();
    let parsed: Module = text.parse().unwrap();
    assert_eq!(parsed, module);
    verify::verify(&parsed).unwrap();
}

#[test]
fn functions_without_charges_stay_unchanged() {
    let program: Program = r#"
{"session":"plain_balance","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["v",3]
main:1 - Return "v"
"#
    .parse()
    .unwrap();
    let mut module = build::module(&program).unwrap();
    let before = module.clone();
    assert_eq!(meter::localize(&mut module), 0);
    assert_eq!(module, before);
}

#[test]
fn repository_samples_keep_exec_behavior_after_localization() {
    for (name, program) in common::programs() {
        let baseline =
            build::module(&program).unwrap_or_else(|err| panic!("{name} 构形失败：{err}"));
        let mut module = baseline.clone();
        verify::verify(&module).unwrap_or_else(|errors| panic!("{name} 基线校验失败：{errors:#?}"));
        meter::localize(&mut module);
        verify::verify(&module)
            .unwrap_or_else(|errors| panic!("{name} 局部化后校验失败：{errors:#?}"));
        meter::verify(&module)
            .unwrap_or_else(|errors| panic!("{name} 余额边界校验失败：{errors:#?}"));

        for budget in [0, 1, program.config.budget] {
            for fuel in [0, 1, program.config.fuel] {
                let mut before = Differ::new(&program, &baseline).unwrap();
                let expected = before.run_metered(budget, fuel).unwrap_or_else(|err| {
                    panic!("{name} 基线（预算 {budget}，燃料 {fuel}）：{err}")
                });
                let mut after = Differ::new(&program, &module).unwrap();
                let actual = after.run_metered(budget, fuel).unwrap_or_else(|err| {
                    panic!("{name} 局部化后（预算 {budget}，燃料 {fuel}）：{err}")
                });
                assert_eq!(
                    actual, expected,
                    "{name}（预算 {budget}，燃料 {fuel}）的故障、结果或余额不同"
                );
            }
        }
    }
}
