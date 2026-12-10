mod common;

use common::*;
use faux_exec::{
    ir::{Program, Site},
    model::Fault,
    reference::Status,
};
use faux_mid::{
    build,
    ir::*,
    sweep::{EntryMeter, SweepOptions, plan_points, sweep, sweep_with},
    verify,
};
use serde_json::json;
use std::collections::BTreeSet;

fn build_verified(name: &str, program: &Program) -> Module {
    let module = build::module(program).unwrap_or_else(|err| panic!("{name} 构形失败：{err}"));
    if let Err(errors) = verify::verify(&module) {
        panic!("{name} 校验失败：{errors:#?}");
    }
    module
}

fn site_names(sites: &BTreeSet<Site>) -> BTreeSet<String> {
    sites.iter().map(ToString::to_string).collect()
}

fn handwritten(program: &Program, functions: &[(&str, &str)]) -> Module {
    let mut text = serde_json::to_string(&program.config).unwrap() + "\n";
    for (name, body) in functions {
        let header = &program.regions[*name].header;
        let head = json!({
            "header": header,
            "frames": [{"region": name, "caller": null, "layer": false, "owner": header.owner}],
        });
        text += &format!("func {name} {head}\n{body}\n");
    }
    text.parse().unwrap()
}

#[test]
fn unowned_scalar_back_edge_both_entry_meters() {
    // 纯标量累加循环：sum = 1 + 2 + 3 + 4 + 5 = 15，5 次回边均沿袭入口计量。
    let program: Program = r#"
{"session":"scalar_loop","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["sum",0]
init:2 - Int ["one",1]
init:3 - Int ["limit",5]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Add ["i","i","one"]
body:1 ! Add ["sum","sum","i"]
again:0 ! Back "head:0"
done:0 - Return "sum"
"#
    .parse()
    .unwrap();
    let module = build_verified("unowned_scalar_back_edge", &program);
    let report = sweep(&program, &module).unwrap();
    assert_eq!(report.modes.len(), 2);

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames.len(), 1);
    assert_eq!(off.frames[0].frame, 0);
    assert_eq!(off.frames[0].exact_budget, 5);
    assert_eq!(off.frames[0].exact_fuel, 0);
    assert!(!off.frames[0].capped);
    assert_eq!(off.frames[0].outcome, Ok(Status::Done(json!(15))));
    assert_eq!(
        site_names(&off.abandoned_sites()),
        BTreeSet::from(["again:0".to_string()])
    );
    assert!(off.fuel_exhausted_sites().is_empty());

    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames.len(), 1);
    assert_eq!(on.frames[0].exact_budget, 5);
    assert_eq!(on.frames[0].exact_fuel, 5);
    assert!(!on.frames[0].capped);
    assert_eq!(on.frames[0].outcome, Ok(Status::Done(json!(15))));
    assert_eq!(
        site_names(&on.abandoned_sites()),
        BTreeSet::from(["again:0".to_string()])
    );
    assert_eq!(
        site_names(&on.fuel_exhausted_sites()),
        BTreeSet::from(["again:0".to_string()])
    );
}

#[test]
fn mixed_forced_charge_and_inherited_back_edge() {
    // 同一无归属标量循环内混有强制计费（按路径次数不同）与沿袭入口的回边计费：
    // 4 圈里：每圈 1 次 force:0 + 1 次 again:0；偶数圈（i=0,2）额外 1 次 extra:0。
    // 合计：预算 10 次；入口计量关时燃料 6 次（仅 force:0 与 extra:0），开时燃料 10 次（含 again:0）。
    let program: Program = r#"
{"session":"mixed_charge","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"acc":{"Value":"i32"},"even":{"Value":"bool"},"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"},"rem":{"Value":"i32"},"two":{"Value":"i32"},"zero":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["acc",0]
init:2 - Int ["zero",0]
init:3 - Int ["one",1]
init:4 - Int ["two",2]
init:5 - Int ["limit",4]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","force:0","done:0"]
force:0 ! Charge {"node":"force","ordinal":0}
body:0 ! Arithmetic32 ["rem","Rem","i","two"]
body:1 - Equal ["even","rem","zero",false]
body:2 - Branch ["even","extra:0","step:0"]
extra:0 ! Charge {"node":"extra","ordinal":0}
extra:1 ! Add ["acc","acc","two"]
extra:2 - Jump "step:0"
step:0 ! Add ["acc","acc","one"]
step:1 ! Add ["i","i","one"]
again:0 ! Back "head:0"
done:0 - Return "acc"
"#
    .parse()
    .unwrap();
    let module = build_verified("mixed_forced_and_inherited", &program);
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 10);
    assert_eq!(off.frames[0].exact_fuel, 6);
    assert_eq!(off.frames[0].outcome, Ok(Status::Done(json!(8))));
    assert_eq!(
        site_names(&off.abandoned_sites()),
        BTreeSet::from([
            "force:0".to_string(),
            "extra:0".to_string(),
            "again:0".to_string(),
        ])
    );
    assert_eq!(
        site_names(&off.fuel_exhausted_sites()),
        BTreeSet::from(["force:0".to_string(), "extra:0".to_string()])
    );

    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 10);
    assert_eq!(on.frames[0].exact_fuel, 10);
    assert_eq!(on.frames[0].outcome, Ok(Status::Done(json!(8))));
    assert_eq!(
        site_names(&on.abandoned_sites()),
        BTreeSet::from([
            "force:0".to_string(),
            "extra:0".to_string(),
            "again:0".to_string(),
        ])
    );
    assert_eq!(
        site_names(&on.fuel_exhausted_sites()),
        BTreeSet::from([
            "force:0".to_string(),
            "extra:0".to_string(),
            "again:0".to_string(),
        ])
    );
}

#[test]
fn owned_scalar_loop_meters_fuel_under_both_modes() {
    // 有静态归属的区域：无论入口计量开关，已归属回边都计燃料。
    let program: Program = r#"
{"session":"owned_loop","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":"plugin","lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",3]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Add ["i","i","one"]
again:0 ! Back "head:0"
done:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = build_verified("owned_scalar_loop", &program);
    let report = sweep(&program, &module).unwrap();

    for mode in [EntryMeter::Off, EntryMeter::On] {
        let entry = report.mode(mode).unwrap();
        assert_eq!(entry.frames[0].exact_budget, 3);
        assert_eq!(entry.frames[0].exact_fuel, 3);
        assert!(!entry.frames[0].capped);
        assert_eq!(entry.frames[0].outcome, Ok(Status::Done(json!(3))));
        assert_eq!(
            site_names(&entry.abandoned_sites()),
            BTreeSet::from(["again:0".to_string()])
        );
        assert_eq!(
            site_names(&entry.fuel_exhausted_sites()),
            BTreeSet::from(["again:0".to_string()])
        );
    }
}

#[test]
fn zero_iteration_and_zero_charge_scalar_programs() {
    let program: Program = r#"
{"session":"zero_loop","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",0]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Add ["i","i","one"]
again:0 ! Back "head:0"
done:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = build_verified("zero_loop", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let entry = report.mode(mode).unwrap();
        assert_eq!(entry.frames[0].exact_budget, 0);
        assert_eq!(entry.frames[0].exact_fuel, 0);
        assert!(!entry.frames[0].capped);
        assert_eq!(entry.frames[0].outcome, Ok(Status::Done(json!(0))));
        assert!(entry.abandoned_sites().is_empty());
        assert!(entry.fuel_exhausted_sites().is_empty());
    }
}

