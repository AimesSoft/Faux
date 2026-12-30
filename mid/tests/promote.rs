mod common;

use common::*;
use faux_exec::{ir::Program, model::Fault, reference::Status};
use faux_mid::{
    build,
    eval::Differ,
    inline::{self, Options},
    ir::*,
    promote::{self, Keep},
    sweep::sweep,
    verify,
};
use serde_json::json;
use std::collections::BTreeMap;

const HEAD: &str = r#"{"session":"promote","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"opt":{"Sum":{"none":"unit","some":"i32"}},"Pair":{"Record":{"x":"i32","y":"i32"}},"Ints":{"Array":"i32"}},"resources":{"seed":["i32",3]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}"#;

fn program(text: &str) -> Program {
    format!("{HEAD}\n{text}").parse().unwrap()
}

fn shape(name: &str, program: &Program) -> Module {
    let module = build::module(program).unwrap_or_else(|err| panic!("{name}：{err}"));
    verify::verify(&module).unwrap_or_else(|errors| panic!("{name} 构形未通过校验：{errors:#?}"));
    module
}

/// 提升后的模块与参考执行器逐帧一致；返回各帧的结局。
fn matches(
    name: &str,
    program: &Program,
    module: &Module,
) -> Vec<Result<Status, faux_exec::reference::ExecutionFault>> {
    let mut differ = Differ::new(program, module).unwrap();
    differ
        .run_metered(program.config.budget, program.config.fuel)
        .unwrap_or_else(|err| panic!("{name}：{err}"))
        .into_iter()
        .map(|frame| frame.outcome)
        .collect()
}

fn locals(module: &Module) -> usize {
    module
        .functions
        .values()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.body)
        .filter(|inst| matches!(inst.op, Op::Local(_)))
        .count()
}

fn main_locals(module: &Module) -> usize {
    module.functions["main"]
        .blocks
        .iter()
        .flat_map(|block| &block.body)
        .filter(|inst| matches!(inst.op, Op::Local(_)))
        .count()
}

fn count(module: &Module, test: impl Fn(&Op) -> bool) -> usize {
    module
        .functions
        .values()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.body)
        .filter(|inst| test(&inst.op))
        .count()
}

/// 用一个程序检查单个局部的结论；返回提升后的模块。
fn only(name: &str, program: &Program, expected: Option<Keep>) -> Module {
    let module = shape(name, program);
    let verdicts = promote::analyze(&module);
    let main: Vec<_> = verdicts.iter().filter(|v| v.function == "main").collect();
    assert!(!main.is_empty(), "{name}：没有局部");
    for verdict in main {
        assert_eq!(verdict.keep, expected, "{name}：{}", verdict.local);
    }
    let output = promote::run(&module).unwrap_or_else(|err| panic!("{name}：{err}"));
    verify::verify(&output.module).unwrap();
    let before = locals(&module);
    let after = locals(&output.module);
    assert_eq!(after, if expected.is_none() { 0 } else { before }, "{name}");
    if expected.is_some() {
        assert_eq!(module, output.module, "{name}：不提升的模块不应改动");
    }
    output.module
}

fn done(value: serde_json::Value) -> Result<Status, faux_exec::reference::ExecutionFault> {
    Ok(Status::Done(value))
}

// —— 每一类不提升的局部 ——

#[test]
fn array_locals_are_not_flat() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"Ints"},"p":{"Inout":"Ints"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["a",[1,2]]
main:1 - Local ["p","a"]
main:2 - Int ["x",0]
main:3 - Return "x"
"#,
    );
    let module = only("数组局部", &program, Some(Keep::NotFlat));
    matches("数组局部", &program, &module);
}