#[test]
fn scalar_loop_ending_in_overflow_fault() {
    // 从 i32::MAX - 3 每次加 1：经历 3 次回边后，在第 4 圈溢出。
    let program: Program = r#"
{"session":"overflow_loop","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",2147483644]
init:1 - Int ["one",1]
loop:0 ! Add ["i","i","one"]
again:0 ! Back "loop:0"
"#
    .parse()
    .unwrap();
    let module = build_verified("overflow_loop", &program);
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 3);
    assert_eq!(off.frames[0].exact_fuel, 0);
    assert!(!off.frames[0].capped);
    assert_eq!(
        off.frames[0].outcome.as_ref().unwrap_err().kind,
        Fault::Overflow
    );
    assert_eq!(
        off.frames[0].outcome.as_ref().unwrap_err().site.to_string(),
        "loop:0"
    );
    assert_eq!(
        site_names(&off.abandoned_sites()),
        BTreeSet::from(["again:0".to_string()])
    );
    assert!(off.fuel_exhausted_sites().is_empty());

    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 3);
    assert_eq!(on.frames[0].exact_fuel, 3);
    assert!(!on.frames[0].capped);
    assert_eq!(
        on.frames[0].outcome.as_ref().unwrap_err().kind,
        Fault::Overflow
    );
    assert_eq!(
        site_names(&on.fuel_exhausted_sites()),
        BTreeSet::from(["again:0".to_string()])
    );
}

#[test]
fn infinite_scalar_loops_respect_caps() {
    let program: Program = r#"
{"session":"inf_loop","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
loop:0 ! Add ["i","i","one"]
again:0 ! Back "loop:0"
"#
    .parse()
    .unwrap();
    let module = build_verified("inf_loop", &program);
    let options = SweepOptions {
        max_budget: Some(6),
        max_fuel: Some(4),
        ..Default::default()
    };
    let report = sweep_with(&program, &module, &options).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 6);
    assert_eq!(off.frames[0].exact_fuel, 0);
    assert!(off.frames[0].capped);
    assert_eq!(
        off.frames[0].outcome.as_ref().unwrap_err().kind,
        Fault::Abandoned
    );

    let on = report.mode(EntryMeter::On).unwrap();
    // 燃料上限 4 会在第 5 次回边报 FuelExhausted（需预算 5 才先过预算检查撞燃料）。
    assert_eq!(on.frames[0].exact_budget, 5);
    assert_eq!(on.frames[0].exact_fuel, 4);
    assert!(on.frames[0].capped);
    assert_eq!(
        on.frames[0].outcome.as_ref().unwrap_err().kind,
        Fault::FuelExhausted
    );
}

#[test]
fn tight_config_fuel_still_reaches_exact_point_under_entry_meter_on() {
    // 会话头燃料只有 2、预算为 8；无归属入口循环 5 圈。
    // 默认扫描的燃料上限取 fuel.max(budget)=8，使入口计量开也能扫到恰好够用点（5）。
    let program: Program = r#"
{"session":"tight_fuel","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":2}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",5]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Add ["i","i","one"]
again:0 ! Back "head:0"
done:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = build_verified("tight_fuel", &program);
    let report = sweep(&program, &module).unwrap();
    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 5);
    assert_eq!(on.frames[0].exact_fuel, 5);
    assert!(!on.frames[0].capped);
    assert_eq!(on.frames[0].outcome, Ok(Status::Done(json!(5))));
}

#[test]
fn format_budget_observer_extends_exact_budget_past_used_budget() {
    // Format 不扣减预算，但要求剩余预算不小于小数位数（4）：
    // 先做 1 次强制计费，再 Format(..., 4)，再做 1 次回边（共跑 1 圈）。
    // 实际扣减的预算为 2，但恰好够用的最小预算为 1 + 4 = 5。
    let program: Program = r#"
{"session":"format_meter","entry":"main","layouts":{"bool":"Bool","fix":{"Number":"Fix"},"i32":"I32","text":"Text"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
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
    let module = build_verified("format_meter", &program);
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 5);
    assert_eq!(off.frames[0].exact_fuel, 1);
    assert_eq!(off.frames[0].outcome, Ok(Status::Done(json!(1))));
    assert_eq!(
        site_names(&off.abandoned_sites()),
        BTreeSet::from(["body:0".to_string(), "fmt:0".to_string()])
    );
    assert_eq!(
        site_names(&off.fuel_exhausted_sites()),
        BTreeSet::from(["body:0".to_string()])
    );

    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 5);
    assert_eq!(on.frames[0].exact_fuel, 2);
    assert_eq!(
        site_names(&on.fuel_exhausted_sites()),
        BTreeSet::from(["body:0".to_string(), "again:0".to_string()])
    );
}

#[test]
fn multi_frame_yield_sweeps_every_frame_independently() {
    // 第 0 帧跑 4 次回边后挂起，第 1 帧只跑 2 次回边后返回。
    // 按帧检查点扫描时，第 1 帧独立从 0 扫到 2，不会被第 0 帧的门槛 4 遮住。
    let program: Program = r#"
{"session":"two_frames","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",4]
first:0 - Less ["more","i","limit"]
first:1 - Branch ["more","first.body:0","pause:0"]
first.body:0 ! Add ["i","i","one"]
first.again:0 ! Back "first:0"
pause:0 - Yield
second.init:0 - Int ["limit",6]
second:0 - Less ["more","i","limit"]
second:1 - Branch ["more","second.body:0","done:0"]
second.body:0 ! Add ["i","i","one"]
second.again:0 ! Back "second:0"
done:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = build_verified("two_frames", &program);
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames.len(), 2);
    assert_eq!(off.frames[0].frame, 0);
    assert_eq!(off.frames[0].exact_budget, 4);
    assert_eq!(off.frames[0].exact_fuel, 0);
    assert_eq!(off.frames[0].outcome, Ok(Status::Suspended));
    assert_eq!(off.frames[1].frame, 1);
    assert_eq!(off.frames[1].exact_budget, 2);
    assert_eq!(off.frames[1].exact_fuel, 0);
    assert_eq!(off.frames[1].outcome, Ok(Status::Done(json!(6))));

    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames.len(), 2);
    assert_eq!(on.frames[0].exact_budget, 4);
    assert_eq!(on.frames[0].exact_fuel, 4);
    assert_eq!(on.frames[1].exact_budget, 2);
    assert_eq!(on.frames[1].exact_fuel, 2);
    assert_eq!(
        site_names(&on.frames[0].fuel_exhausted_sites),
        BTreeSet::from(["first.again:0".to_string()])
    );
    assert_eq!(
        site_names(&on.frames[1].fuel_exhausted_sites),
        BTreeSet::from(["second.again:0".to_string()])
    );
}

#[test]
fn before_resume_shares_frame_meter_across_segments() {
    // 第 0 帧跑 1 次回边后挂起；第 1 帧先跑帧首系统（段 0，1 次回边 + 1 次强制计费，无归属），
    // 再恢复主任务（段 1，2 次回边，沿袭入口计量）。
    // 帧首系统不继承主任务的入口归属，因此入口计量开时第 1 帧共需 4 预算、3 燃料（帧首 1 强制 + 主任务 2 回边）。
    let program: Program = r#"
{"session":"before_resume_meter","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":"prep","budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",1]
first:0 - Less ["more","i","limit"]
first:1 - Branch ["more","first.body:0","pause:0"]
first.body:0 ! Add ["i","i","one"]
first.again:0 ! Back "first:0"
pause:0 - Yield
second.init:0 - Int ["limit",3]
second:0 - Less ["more","i","limit"]
second:1 - Branch ["more","second.body:0","done:0"]
second.body:0 ! Add ["i","i","one"]
second.again:0 ! Back "second:0"
done:0 - Return "i"
region prep {"signature":{"params":[],"result":"i32"},"slots":{"k":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
prep.init:0 - Int ["k",0]
prep.init:1 - Int ["one",1]
prep.init:2 - Int ["limit",1]
prep.head:0 - Less ["more","k","limit"]
prep.head:1 - Branch ["more","prep.force:0","prep.done:0"]
prep.force:0 ! Charge {"node":"prep.force","ordinal":0}
prep.body:0 ! Add ["k","k","one"]
prep.again:0 ! Back "prep.head:0"
prep.done:0 - Return "k"
"#
    .parse()
    .unwrap();
    let module = build_verified("before_resume_meter", &program);
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames.len(), 2);
    assert_eq!(off.frames[0].exact_budget, 1);
    assert_eq!(off.frames[0].exact_fuel, 0);
    assert_eq!(off.frames[1].exact_budget, 4);
    assert_eq!(off.frames[1].exact_fuel, 1);
    assert_eq!(
        site_names(&off.frames[1].abandoned_sites),
        BTreeSet::from([
            "prep.force:0".to_string(),
            "prep.again:0".to_string(),
            "second.again:0".to_string(),
        ])
    );
    assert_eq!(
        site_names(&off.frames[1].fuel_exhausted_sites),
        BTreeSet::from(["prep.force:0".to_string()])
    );

    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames.len(), 2);
    assert_eq!(on.frames[0].exact_budget, 1);
    assert_eq!(on.frames[0].exact_fuel, 1);
    assert_eq!(on.frames[1].exact_budget, 4);
    assert_eq!(on.frames[1].exact_fuel, 3);
    assert_eq!(
        site_names(&on.frames[1].fuel_exhausted_sites),
        BTreeSet::from(["prep.force:0".to_string(), "second.again:0".to_string()])
    );
}