#[test]
fn places_passed_to_uninlined_calls_are_not_promoted() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"p":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["a",7]
main:1 - Local ["p","a"]
main:2 ! Call ["x","peek",{"p":"p"}]
main:5 - Return "x"
region peek {"signature":{"params":[["p",{"Inout":"i32"}]],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
peek:0 ! Read ["x","p"]
peek:1 - Return "x"
"#,
    );
    let module = only("传给调用", &program, Some(Keep::Escapes));
    assert_eq!(matches("传给调用", &program, &module), vec![done(json!(7))]);
}

#[test]
fn places_flowing_into_block_parameters_are_not_promoted() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"limit":{"Value":"i32"},"p":{"Inout":"i32"},"v":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Int ["a",1]
main:1 - Int ["limit",5]
main:2 - Local ["p","a"]
loop:0 ! Read ["v","p"]
loop:1 ! Add ["v","v","a"]
loop:2 - Local ["p","v"]
loop:3 - Less ["more","v","limit"]
loop:4 - Branch ["more","again:0","end:0"]
again:0 ! Back "loop:0"
end:0 - Return "v"
"#,
    );
    let module = only("流入块参数", &program, Some(Keep::FlowsToBlock));
    assert_eq!(
        matches("流入块参数", &program, &module),
        vec![done(json!(5))]
    );
}

#[test]
fn places_live_in_frame_states_are_not_promoted() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"p":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["a",4]
main:1 - Local ["p","a"]
main:2 - Yield
main:3 ! Read ["v","p"]
main:4 - Return "v"
"#,
    );
    let module = only("帧状态", &program, Some(Keep::InFrameState));
    assert_eq!(
        matches("帧状态", &program, &module),
        vec![Ok(Status::Suspended), done(json!(4))]
    );
}

#[test]
fn locals_that_exist_across_a_suspension_are_not_promoted() {
    // 局部在挂起之后已经不用，帧状态里没有它，但参考执行器的世界里仍有，提升会让世界对不上。
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"p":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["a",4]
main:1 - Local ["p","a"]
main:2 ! Read ["v","p"]
main:3 - Yield
main:4 - Return "v"
"#,
    );
    let module = only("越过挂起", &program, Some(Keep::Suspends));
    assert_eq!(
        matches("越过挂起", &program, &module),
        vec![Ok(Status::Suspended), done(json!(4))]
    );
}

#[test]
fn a_host_that_releases_locals_at_suspension_gets_them_promoted() {
    // `spent` 不越过让出，`kept` 越过；宿主挂起时收回取不到的局部，只有后者还要留在世界里。
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"one":{"Value":"i32"},"kept":{"Inout":"i32"},"spent":{"Inout":"i32"},"v":{"Value":"i32"},"w":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["one",1]
main:1 - Local ["kept","one"]
main:2 - Local ["spent","one"]
main:3 ! Read ["v","spent"]
main:4 ! Add ["v","v","one"]
main:5 ! Write ["spent","v"]
main:6 ! Read ["v","spent"]
main:7 - Yield
main:8 ! Read ["w","kept"]
main:9 ! Add ["v","v","w"]
main:10 - Return "v"
"#,
    );
    let module = shape("宿主收回", &program);
    assert_eq!(locals(&promote::step(&module).unwrap().module), 2);
    let output = promote::step_with(&module, promote::Suspended::Released).unwrap().module;
    verify::verify(&output).unwrap();
    assert_eq!(locals(&output), 1);
    let mut session = faux_mid::eval::Session::new(&output, &program).unwrap();
    let meter = || faux_exec::reference::FrameMeter { budget: 64, fuel: 64 };
    session.root("main", 0, false, meter()).unwrap().unwrap();
    assert_eq!(session.tasks().unwrap().len(), 1);
    session.step(&[], vec![], meter()).unwrap().unwrap();
    assert_eq!(session.tasks().unwrap().len(), 0);
}