#[test]
fn infinite_yield_hits_max_frames_error() {
    let program: Program = r#"
{"session":"inf_yield","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
loop:0 - Yield
again:0 ! Back "loop:0"
"#
    .parse()
    .unwrap();
    let module = build_verified("inf_yield", &program);
    let options = SweepOptions {
        max_frames: 3,
        ..Default::default()
    };
    let err = sweep_with(&program, &module, &options).unwrap_err();
    assert_eq!(err.frame, 3);
    assert!(err.reason.contains("最大帧数上限"), "{err}");
}

/// 构造一个带批量预检守卫（快版与原样副本）的标量循环：
/// 原循环执行 4 圈，每圈 1 次强制计费 + 1 次沿袭入口的回边计费（共 8 次预算、4 次强制燃料、4 次沿袭燃料）。
fn metered_guard_program() -> Program {
    r#"
{"session":"guarded_loop","entry":"main","layouts":{"bool":"Bool","i32":"I32","u64":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"Check"}}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["i",0]
init:1 - Int ["one",1]
init:2 - Int ["limit",4]
head:0 - Less ["more","i","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Charge {"node":"body","ordinal":0}
body:1 ! Add ["i","i","one"]
again:0 ! Back "head:0"
done:0 - Return "i"
"#
    .parse()
    .unwrap()
}

fn guarded_module(program: &Program, guard_budget: u64, guard_owned: u64, guard_inherited: u64, drop_fast_charge: bool) -> Module {
    let fast_charges = if drop_fast_charge {
        // 错误快版：漏掉计费（只留安全加法），用于验证扫描能抓出过松的守卫。
        ""
    } else {
        "  Charge \"Forced\" @\"body:0\" f0\n  Charge \"Inherited\" @\"again:0\" f0\n"
    };
    let body = format!(
        r#"b0():
  v0: i32 = Const 0
  v1: i32 = Const 1
  v2: i32 = Const 4
  v3: u64 = Const {guard_budget}
  v4: u64 = Const {guard_owned}
  v5: u64 = Const {guard_inherited}
  v6: bool = MeterGuard ["v3","v4","v5"]
  Br ["v6",["b1",["v0"]],["b3",["v0"]]]
b1(v7: i32):
  v8: bool = Icmp ["Lt","v7","v2"]
  Br ["v8",["b2",[]],["b5",["v7"]]]
b2():
{fast_charges}  v9: i32, v10: bool = OvArith ["Add","v7","v1"]
  Assume ["Overflow","v10","Range"] @"body:1" f0
  Jump ["b1",["v9"]]
b3(v11: i32):
  v12: bool = Icmp ["Lt","v11","v2"]
  Br ["v12",["b4",[]],["b5",["v11"]]]
b4():
  Charge "Forced" @"body:0" f0
  v13: i32, v14: bool = OvArith ["Add","v11","v1"]
  Check ["Overflow","v14"] @"body:1" f0
  Charge "Inherited" @"again:0" f0
  Jump ["b3",["v13"]]
b5(v15: i32):
  Ret ["v15"]"#
    );
    handwritten(program, &[("main", &body)])
}

#[test]
fn valid_meter_guard_versioning_passes_both_entry_meters() {
    let program = metered_guard_program();
    let module = guarded_module(&program, 8, 4, 4, false);
    verify::verify(&module).unwrap_or_else(|errs| panic!("守卫样例未通过校验：{errs:#?}"));
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    assert_eq!(off.frames[0].exact_budget, 8);
    assert_eq!(off.frames[0].exact_fuel, 4);
    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(on.frames[0].exact_budget, 8);
    assert_eq!(on.frames[0].exact_fuel, 8);
}

#[test]
fn sweep_catches_every_kind_of_ledger_bug() {
    let program = metered_guard_program();
    let base = build_verified("guarded_base", &program);

    // 1. 删除一条计费。
    let mut missing = base.clone();
    for block in &mut missing.functions.get_mut("main").unwrap().blocks {
        block
            .body
            .retain(|inst| !matches!(inst.op, Op::Charge(ChargeClass::Forced)));
    }
    let err = sweep(&program, &missing).unwrap_err();
    assert_eq!(err.mode, EntryMeter::Off);
    assert_eq!(err.frame, 0);

    // 2. 改错计费位点：故障种类相同但位点不同，必须被抓出。
    let mut wrong_site = base.clone();
    for block in &mut wrong_site.functions.get_mut("main").unwrap().blocks {
        for inst in &mut block.body {
            if matches!(inst.op, Op::Charge(ChargeClass::Forced)) {
                inst.at.as_mut().unwrap().site = "wrong:99".parse().unwrap();
            }
        }
    }
    let err = sweep(&program, &wrong_site).unwrap_err();
    assert!(err.reason.contains("故障"), "{err}");

    // 3. 把沿袭入口的计费误标成已归属：入口计量关时就会多扣燃料并提前报 FuelExhausted。
    let mut wrongly_owned = base.clone();
    for block in &mut wrongly_owned.functions.get_mut("main").unwrap().blocks {
        for inst in &mut block.body {
            if inst.op == Op::Charge(ChargeClass::Inherited) {
                inst.op = Op::Charge(ChargeClass::Owned);
            }
        }
    }
    let err = sweep(&program, &wrongly_owned).unwrap_err();
    assert_eq!(err.mode, EntryMeter::Off);

    // 4. 把强制计费误标成沿袭入口：入口计量关时不扣燃料，漏报 FuelExhausted。
    let mut wrongly_inherited = base.clone();
    for block in &mut wrongly_inherited.functions.get_mut("main").unwrap().blocks {
        for inst in &mut block.body {
            if inst.op == Op::Charge(ChargeClass::Forced) {
                inst.op = Op::Charge(ChargeClass::Inherited);
            }
        }
    }
    let err = sweep(&program, &wrongly_inherited).unwrap_err();
    assert_eq!(err.mode, EntryMeter::Off);

    // 5. 守卫预算或已归属燃料差一，且快版省略计费/写错位点：必须被抓出。
    let buggy_fast_drop = guarded_module(&program, 8, 4, 4, true);
    let err = sweep(&program, &buggy_fast_drop).unwrap_err();
    assert!(
        err.reason.contains("余额") || err.reason.contains("结果不同"),
        "{err}"
    );

    // 5a. 守卫预算阈值差一（N_b=7 < 8），快版把回边位点写错：在 (7, 32) 误入快版立即暴露。
    let off_by_one_budget = handwritten(
        &program,
        &[(
            "main",
            r#"b0():
  v0: i32 = Const 0
  v1: i32 = Const 1
  v2: i32 = Const 4
  v3: u64 = Const 7
  v4: u64 = Const 4
  v5: u64 = Const 4
  v6: bool = MeterGuard ["v3","v4","v5"]
  Br ["v6",["b1",["v0"]],["b3",["v0"]]]
b1(v7: i32):
  v8: bool = Icmp ["Lt","v7","v2"]
  Br ["v8",["b2",[]],["b5",["v7"]]]
b2():
  Charge "Forced" @"body:0" f0
  v9: i32, v10: bool = OvArith ["Add","v7","v1"]
  Assume ["Overflow","v10","Range"] @"body:1" f0
  Charge "Inherited" @"wrong.budget:0" f0
  Jump ["b1",["v9"]]
b3(v11: i32):
  v12: bool = Icmp ["Lt","v11","v2"]
  Br ["v12",["b4",[]],["b5",["v11"]]]
b4():
  Charge "Forced" @"body:0" f0
  v13: i32, v14: bool = OvArith ["Add","v11","v1"]
  Check ["Overflow","v14"] @"body:1" f0
  Charge "Inherited" @"again:0" f0
  Jump ["b3",["v13"]]
b5(v15: i32):
  Ret ["v15"]"#,
        )],
    );
    let err = sweep(&program, &off_by_one_budget).unwrap_err();
    assert_eq!(err.budget, 7);
    assert!(err.reason.contains("wrong.budget"), "{err}");

    // 5b. 守卫强制燃料阈值差一（N_f1=3 < 4），快版把强制计费位点写错：在 (32, 3) 误入快版立即暴露。
    let off_by_one_owned_fuel = handwritten(
        &program,
        &[(
            "main",
            r#"b0():
  v0: i32 = Const 0
  v1: i32 = Const 1
  v2: i32 = Const 4
  v3: u64 = Const 8
  v4: u64 = Const 3
  v5: u64 = Const 4
  v6: bool = MeterGuard ["v3","v4","v5"]
  Br ["v6",["b1",["v0"]],["b3",["v0"]]]
b1(v7: i32):
  v8: bool = Icmp ["Lt","v7","v2"]
  Br ["v8",["b2",[]],["b5",["v7"]]]
b2():
  Charge "Forced" @"wrong.fuel:0" f0
  v9: i32, v10: bool = OvArith ["Add","v7","v1"]
  Assume ["Overflow","v10","Range"] @"body:1" f0
  Charge "Inherited" @"again:0" f0
  Jump ["b1",["v9"]]
b3(v11: i32):
  v12: bool = Icmp ["Lt","v11","v2"]
  Br ["v12",["b4",[]],["b5",["v11"]]]
b4():
  Charge "Forced" @"body:0" f0
  v13: i32, v14: bool = OvArith ["Add","v11","v1"]
  Check ["Overflow","v14"] @"body:1" f0
  Charge "Inherited" @"again:0" f0
  Jump ["b3",["v13"]]
b5(v15: i32):
  Ret ["v15"]"#,
        )],
    );
    let err = sweep(&program, &off_by_one_owned_fuel).unwrap_err();
    assert_eq!(err.fuel, 3);
    assert!(err.reason.contains("wrong.fuel"), "{err}");

    // 6. 精确演示"只在入口计量开时暴露的守卫缺陷"：
    //    快版里把 `again:0` 的燃料检查省掉（改用不计燃料的顺序错误），
    //    但 N_b=8, N_f1=4, N_f2=0：入口计量关时 fuel>=4 确实不会在 again:0 耗尽；
    //    入口计量开时在 (budget=8, fuel=4..=7) 误入快版。
    let entry_meter_only_bug = {
        let body = r#"b0():
  v0: i32 = Const 0
  v1: i32 = Const 1
  v2: i32 = Const 4
  v3: u64 = Const 8
  v4: u64 = Const 4
  v5: u64 = Const 0
  v6: bool = MeterGuard ["v3","v4","v5"]
  Br ["v6",["b1",["v0"]],["b3",["v0"]]]
b1(v7: i32):
  v8: bool = Icmp ["Lt","v7","v2"]
  Br ["v8",["b2",[]],["b5",["v7"]]]
b2():
  Charge "Forced" @"body:0" f0
  v9: i32, v10: bool = OvArith ["Add","v7","v1"]
  Assume ["Overflow","v10","Range"] @"body:1" f0
  Charge "Inherited" @"wrong.fast:0" f0
  Jump ["b1",["v9"]]
b3(v11: i32):
  v12: bool = Icmp ["Lt","v11","v2"]
  Br ["v12",["b4",[]],["b5",["v11"]]]
b4():
  Charge "Forced" @"body:0" f0
  v13: i32, v14: bool = OvArith ["Add","v11","v1"]
  Check ["Overflow","v14"] @"body:1" f0
  Charge "Inherited" @"again:0" f0
  Jump ["b3",["v13"]]
b5(v15: i32):
  Ret ["v15"]"#;
        handwritten(&program, &[("main", body)])
    };
    let off_only = SweepOptions {
        modes: vec![EntryMeter::Off],
        ..Default::default()
    };
    // 入口计量关：预算 >= 8 且燃料 >= 4 时不会在快版的 again:0 耗尽，故关模式通过。
    sweep_with(&program, &entry_meter_only_bug, &off_only).unwrap();
    // 入口计量开：预算 >= 8、燃料 4..=7 时误入快版，撞到 wrong.fast:0 立即被抓出！
    let err = sweep(&program, &entry_meter_only_bug).unwrap_err();
    assert_eq!(err.mode, EntryMeter::On);
    assert_eq!(err.frame, 0);
    assert!(err.reason.contains("wrong.fast"), "{err}");

    // 7. 把计费挪到会溢出的检查之后：故障种类与位点顺序改变，必须被抓出。
    let ov_program: Program = r#"
{"session":"order_bug","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"}},"owner":null,"lower":null}
c:0 ! Charge {"node":"c","ordinal":0}
a:0 - Int ["a",2147483647]
a:1 - Int ["b",1]
a:2 ! Add ["a","a","b"]
a:3 - Return "a"
"#
    .parse()
    .unwrap();
    let reordered = handwritten(
        &ov_program,
        &[(
            "main",
            r#"b0():
  v0: i32 = Const 2147483647
  v1: i32 = Const 1
  v2: i32, v3: bool = OvArith ["Add","v0","v1"]
  Check ["Overflow","v3"] @"a:2" f0
  Charge "Forced" @"c:0" f0
  Ret ["v2"]"#,
        )],
    );
    let err = sweep(&ov_program, &reordered).unwrap_err();
    assert_eq!(err.budget, 0);
    assert!(err.reason.contains("故障"), "{err}");

    // 8. 快版里错误 `Assume` 触发陷阱，扫描必须报陷入。
    let bad_assume = handwritten(
        &ov_program,
        &[(
            "main",
            r#"b0():
  Charge "Forced" @"c:0" f0
  v0: i32 = Const 2147483647
  v1: i32 = Const 1
  v2: i32, v3: bool = OvArith ["Add","v0","v1"]
  Assume ["Overflow","v3","Range"] @"a:2" f0
  Ret ["v2"]"#,
        )],
    );
    let err = sweep(&ov_program, &bad_assume).unwrap_err();
    assert!(err.reason.contains("陷入"), "{err}");
}

#[test]
fn plan_points_covers_small_grid_and_large_axes() {
    // 小空间：覆盖整个二维网格 [0..=3] × [0..=2] 与两条充足轴。
    let small = plan_points(3, 2, 10, 10, 256);
    let set: BTreeSet<(u64, u64)> = small.iter().copied().collect();
    assert_eq!(set.len(), small.len(), "点数应已去重");
    for b in 0..=3 {
        assert!(set.contains(&(b, 10)));
        for f in 0..=2 {
            assert!(set.contains(&(b, f)));
        }
    }
    for f in 0..=2 {
        assert!(set.contains(&(10, f)));
    }
    assert!(set.contains(&(10, 10)));

    // 零燃料的大预算：仍是线性，覆盖全部 (0..=500, 0) 与 (0..=500, 1000)。
    let zero_fuel = plan_points(500, 0, 1000, 1000, 256);
    let set: BTreeSet<(u64, u64)> = zero_fuel.iter().copied().collect();
    for b in 0..=500 {
        assert!(set.contains(&(b, 0)));
        assert!(set.contains(&(b, 1000)));
    }

    // 大二维空间：不退化成二次方，仍覆盖全部预算轴、全部燃料轴、四角邻域与比例线。
    let large = plan_points(1000, 600, 10000, 10000, 256);
    assert!(large.len() < 3000, "大空间点数应保持线性：{}", large.len());
    let set: BTreeSet<(u64, u64)> = large.iter().copied().collect();
    for b in 0..=1000 {
        assert!(set.contains(&(b, 10000)));
    }
    for f in 0..=600 {
        assert!(set.contains(&(10000, f)));
        assert!(set.contains(&(f, f)));
    }
    assert!(set.contains(&(0, 0)));
    assert!(set.contains(&(1000, 600)));
    assert!(set.contains(&(999, 600)));
    assert!(set.contains(&(1000, 599)));
}

#[test]
fn exec_samples_pass_ledger_boundary_sweep() {
    let mut saw_abandoned = false;
    let mut saw_fuel = false;
    for (name, program) in programs()
        .into_iter()
        .filter(|(name, _)| name.starts_with("exec/"))
    {
        let module = build_verified(&name, &program);
        let report =
            sweep(&program, &module).unwrap_or_else(|err| panic!("{name} 账本扫描失败：{err}"));
        assert_eq!(report.modes.len(), 2, "{name}");
        saw_abandoned |= !report.abandoned_sites().is_empty();
        saw_fuel |= !report.fuel_exhausted_sites().is_empty();
    }
    assert!(saw_abandoned);
    assert!(saw_fuel);
}

#[test]
fn scalar_math_load_passes_ledger_boundary_sweep() {
    let (_, program) = programs()
        .into_iter()
        .find(|(name, _)| name == "loads/math")
        .unwrap();
    let module = build_verified("loads/math", &program);
    let report = sweep(&program, &module).unwrap();

    let off = report.mode(EntryMeter::Off).unwrap();
    let on = report.mode(EntryMeter::On).unwrap();
    assert_eq!(off.frames.len(), 1);
    assert_eq!(on.frames.len(), 1);
    assert!(!off.frames[0].capped);
    assert!(!on.frames[0].capped);
    assert_eq!(off.frames[0].exact_budget, on.frames[0].exact_budget);
    assert!(off.frames[0].exact_budget > 500);
    assert_eq!(off.frames[0].exact_fuel, 0);
    assert_eq!(on.frames[0].exact_fuel, on.frames[0].exact_budget);
    assert!(!off.abandoned_sites().is_empty());
    assert!(off.fuel_exhausted_sites().is_empty());
    assert!(!on.fuel_exhausted_sites().is_empty());
}

/// 取一个负载样例（展开样例的快捷操作后）。
fn load(name: &str) -> Program {
    let key = format!("loads/{name}");
    programs()
        .into_iter()
        .find(|(other, _)| *other == key)
        .unwrap_or_else(|| panic!("没有样例 {key}"))
        .1
}

/// 构形、校验并做账本边界扫描；扫描报错直接失败。
fn sweep_load(name: &str) -> faux_mid::sweep::SweepReport {
    let program = load(name);
    let module = build_verified(name, &program);
    sweep(&program, &module).unwrap_or_else(|err| panic!("{name} 账本扫描失败：{err}"))
}

/// 一帧的恰好够用点、结局与两本账的耗尽位点。
fn boundary(
    report: &faux_mid::sweep::SweepReport,
    mode: EntryMeter,
) -> (
    u64,
    u64,
    Result<Status, faux_exec::reference::ExecutionFault>,
    BTreeSet<String>,
    BTreeSet<String>,
) {
    let frames = &report.mode(mode).unwrap().frames;
    assert_eq!(frames.len(), 1, "{mode} 的帧数");
    assert!(!frames[0].capped, "{mode} 不该触及上限");
    (
        frames[0].exact_budget,
        frames[0].exact_fuel,
        frames[0].outcome.clone(),
        site_names(&frames[0].abandoned_sites),
        site_names(&frames[0].fuel_exhausted_sites),
    )
}

fn sites(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn calls_load_passes_ledger_boundary_sweep() {
    // 普通调用：每帧 1 次 seed、256 次 pair（各含 2 次 mix）、1 次 finish、256 次回边，共 1026 次计费。
    // 调用的计费位点是原操作位点加一，回边的就是原操作位点。
    let report = sweep_load("calls");
    let abandoned = sites(&[
        "pair.0:1",
        "pair.1:1",
        "tick.1:1",
        "tick.11:1",
        "tick.7:1",
        "tick.9:0",
    ]);
    let (budget, fuel, outcome, off_abandoned, off_fuel) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 1026);
    assert_eq!(fuel, 0);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(off_abandoned, abandoned);
    assert!(off_fuel.is_empty());
    let (budget, fuel, outcome, on_abandoned, on_fuel) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 1026);
    assert_eq!(fuel, 1026);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(on_abandoned, abandoned);
    assert_eq!(on_fuel, abandoned);
}