/// 手写的优化形：一个函数 `main`，会话头沿用 `HEAD`。
fn ir(body: &str) -> Module {
    format!(
        r#"{HEAD}
func main {{"header":{{"signature":{{"params":[],"result":"i32"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}}]}}
{body}"#
    )
    .parse()
    .unwrap()
}

fn verdict_of(module: &Module) -> Option<Keep> {
    verify::verify_structure(module).unwrap();
    let verdicts = promote::analyze(module);
    assert_eq!(verdicts.len(), 1);
    verdicts[0].keep
}

#[test]
fn any_access_after_take_local_keeps_the_local() {
    // 执行形不允许取走之后再读，只有手写的优化形走得到这里。
    let module = ir(r#"b0():
  v0: i32 = Const 7
  v1: inout "i32" = Local ["v0"] @"l:0" f0
  v2: bool = CanTakeLocal "v1"
  Check ["InvalidLocation","v2"] @"t:0" f0
  v3: i32 = TakeLocal "v1" @"t:0" f0
  v4: bool = Valid "v1"
  Check ["InvalidLocation","v4"] @"r:0" f0
  v5: i32 = Load "v1"
  Ret ["v5"]
"#);
    assert_eq!(verdict_of(&module), Some(Keep::AccessAfterTake));
    let module = ir(r#"b0():
  v0: i32 = Const 7
  v1: inout "i32" = Local ["v0"] @"l:0" f0
  Jump ["b1",[]]
b1():
  v2: bool = CanTakeLocal "v1"
  Check ["InvalidLocation","v2"] @"t:0" f0
  v3: i32 = TakeLocal "v1" @"t:0" f0
  v4: bool = Const false
  Br ["v4",["b1",[]],["b2",[]]]
b2():
  Ret ["v3"]
"#);
    assert_eq!(
        verdict_of(&module),
        Some(Keep::AccessAfterTake),
        "取走在循环里，下一圈还会访问"
    );
}

#[test]
fn take_local_without_later_access_is_promoted() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"p":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["a",7]
main:1 - Local ["p","a"]
main:2 ! TakeLocal ["x","p"]
main:5 - Return "x"
"#,
    );
    let module = only("取走", &program, None);
    assert_eq!(matches("取走", &program, &module), vec![done(json!(7))]);
}

#[test]
fn taking_a_derived_place_keeps_the_local() {
    let module = ir(r#"b0():
  v0: i32 = Const 1
  v1: i32 = Const 2
  v2: inout "Pair" = Local ["v0","v1"] @"l:0" f0
  v3: bool = Valid "v2"
  Check ["InvalidLocation","v3"] @"f:0" f0
  v4: inout "i32" = ProjField ["v2","x"]
  v5: bool = CanTakeLocal "v4"
  Check ["InvalidLocation","v5"] @"t:0" f0
  v6: i32 = TakeLocal "v4" @"t:0" f0
  Ret ["v6"]
"#);
    assert_eq!(verdict_of(&module), Some(Keep::TakesDerived));
}

const SUM_HEAD: &str = r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"o":{"Value":"opt"},"o2":{"Value":"opt"},"p":{"Inout":"opt"},"q":{"Inout":"i32"},"v":{"Value":"i32"},"w":{"Value":"i32"}},"owner":null,"lower":null}"#;

#[test]
fn writes_through_a_case_place_keep_the_local() {
    let program = program(&format!(
        r#"{SUM_HEAD}
main:0 - Const ["o",{{"some":3}}]
main:1 - Local ["p","o"]
main:2 ! Case ["q","p","some"]
main:3 - Int ["w",9]
main:4 ! Write ["q","w"]
main:5 ! Read ["v","q"]
main:6 - Return "v"
"#
    ));
    let module = only("经分支写", &program, Some(Keep::CaseWrite));
    assert_eq!(matches("经分支写", &program, &module), vec![done(json!(9))]);
}