#[test]
fn patch0_load_passes_ledger_boundary_sweep() {
    // 只把被补丁的那个函数换成直接调用（没有层）：计费次数与 calls 相同，但没有 pair 的两层调用。
    let report = sweep_load("patch0");
    let abandoned = sites(&["tick.1:1", "tick.11:1", "tick.7:1", "tick.9:0"]);
    let (budget, fuel, outcome, off_abandoned, off_fuel) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 1026);
    assert_eq!(fuel, 0);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(off_abandoned, abandoned);
    assert!(off_fuel.is_empty());
    let (budget, fuel, outcome, on_abandoned, on_fuel) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 1026);
    assert_eq!(fuel, 1026);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(on_abandoned, abandoned);
    assert_eq!(on_fuel, abandoned);
}

#[test]
fn patch1_load_passes_ledger_boundary_sweep() {
    // 一层包裹：512 次进入下层各多一次计费，共 1538 次。层区域自带归属，进入下层的计费一律计燃料，
    // 所以入口计量关时燃料只要 512。
    let report = sweep_load("patch1");
    let next = "wrap_hot.Next@patch:first/around:0/layer:0:1";
    let abandoned = sites(&["tick.1:1", "tick.11:1", "tick.7:1", "tick.9:0", next]);
    let (budget, fuel, outcome, off_abandoned, off_fuel) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 1538);
    assert_eq!(fuel, 512);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(off_abandoned, abandoned);
    assert_eq!(off_fuel, sites(&[next]));
    let (budget, fuel, outcome, on_abandoned, on_fuel) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 1538);
    assert_eq!(fuel, 1538);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(on_abandoned, abandoned);
    assert_eq!(on_fuel, abandoned);
}

#[test]
fn patch3_load_passes_ledger_boundary_sweep() {
    // 三层包裹：每圈多三次进入下层，共 2562 次；三层都自带归属，入口计量关时燃料要 3 × 512。
    let report = sweep_load("patch3");
    let layers = [
        "wrap_hot.Next@patch:first/around:0/layer:0:1",
        "wrap_hot.Next@patch:second/around:0/layer:1:1",
        "wrap_hot.Next@patch:third/around:0/layer:2:1",
    ];
    let mut abandoned = sites(&["tick.1:1", "tick.11:1", "tick.7:1", "tick.9:0"]);
    abandoned.extend(sites(&layers));
    let (budget, fuel, outcome, off_abandoned, off_fuel) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 2562);
    assert_eq!(fuel, 1536);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(off_abandoned, abandoned);
    assert_eq!(off_fuel, sites(&layers));
    let (budget, fuel, outcome, on_abandoned, on_fuel) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 2562);
    assert_eq!(fuel, 2562);
    assert_eq!(outcome, Ok(Status::Done(json!(833))));
    assert_eq!(on_abandoned, abandoned);
    assert_eq!(on_fuel, abandoned);
}

/// 有归属的调用者带进的无归属被调者：被调者里的计费按已归属计燃料，入口计量关时也一样。
#[test]
fn callee_inherits_metering_owner_from_its_caller() {
    let program: Program = r#"
{"session":"inherited_owner","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":"owner","lower":null}
main.call:0 ! Call ["v","inner",{}]
main.out:0 - Return "v"
region inner {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
inner.zero:0 - Int ["i",0]
inner.limit:0 - Int ["limit",2]
inner.one:0 - Int ["one",1]
inner.head:0 - Less ["more","i","limit"]
inner.test:0 - Branch ["more","inner.body:0","inner.end:0"]
inner.body:0 ! Add ["i","i","one"]
inner.again:0 ! Back "inner.head:0"
inner.end:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = build_verified("inherited_owner", &program);
    let report = sweep(&program, &module).unwrap();
    // 1 次调用计费加 2 次回边计费；三者都计燃料，两种入口计量下都是 3 和 3。
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, mode);
        assert_eq!(budget, 3, "{mode}");
        assert_eq!(fuel, 3, "{mode}");
        assert_eq!(outcome, Ok(Status::Done(json!(2))));
        let charged = sites(&["inner.again:0", "main.call:1"]);
        assert_eq!(abandoned, charged, "{mode}");
        assert_eq!(exhausted, charged, "{mode}");
    }
}

/// 两个可写实参互相重叠：重叠门禁在计费之前，预算为零时也报重叠而不是账本耗尽。
#[test]
fn call_overlap_gate_precedes_the_charge() {
    let program: Program = r#"
{"session":"call_gate","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{"cell":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.res:0 - Resource ["p","cell"]
main.call:0 ! Call ["v","inner",{"a":"p","b":"p"}]
main.out:0 - Return "v"
region inner {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
inner.read:0 ! Read ["v","a"]
inner.out:0 - Return "v"
"#
    .parse()
    .unwrap();
    let module = build_verified("call_gate", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frames = &report.mode(mode).unwrap().frames;
        assert_eq!(frames.len(), 1);
        let fault = frames[0].outcome.clone().unwrap_err();
        assert_eq!(fault.kind, Fault::OverlappingInout, "{mode}");
        assert_eq!(fault.site.to_string(), "main.call:0", "{mode}");
        // 门禁在计费之前：一次计费都没发生。
        assert!(frames[0].abandoned_sites.is_empty(), "{mode}");
        assert!(frames[0].fuel_exhausted_sites.is_empty(), "{mode}");
    }
}

/// 进入下层按替换后的完整窗口做重叠门禁：没替换的窗口项也要算进去。
#[test]
fn next_overlap_gate_covers_the_complete_window() {
    let program: Program = r#"
{"session":"layer_window","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{"left":["i32",1],"right":["i32",2]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Inout":"i32"},"s":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.left:0 - Resource ["r","left"]
main.right:0 - Resource ["s","right"]
main.call:0 ! Call ["v","layer",{"a":"r","b":"s"}]
main.out:0 - Return "v"
region layer {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":"mod","lower":"inner"}
layer.next:0 ! Next ["v",{"a":"b"}]
layer.out:0 - Return "v"
region inner {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
inner.read:0 ! Read ["v","a"]
inner.out:0 - Return "v"
"#
    .parse()
    .unwrap();
    let module = build_verified("layer_window", &program);
    let report = sweep(&program, &module).unwrap();
    // 只替换了 a，它取的是 b 的位置，于是完整窗口里 a 与 b 是同一个位置。
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frames = &report.mode(mode).unwrap().frames;
        assert_eq!(frames.len(), 1);
        let fault = frames[0].outcome.clone().unwrap_err();
        assert_eq!(fault.kind, Fault::OverlappingInout, "{mode}");
        assert_eq!(fault.site.to_string(), "layer.next:0", "{mode}");
        assert_eq!(
            site_names(&frames[0].abandoned_sites),
            sites(&["main.call:1"]),
            "{mode}"
        );
    }
    // 入口计量开时，调用者这次计费也计燃料；关时不计。
    assert_eq!(boundary(&report, EntryMeter::Off).1, 0);
    assert_eq!(boundary(&report, EntryMeter::On).1, 1);
}

/// 调用返回平铺多叶的值：两个叶都经调用边落到结果槽。
#[test]
fn call_returns_a_flattened_value_intact() {
    let program: Program = r#"
{"session":"record_result","entry":"main","layouts":{"bool":"Bool","i32":"I32","Point":{"Record":{"left":"i32","right":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"expected":{"Value":"Point"},"one":{"Value":"i32"},"p":{"Value":"Point"},"same":{"Value":"bool"},"two":{"Value":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.call:0 ! Call ["p","make",{}]
main.one:0 - Int ["one",1]
main.two:0 - Int ["two",2]
main.expected:0 - PackRecord ["expected",{"left":"one","right":"two"}]
main.eq:0 - Equal ["same","p","expected",false]
main.test:0 - Branch ["same","main.yes:0","main.no:0"]
main.yes:0 - Int ["v",1]
main.yes:1 - Return "v"
main.no:0 - Int ["v",0]
main.no:1 - Return "v"
region make {"signature":{"params":[],"result":"Point"},"slots":{"one":{"Value":"i32"},"p":{"Value":"Point"},"two":{"Value":"i32"}},"owner":null,"lower":null}
make.one:0 - Int ["one",1]
make.two:0 - Int ["two",2]
make.rec:0 - PackRecord ["p",{"left":"one","right":"two"}]
make.out:0 - Return "p"
"#
    .parse()
    .unwrap();
    let module = build_verified("record_result", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let (budget, _, outcome, abandoned, _) = boundary(&report, mode);
        assert_eq!(budget, 1, "{mode}");
        // 与独立构造的期望记录相等：两个叶及其顺序都经调用边原样传来。
        assert_eq!(outcome, Ok(Status::Done(json!(1))), "{mode}");
        assert_eq!(abandoned, sites(&["main.call:1"]), "{mode}");
    }
}

/// 平铺多叶的值参数：两个叶都按值传进被调者。
#[test]
fn call_passes_a_flattened_value_intact() {
    let program: Program = r#"
{"session":"pass_record","entry":"main","layouts":{"bool":"Bool","i32":"I32","Point":{"Record":{"left":"i32","right":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"one":{"Value":"i32"},"p":{"Value":"Point"},"two":{"Value":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.one:0 - Int ["one",1]
main.two:0 - Int ["two",2]
main.rec:0 - PackRecord ["p",{"left":"one","right":"two"}]
main.call:0 ! Call ["v","take",{"q":"p"}]
main.out:0 - Return "v"
region take {"signature":{"params":[["q",{"Value":"Point"}]],"result":"i32"},"slots":{"expected":{"Value":"Point"},"one":{"Value":"i32"},"same":{"Value":"bool"},"two":{"Value":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
take.one:0 - Int ["one",1]
take.two:0 - Int ["two",2]
take.expected:0 - PackRecord ["expected",{"left":"one","right":"two"}]
take.eq:0 - Equal ["same","q","expected",false]
take.test:0 - Branch ["same","take.yes:0","take.no:0"]
take.yes:0 - Int ["v",9]
take.yes:1 - Return "v"
take.no:0 - Int ["v",8]
take.no:1 - Return "v"
"#
    .parse()
    .unwrap();
    let module = build_verified("pass_record", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let (budget, _, outcome, abandoned, _) = boundary(&report, mode);
        assert_eq!(budget, 1, "{mode}");
        // 被调者收到与期望记录相等的值，走 yes 分支返回 9。
        assert_eq!(outcome, Ok(Status::Done(json!(9))), "{mode}");
        assert_eq!(abandoned, sites(&["main.call:1"]), "{mode}");
    }
}

/// 只有一个可写实参：不发重叠门禁，只在原位点计一次费。
#[test]
fn single_writable_argument_skips_the_overlap_gate() {
    let program: Program = r#"
{"session":"single_inout","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{"cell":["i32",5]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.res:0 - Resource ["p","cell"]
main.call:0 ! Call ["v","inner",{"a":"p"}]
main.out:0 - Return "v"
region inner {"signature":{"params":[["a",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
inner.read:0 ! Read ["v","a"]
inner.out:0 - Return "v"
"#
    .parse()
    .unwrap();
    let module = build_verified("single_inout", &program);
    let report = sweep(&program, &module).unwrap();
    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 1);
    assert_eq!(fuel, 0);
    assert_eq!(outcome, Ok(Status::Done(json!(5))));
    assert_eq!(abandoned, sites(&["main.call:1"]));
    assert!(exhausted.is_empty());
    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 1);
    assert_eq!(fuel, 1);
    assert_eq!(outcome, Ok(Status::Done(json!(5))));
    assert_eq!(abandoned, sites(&["main.call:1"]));
    assert_eq!(exhausted, sites(&["main.call:1"]));
}

/// 层体里的调用与进入下层按层自己的归属计燃料，调用者那条按沿袭入口算。
#[test]
fn call_inside_a_layer_body_uses_the_layer_owner() {
    let program: Program = r#"
{"session":"layer_calls","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main.call:0 ! Call ["v","layer",{}]
main.out:0 - Return "v"
region layer {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"},"w":{"Value":"i32"}},"owner":"mod","lower":"inner"}
layer.call:0 ! Call ["w","other",{}]
layer.next:0 ! Next ["v",{}]
layer.out:0 - Return "v"
region other {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
other.n:0 - Int ["n",4]
other.out:0 - Return "n"
region inner {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
inner.n:0 - Int ["n",7]
inner.out:0 - Return "n"
"#
    .parse()
    .unwrap();
    let module = build_verified("layer_calls", &program);
    let report = sweep(&program, &module).unwrap();
    // 三处计费：调用者那次沿袭入口，层体里的调用与进入下层按层归属。
    let all = sites(&["layer.call:1", "layer.next:1", "main.call:1"]);
    let owned = sites(&["layer.call:1", "layer.next:1"]);
    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 3);
    assert_eq!(fuel, 2);
    assert_eq!(outcome, Ok(Status::Done(json!(7))));
    assert_eq!(abandoned, all);
    assert_eq!(exhausted, owned);
    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 3);
    assert_eq!(fuel, 3);
    assert_eq!(outcome, Ok(Status::Done(json!(7))));
    assert_eq!(abandoned, all);
    assert_eq!(exhausted, all);
}

/// 被调者会挂起：调用带帧状态，两帧各自扫一遍账本边界。
#[test]
fn suspending_callee_sweeps_across_the_suspension() {
    let program: Program = r#"
{"session":"suspending_call","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main.call:0 ! Call ["v","pause",{}]
main.out:0 - Return "v"
region pause {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
pause.n:0 - Int ["n",3]
pause.y:0 - Yield
pause.out:0 - Return "n"
"#
    .parse()
    .unwrap();
    let module = build_verified("suspending_call", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frames = &report.mode(mode).unwrap().frames;
        assert_eq!(frames.len(), 2, "{mode}");
        // 第一帧挂在让出点之前：只有调用那一次计费。
        assert_eq!(frames[0].outcome, Ok(Status::Suspended), "{mode}");
        assert_eq!(frames[0].exact_budget, 1, "{mode}");
        assert_eq!(
            site_names(&frames[0].abandoned_sites),
            sites(&["main.call:1"]),
            "{mode}"
        );
        // 第二帧从恢复点接着跑完，不再计费。
        assert_eq!(frames[1].outcome, Ok(Status::Done(json!(3))), "{mode}");
        assert_eq!(frames[1].exact_budget, 0, "{mode}");
        let metered = if mode == EntryMeter::Off { 0 } else { 1 };
        assert_eq!(frames[0].exact_fuel, metered, "{mode}");
    }
}

#[test]
fn default_layers_and_yields_pass_ledger_boundary_sweep() {
    let program = programs()
        .into_iter()
        .find(|(name, _)| name == "exec/default")
        .unwrap()
        .1;
    let module = build_verified("default", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frames = &report.mode(mode).unwrap().frames;
        assert_eq!(frames.len(), 3, "{mode}");
        assert_eq!(frames[0].outcome, Ok(Status::Suspended), "{mode}");
        assert_eq!(frames[1].outcome, Ok(Status::Suspended), "{mode}");
        assert_eq!(frames[2].outcome, Ok(Status::Done(json!(6))), "{mode}");
        assert_eq!(frames[0].exact_budget, 3, "{mode}");
        assert_eq!(frames[1].exact_budget, 1, "{mode}");
        assert_eq!(frames[2].exact_budget, 0, "{mode}");
        assert_eq!(
            site_names(&frames[0].abandoned_sites),
            sites(&["args.default:1", "invoke:1", "old.next:1"]),
            "{mode}"
        );
        assert_eq!(
            site_names(&frames[1].abandoned_sites),
            sites(&["body.echo:1"]),
            "{mode}"
        );
        assert!(frames[2].abandoned_sites.is_empty(), "{mode}");
        let metered = u64::from(mode == EntryMeter::On);
        assert_eq!(frames[0].exact_fuel, 1 + 2 * metered, "{mode}");
        assert_eq!(frames[1].exact_fuel, 1, "{mode}");
        assert_eq!(frames[2].exact_fuel, 0, "{mode}");
    }
}

#[test]
fn task_worker_passes_ledger_boundary_sweep() {
    let mut program = load("tasks");
    program.config.entry = "drive".into();
    program.config.before_resume = None;
    let config = serde_json::to_string(&program.config).unwrap();
    let extra: Program = format!(
        "{config}\nregion drive {{\"signature\":{{\"params\":[],\"result\":\"i32\"}},\"slots\":{{\"last\":{{\"Value\":\"bool\"}},\"r\":{{\"Value\":\"i32\"}},\"v\":{{\"Value\":\"i32\"}}}},\"owner\":null,\"lower\":null}}\ndrive.v:0 - Int [\"v\",5]\ndrive.last:0 - Const [\"last\",false]\ndrive.call:0 ! Call [\"r\",\"worker\",{{\"last\":\"last\",\"value\":\"v\"}}]\ndrive.out:0 - Return \"r\"\n"
    )
    .parse()
    .unwrap();
    program.regions.extend(extra.regions);
    let module = build_verified("task worker", &program);
    let report = sweep(&program, &module).unwrap();
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let frames = &report.mode(mode).unwrap().frames;
        assert_eq!(frames.len(), 2, "{mode}");
        assert_eq!(frames[0].outcome, Ok(Status::Suspended), "{mode}");
        assert_eq!(frames[1].outcome, Ok(Status::Done(json!(20))), "{mode}");
        assert_eq!(frames[0].exact_budget, 1, "{mode}");
        assert_eq!(frames[1].exact_budget, 0, "{mode}");
        assert_eq!(
            site_names(&frames[0].abandoned_sites),
            sites(&["drive.call:1"]),
            "{mode}"
        );
        assert!(frames[1].abandoned_sites.is_empty(), "{mode}");
        assert_eq!(
            frames[0].exact_fuel,
            u64::from(mode == EntryMeter::On),
            "{mode}"
        );
        assert_eq!(frames[1].exact_fuel, 0, "{mode}");
    }
}

/// 无归属区域里的 ChargeNext 与 GuardInout(_, true) 仍按强制计费，入口计量关时也耗尽燃料。
#[test]
fn unowned_guard_and_next_charges_are_forced() {
    let program: Program = r#"
{"session":"forced_charges","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{"left":["i32",5],"right":["i32",6]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"q":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.left:0 - Resource ["p","left"]
main.right:0 - Resource ["q","right"]
main.guard:0 ! GuardInout [["p","q"],true]
main.next:0 ! ChargeNext
main.read:0 ! Read ["v","p"]
main.out:0 - Return "v"
"#
    .parse()
    .unwrap();
    let module = build_verified("forced_charges", &program);
    let report = sweep(&program, &module).unwrap();
    let charged = sites(&["main.guard:1", "main.next:1"]);
    for mode in [EntryMeter::Off, EntryMeter::On] {
        let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, mode);
        assert_eq!(budget, 2, "{mode}");
        assert_eq!(fuel, 2, "{mode}");
        assert_eq!(outcome, Ok(Status::Done(json!(5))), "{mode}");
        assert_eq!(abandoned, charged, "{mode}");
        assert_eq!(exhausted, charged, "{mode}");
    }
}

/// 无归属的层区域：进入下层的计费沿袭入口，不是强制。
#[test]
fn unowned_layer_next_charge_inherits_the_entry_meter() {
    let program: Program = r#"
{"session":"unowned_layer","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main.call:0 ! Call ["v","layer",{}]
main.out:0 - Return "v"
region layer {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":"inner"}
layer.next:0 ! Next ["v",{}]
layer.out:0 - Return "v"
region inner {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
inner.n:0 - Int ["n",6]
inner.out:0 - Return "n"
"#
    .parse()
    .unwrap();
    let module = build_verified("unowned_layer", &program);
    let report = sweep(&program, &module).unwrap();
    let charged = sites(&["layer.next:1", "main.call:1"]);
    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 2);
    assert_eq!(fuel, 0);
    assert_eq!(outcome, Ok(Status::Done(json!(6))));
    assert_eq!(abandoned, charged);
    assert!(exhausted.is_empty());

    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 2);
    assert_eq!(fuel, 2);
    assert_eq!(outcome, Ok(Status::Done(json!(6))));
    assert_eq!(abandoned, charged);
    assert_eq!(exhausted, charged);

    // 把进入下层那一次计费改成强制：两种入口计量下的燃料就分叉，扫描必须当场报出来。
    let mut mutated = module.clone();
    let mut changed = false;
    for block in &mut mutated.functions.get_mut("layer").unwrap().blocks {
        for inst in &mut block.body {
            if let Op::Charge(class) = &mut inst.op
                && inst
                    .at
                    .as_ref()
                    .is_some_and(|at| at.site.to_string() == "layer.next:1")
            {
                *class = ChargeClass::Forced;
                changed = true;
            }
        }
    }
    assert!(changed, "没有找到进入下层那一次计费");
    assert!(sweep(&program, &mutated).is_err());
}

/// 被调者自带归属时用自己的归属计燃料，不用调用者的。
#[test]
fn callee_own_owner_overrides_the_caller_metering() {
    let program: Program = r#"
{"session":"owned_callee","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
main.call:0 ! Call ["v","owned",{}]
main.out:0 - Return "v"
region owned {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":"mod","lower":null}
owned.init:0 - Int ["i",0]
owned.limit:0 - Int ["limit",2]
owned.one:0 - Int ["one",1]
owned.head:0 - Less ["more","i","limit"]
owned.test:0 - Branch ["more","owned.body:0","owned.end:0"]
owned.body:0 ! Add ["i","i","one"]
owned.again:0 ! Back "owned.head:0"
owned.end:0 - Return "i"
"#
    .parse()
    .unwrap();
    let module = build_verified("owned_callee", &program);
    let report = sweep(&program, &module).unwrap();
    let charged = sites(&["main.call:1", "owned.again:0"]);
    let owned = sites(&["owned.again:0"]);
    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::Off);
    assert_eq!(budget, 3);
    assert_eq!(fuel, 2);
    assert_eq!(outcome, Ok(Status::Done(json!(2))));
    assert_eq!(abandoned, charged);
    assert_eq!(exhausted, owned);

    let (budget, fuel, outcome, abandoned, exhausted) = boundary(&report, EntryMeter::On);
    assert_eq!(budget, 3);
    assert_eq!(fuel, 3);
    assert_eq!(outcome, Ok(Status::Done(json!(2))));
    assert_eq!(abandoned, charged);
    assert_eq!(exhausted, charged);
}