#[test]
fn a_case_place_outliving_a_write_to_the_sum_keeps_the_local() {
    let program = program(&format!(
        r#"{SUM_HEAD}
main:0 - Const ["o",{{"some":3}}]
main:1 - Local ["p","o"]
main:2 ! Case ["q","p","some"]
main:3 - Const ["o2",{{"some":5}}]
main:4 ! Write ["p","o2"]
main:5 ! Read ["v","q"]
main:6 - Return "v"
"#
    ));
    let module = only("分支位置活过写", &program, Some(Keep::CaseOutlivesWrite));
    assert_eq!(
        matches("分支位置活过写", &program, &module),
        vec![done(json!(5))]
    );
}

#[test]
fn reading_a_case_place_is_promoted_through_payloads() {
    let program = program(&format!(
        r#"{SUM_HEAD}
main:0 - Const ["o",{{"some":3}}]
main:1 - Local ["p","o"]
main:2 ! Case ["q","p","some"]
main:3 ! Read ["v","q"]
main:4 - Const ["o2",{{"none":{{}}}}]
main:5 ! Write ["p","o2"]
main:6 - Return "v"
"#
    ));
    let module = only("读分支位置", &program, None);
    assert!(count(&module, |op| matches!(op, Op::Payload(..))) >= 1);
    assert_eq!(
        matches("读分支位置", &program, &module),
        vec![done(json!(3))]
    );
}

#[test]
fn writing_the_whole_sum_before_a_new_case_place_is_promoted() {
    let program = program(&format!(
        r#"{SUM_HEAD}
main:0 - Const ["o",{{"none":{{}}}}]
main:1 - Local ["p","o"]
main:2 - Const ["o2",{{"some":8}}]
main:3 ! Write ["p","o2"]
main:4 ! Case ["q","p","some"]
main:5 ! Read ["v","q"]
main:6 - Return "v"
"#
    ));
    let module = only("写后建分支位置", &program, None);
    assert_eq!(
        matches("写后建分支位置", &program, &module),
        vec![done(json!(8))]
    );
}

#[test]
fn a_wrong_case_still_faults_after_promotion() {
    let program = program(&format!(
        r#"{SUM_HEAD}
main:0 - Const ["o",{{"none":{{}}}}]
main:1 - Local ["p","o"]
main:2 ! Case ["q","p","some"]
main:3 ! Read ["v","q"]
main:4 - Return "v"
"#
    ));
    let module = only("错分支", &program, None);
    let outcomes = matches("错分支", &program, &module);
    assert_eq!(
        outcomes[0].as_ref().unwrap_err().kind,
        Fault::InvalidLocation
    );
}

// —— 提升的局部 ——

#[test]
fn loop_carried_locals_get_block_parameters() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"limit":{"Value":"i32"},"zero":{"Value":"i32"},"one":{"Value":"i32"},"acc":{"Inout":"i32"},"i":{"Inout":"i32"},"a":{"Value":"i32"},"k":{"Value":"i32"},"more":{"Value":"bool"},"r":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["limit",5]
main:1 - Int ["zero",0]
main:2 - Int ["one",1]
main:3 - Local ["acc","zero"]
main:4 - Local ["i","zero"]
loop:0 ! Read ["a","acc"]
loop:1 ! Read ["k","i"]
loop:2 ! Add ["a","a","k"]
loop:3 ! Write ["acc","a"]
loop:4 ! Add ["k","k","one"]
loop:5 ! Write ["i","k"]
loop:6 - Less ["more","k","limit"]
loop:7 - Branch ["more","again:0","end:0"]
again:0 ! Back "loop:0"
end:0 ! Read ["r","acc"]
end:1 - Return "r"
"#,
    );
    let module = only("循环局部", &program, None);
    assert_eq!(
        count(&module, |op| matches!(op, Op::Load(_) | Op::Store(..))),
        0
    );
    assert_eq!(
        matches("循环局部", &program, &module),
        vec![done(json!(10))]
    );
    sweep(&program, &module).unwrap();
}

#[test]
fn record_fields_are_tracked_per_leaf() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"y":{"Inout":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"},"whole":{"Value":"Pair"}},"owner":null,"lower":null}
main:0 - Const ["v",{"x":1,"y":2}]
main:1 - Local ["p","v"]
main:2 ! Field ["x","p","x"]
main:3 ! Field ["y","p","y"]
main:4 ! Read ["a","x"]
main:5 ! Read ["b","y"]
main:6 ! Add ["a","a","b"]
main:7 ! Write ["y","a"]
main:8 ! Read ["whole","p"]
main:9 ! Field ["x","p","x"]
main:10 ! Read ["b","x"]
main:11 ! Add ["a","a","b"]
main:12 - Return "a"
"#,
    );
    let module = only("记录字段", &program, None);
    assert_eq!(matches("记录字段", &program, &module), vec![done(json!(4))]);
}

#[test]
fn branches_that_merge_get_one_parameter_per_changed_leaf() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"},"c":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Const ["v",{"x":1,"y":2}]
main:1 - Local ["p","v"]
main:2 - Int ["a",10]
main:3 - Less ["c","a","a"]
main:4 - Branch ["c","main.yes:0","main.no:0"]
main.yes:0 ! Field ["x","p","x"]
main.yes:1 ! Write ["x","a"]
main.yes:2 - Jump "main.end:0"
main.no:0 - Int ["b",1]
main.no:1 - Jump "main.end:0"
main.end:0 ! Field ["x","p","x"]
main.end:1 ! Read ["a","x"]
main.end:2 ! Field ["x","p","y"]
main.end:3 ! Read ["b","x"]
main.end:4 ! Add ["a","a","b"]
main.end:5 - Return "a"
"#,
    );
    let module = only("分支汇合", &program, None);
    let params: usize = module.functions["main"]
        .blocks
        .iter()
        .map(|b| b.params.len())
        .sum();
    // 只有 x 一叶在两侧不同；y 在两侧相同，汇合参数被消掉。
    assert_eq!(params, 1);
    assert_eq!(matches("分支汇合", &program, &module), vec![done(json!(3))]);
}

// —— 与内联的配合 ——

fn inlined(name: &str, program: &Program) -> Module {
    let module = shape(name, program);
    inline::run(&module, Options::load()).unwrap().module
}

#[test]
fn inlined_overlap_gates_over_promoted_locals_fold_to_constants() {
    let text = |second: &str| {
        program(&format!(
            r#"region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"a":{{"Value":"i32"}},"b":{{"Value":"i32"}},"p":{{"Inout":"i32"}},"q":{{"Inout":"i32"}},"x":{{"Value":"i32"}}}},"owner":null,"lower":null}}
main:0 - Int ["a",1]
main:1 - Int ["b",2]
main:2 - Local ["p","a"]
main:3 - Local ["q","b"]
main:4 ! Call ["x","swap",{{"a":"p","b":"{second}"}}]
main:7 - Return "x"
region swap {{"signature":{{"params":[["a",{{"Inout":"i32"}}],["b",{{"Inout":"i32"}}]],"result":"i32"}},"slots":{{"x":{{"Value":"i32"}},"y":{{"Value":"i32"}}}},"owner":null,"lower":null}}
swap:0 ! Read ["x","a"]
swap:1 ! Read ["y","b"]
swap:2 ! Write ["a","y"]
swap:3 ! Write ["b","x"]
swap:4 ! Add ["x","x","y"]
swap:5 - Return "x"
"#
        ))
    };
    let separate = text("q");
    let module = inlined("互不重叠", &separate);
    assert!(count(&module, |op| matches!(op, Op::Disjoint(_))) >= 1);
    let output = promote::run(&module).unwrap();
    assert_eq!(locals(&output.module), 0);
    assert_eq!(count(&output.module, |op| matches!(op, Op::Disjoint(_))), 0);
    assert_eq!(
        matches("互不重叠", &separate, &output.module),
        vec![done(json!(3))]
    );

    let aliased = text("p");
    let module = inlined("同一局部", &aliased);
    let output = promote::run(&module).unwrap();
    assert_eq!(main_locals(&output.module), 0);
    assert_eq!(count(&output.module, |op| matches!(op, Op::Disjoint(_))), 0);
    let outcomes = matches("同一局部", &aliased, &output.module);
    assert_eq!(
        outcomes[0].as_ref().unwrap_err().kind,
        Fault::OverlappingInout
    );
}

#[test]
fn callee_locals_with_their_own_activation_are_promoted_and_left_on_return() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"av":{"Value":"i32"},"a":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["av",7]
main:1 - Local ["a","av"]
main:2 ! Call ["x","callee",{"p":"av"}]
main:5 ! Read ["x","a"]
main:6 - Return "x"
region callee {"signature":{"params":[["p",{"Value":"i32"}]],"result":"i32"},"slots":{"a":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
callee:0 - Local ["a","p"]
callee:1 ! TakeLocal ["x","a"]
callee:3 - Return "x"
"#,
    );
    let module = inlined("被调者的局部", &program);
    assert_eq!(main_locals(&module), 2);
    let output = promote::run(&module).unwrap();
    assert_eq!(main_locals(&output.module), 0);
    assert_eq!(
        matches("被调者的局部", &program, &output.module),
        vec![done(json!(7))]
    );
}

#[test]
fn promoted_assumptions_over_structural_validity_keep_their_evidence() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"p":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["a",5]
main:1 - Local ["p","a"]
main:2 ! Read ["x","p"]
main:3 - Return "x"
"#,
    );
    let mut module = shape("断言", &program);
    faux_mid::checks::eliminate(&mut module);
    verify::verify(&module).unwrap();
    assert!(count(&module, |op| matches!(op, Op::Assume(..))) >= 1);
    let output = promote::run(&module).unwrap();
    assert_eq!(
        matches("断言", &program, &output.module),
        vec![done(json!(5))]
    );
}

// —— 样例整体 ——

fn all_modules() -> Vec<(String, Program, Module)> {
    programs()
        .into_iter()
        .map(|(name, program)| {
            let module = shape(&name, &program);
            (name, program, module)
        })
        .collect()
}

#[test]
fn every_sample_matches_exec_after_promotion_alone_and_after_inlining() {
    for (name, program, module) in all_modules() {
        let promoted = promote::run(&module).unwrap_or_else(|err| panic!("{name}：{err}"));
        matches(&name, &program, &promoted.module);
        let inlined = inline::run(&module, Options::load()).unwrap().module;
        let promoted = promote::run(&inlined).unwrap_or_else(|err| panic!("{name}：{err}"));
        matches(&name, &program, &promoted.module);
    }
}

#[test]
fn promoted_samples_pass_the_ledger_boundary_sweep() {
    let mut promoted_any = 0;
    for (name, program, module) in all_modules() {
        let inlined = inline::run(&module, Options::load()).unwrap().module;
        let output = promote::run(&inlined).unwrap();
        promoted_any += output.verdicts.iter().filter(|v| v.keep.is_none()).count();
        sweep(&program, &output.module).unwrap_or_else(|err| panic!("{name} 账本扫描失败：{err}"));
    }
    assert!(promoted_any >= 2, "样例里至少提升了 fields 的局部");
}

/// 一个局部的初值全来自函数参数。
fn is_parameter_local(function: &Function, inst: &Inst) -> bool {
    let Op::Local(init) = &inst.op else {
        return false;
    };
    let params: Vec<ValueId> = function.blocks[0].params.iter().map(|(v, _)| *v).collect();
    !init.is_empty() && init.iter().all(|value| params.contains(value))
}

#[test]
fn every_parameter_local_is_promoted_unless_it_falls_in_a_listed_class() {
    let loaded = compile_demo();
    let mut modules = all_modules();
    modules.push((
        "demo".into(),
        loaded.program.clone(),
        shape("demo", &loaded.program),
    ));
    // 参数提供首个局部，迭代产生新的位置。回边使它流入块参数。
    let loop_param = program(r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["a",1]
main:1 ! Call ["x","counter",{"a":"a"}]
main:5 - Return "x"
region counter {"signature":{"params":[["a",{"Value":"i32"}]],"result":"i32"},"slots":{"limit":{"Value":"i32"},"p":{"Inout":"i32"},"v":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
counter:0 - Int ["limit",5]
counter:1 - Local ["p","a"]
loop:0 ! Read ["v","p"]
loop:1 ! Add ["v","v","a"]
loop:2 - Local ["p","v"]
loop:3 - Less ["more","v","limit"]
loop:4 - Branch ["more","again:0","end:0"]
again:0 ! Back "loop:0"
end:0 - Return "v"
"#);
    let module = shape("loop-param", &loop_param);
    assert_eq!(matches("循环参数", &loop_param, &module), vec![done(json!(5))]);
    modules.push(("loop-param".into(), loop_param, module));
    let mut promoted = 0;
    let mut kept: BTreeMap<String, Option<Keep>> = BTreeMap::new();
    for (name, _, module) in &modules {
        let verdicts = promote::analyze(module);
        for verdict in &verdicts {
            let function = &module.functions[&verdict.function];
            let inst = function
                .blocks
                .iter()
                .flat_map(|block| &block.body)
                .find(|inst| inst.results.first().map(|r| r.0) == Some(verdict.local))
                .unwrap();
            if !is_parameter_local(function, inst) {
                continue;
            }
            match verdict.keep {
                None => promoted += 1,
                Some(keep) => {
                    kept.insert(
                        format!("{name}/{}/{}", verdict.function, verdict.local),
                        Some(keep),
                    );
                    assert!(
                        matches!(keep, Keep::NotFlat | Keep::FlowsToBlock),
                        "{name}/{}/{} 的参数局部因 {keep:?} 没有提升",
                        verdict.function,
                        verdict.local
                    );
                }
            }
        }
    }
    assert!(promoted >= 30, "参数局部提升了 {promoted} 个");
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.values().any(|k| *k == Some(Keep::NotFlat)));
    assert!(kept.values().any(|k| *k == Some(Keep::FlowsToBlock)));
}

#[test]
fn the_demo_matches_exec_after_promotion() {
    let loaded = compile_demo();
    let module = shape("demo", &loaded.program);
    let output = promote::run(&module).unwrap();
    let before = locals(&module);
    let after = locals(&output.module);
    assert!(before > 100 && after <= 12, "{before} -> {after}");
    run_demo(&loaded, &output.module, 12).unwrap_or_else(|err| panic!("提升后的演示程序：{err}"));
    let inlined = inline::run(&module, Options::load()).unwrap().module;
    let output = promote::run(&inlined).unwrap();
    run_demo(&loaded, &output.module, 12)
        .unwrap_or_else(|err| panic!("内联并提升后的演示程序：{err}"));
}

#[test]
fn locals_of_an_inlined_activation_are_promoted_in_a_function_that_suspends() {
    // 被调者的激活在挂起前已经离场，它的局部不在挂起的世界里；函数自己的局部还在，照旧保留。
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"av":{"Value":"i32"},"a":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["av",7]
main:1 - Local ["a","av"]
main:2 ! Call ["x","callee",{"p":"av"}]
main:5 - Yield
main:6 - Return "x"
region callee {"signature":{"params":[["p",{"Value":"i32"}]],"result":"i32"},"slots":{"a":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
callee:0 - Local ["a","p"]
callee:1 ! Read ["x","a"]
callee:2 - Return "x"
"#,
    );
    let module = inlined("挂起函数里的被调者局部", &program);
    assert_eq!(main_locals(&module), 2);
    let output = promote::run(&module).unwrap();
    assert_eq!(main_locals(&output.module), 1);
    assert_eq!(
        matches("挂起函数里的被调者局部", &program, &output.module),
        vec![Ok(Status::Suspended), done(json!(7))]
    );
}
