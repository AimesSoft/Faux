mod common;

use common::programs;
use faux_exec::{
    abi::{Domain, EntryKey, EntryKind, Fact, Meter},
    ir::Program,
    reference::{FrameMeter, Status, Task},
};
use faux_mid::{
    build,
    eval::{Differ, Machine},
    facts::Facts,
    inline::{self, Options},
    ir::{BlockId, FrameId, Module, Op, Term},
    transform_log::{Change, Checker, Kind},
    verify,
};
use serde_json::json;

fn calls(module: &Module) -> usize {
    module
        .functions
        .values()
        .flat_map(|function| &function.blocks)
        .filter(|block| matches!(block.end.term, Term::Call { .. }))
        .count()
}

fn shape(program: &Program) -> Module {
    let module = build::module(program).unwrap();
    verify::verify(&module).unwrap();
    module
}

fn optimized(program: &Program, options: Options) -> inline::Output {
    let before = shape(program);
    let after = inline::run(&before, options).unwrap();
    verify::verify(&after.module).unwrap();
    let mut checker = Checker::default();
    checker.register(Kind::Inline, inline::check_inline);
    checker.check(&before, &after.module, &after.log).unwrap();
    after
}

fn matches(name: &str, program: &Program, module: &Module) {
    let mut differ = Differ::new(program, module).unwrap();
    let frames = differ
        .run_metered(program.config.budget, program.config.fuel)
        .unwrap_or_else(|err| panic!("{name}：{err}"));
    assert!(!frames.is_empty(), "{name}");
}

fn sized_callee(size: usize) -> Program {
    let slots = (0..size)
        .map(|index| format!("\"x{index}\":{{\"Value\":\"i32\"}}"))
        .collect::<Vec<_>>()
        .join(",");
    let steps = (0..size)
        .map(|index| format!("leaf:{index} - Int [\"x{index}\",{index}]"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        r#"{{"session":"size","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":256,"fuel":256}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"x":{{"Value":"i32"}}}},"owner":null,"lower":null}}
main:0 ! Call ["x","leaf",{{}}]
main:3 - Return "x"
region leaf {{"signature":{{"params":[],"result":"i32"}},"slots":{{{slots}}},"owner":null,"lower":null}}
{steps}
leaf:{size} - Return "x0""#
    )
    .parse()
    .unwrap()
}

#[test]
fn budget_includes_the_boundary_and_excludes_larger_callees() {
    for (size, expected) in [(64, 0), (65, 1)] {
        let program = sized_callee(size);
        let before = shape(&program);
        assert_eq!(calls(&before), 1);
        let after = optimized(&program, Options::load());
        assert_eq!(calls(&after.module), expected, "{size} 条指令");
        assert_eq!(after.log.entries.len(), usize::from(expected == 0));
        matches("预算边界", &program, &after.module);
    }
}

#[test]
fn full_version_inlines_large_callees_but_not_cycles_or_layers() {
    let program = sized_callee(65);
    assert_eq!(calls(&optimized(&program, Options::full()).module), 0);
    assert_eq!(
        calls(&optimized(&program, Options::interpreter_to_native()).module),
        1
    );
    assert_eq!(
        calls(
            &optimized(
                &program,
                Options {
                    places: false,
                    budget: Some(256),
                    native_callee: true,
                    caller: None,
                    layers: false,
                },
            )
            .module
        ),
        1
    );

    let recursive: Program = r#"{"session":"recursive","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! Call ["x","a",{}]
main:3 - Return "x"
region a {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
a:0 ! Call ["x","b",{}]
a:3 - Return "x"
region b {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
b:0 ! Call ["x","a",{}]
b:3 - Return "x"
region lower {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
lower:0 - Int ["x",1]
lower:2 - Return "x"
region layered {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":"lower"}
layered:0 - Int ["x",2]
layered:2 - Return "x"
"#
    .parse()
    .unwrap();
    let after = optimized(&recursive, Options::full());
    assert_eq!(calls(&after.module), 3);
    let mut layered = sized_callee(65);
    let config = serde_json::to_string(&layered.config).unwrap();
    let extra: Program = format!(
        "{config}\nregion lower {{\"signature\":{{\"params\":[],\"result\":\"i32\"}},\"slots\":{{\"x\":{{\"Value\":\"i32\"}}}},\"owner\":null,\"lower\":null}}\nlower:0 - Int [\"x\",1]\nlower:2 - Return \"x\"\nregion layered {{\"signature\":{{\"params\":[],\"result\":\"i32\"}},\"slots\":{{\"x\":{{\"Value\":\"i32\"}}}},\"owner\":null,\"lower\":\"lower\"}}\nlayered:0 - Int [\"x\",2]\nlayered:1 - Return \"x\""
    )
    .parse()
    .unwrap();
    layered.regions.extend(extra.regions);
    let mut layered = shape(&layered);
    let call = layered.functions.get_mut("main").unwrap().blocks[0]
        .end
        .term
        .clone();
    let Term::Call {
        args, state, next, ..
    } = call
    else {
        unreachable!()
    };
    layered.functions.get_mut("main").unwrap().blocks[0]
        .end
        .term = Term::Call {
        callee: "layered".into(),
        args,
        state,
        next,
    };
    assert_eq!(
        calls(&inline::run(&layered, Options::full()).unwrap().module),
        1
    );
}

#[test]
fn nested_inlining_updates_inherited_charge_classes() {
    let program: Program = r#"{"session":"inline_charges","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":"main","lower":null}
main:0 ! Call ["x","middle",{}]
main:3 - Return "x"
region middle {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
middle:0 ! Call ["x","leaf",{}]
middle:3 - Return "x"
region leaf {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
leaf:0 ! Call ["x","base",{}]
leaf:3 - Return "x"
region base {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
base:0 - Int ["x",1]
base:2 - Return "x"
"#
    .parse()
    .unwrap();
    let after = optimized(&program, Options::full());
    assert_eq!(calls(&after.module), 0);
    for block in &after.module.functions["main"].blocks {
        for inst in &block.body {
            if let Op::Charge(class) = inst.op {
                assert_eq!(class, faux_mid::ir::ChargeClass::Owned);
            }
        }
    }
    let mut differ = Differ::new(&program, &after.module).unwrap();
    let frames = differ.run_metered(16, 2).unwrap();
    let fault = frames.last().unwrap().outcome.as_ref().unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::FuelExhausted);
    assert_eq!(fault.site.to_string(), "leaf:1");
    let mut differ = Differ::new(&program, &after.module).unwrap();
    let frames = differ.run_metered(16, 3).unwrap();
    assert_eq!(frames.last().unwrap().outcome, Ok(Status::Done(json!(1))));
}

/// 记录的取用顺序可以不同，按集合比较。
fn record_summary(
    record: &faux_mid::facts::Record,
) -> (
    std::collections::BTreeSet<Fact>,
    std::collections::BTreeSet<(String, Fact)>,
    Option<Fact>,
) {
    (
        record.used().iter().cloned().collect(),
        record.sites().iter().cloned().collect(),
        record.identity_key().cloned(),
    )
}

#[test]
fn merged_records_match_full_inlining_on_every_sample() {
    for (name, program) in programs() {
        let (module, records) = build::module_with(&program, &SessionFacts).unwrap();
        let merged = inline::full_records(&module, records.clone()).unwrap();
        let output = inline::run_with_records(&module, records, Options::full()).unwrap();
        for (id, record) in &output.records {
            assert_eq!(record_summary(record), record_summary(&merged[id]), "{name} {id}");
        }
    }
}

#[test]
fn cyclic_call_graphs_still_process_callees_before_callers() {
    let program: Program = r#"{"session":"inline_cycles","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! Call ["x","a",{}]
main:3 - Return "x"
region a {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
a:0 ! Call ["x","b",{}]
a:3 ! Call ["x","x",{}]
a:6 - Return "x"
region b {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
b:0 ! Call ["x","a",{}]
b:3 - Return "x"
region x {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
x:0 ! Call ["x","c",{}]
x:3 ! Call ["x","e",{}]
x:6 - Return "x"
region c {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
c:0 ! Call ["x","d",{}]
c:3 - Return "x"
region d {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
d:0 ! Call ["x","c",{}]
d:3 - Return "x"
region e {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
e:0 - Int ["x",1]
e:2 - Return "x"
"#
    .parse()
    .unwrap();
    let (module, records) = build::module_with(&program, &SessionFacts).unwrap();
    let merged = inline::full_records(&module, records.clone()).unwrap();
    let output = inline::run_with_records(&module, records, Options::full()).unwrap();
    verify::verify(&output.module).unwrap();
    // 只并记录的捷径与真正展开得到的记录逐函数相同。
    for (id, record) in &output.records {
        assert_eq!(record_summary(record), record_summary(&merged[id]), "{id}");
    }
    assert_eq!(calls(&output.module), 7);
    assert!(
        !output.module.functions["a"]
            .blocks
            .iter()
            .any(|block| { matches!(&block.end.term, Term::Call { callee, .. } if callee == "e") })
    );
    assert!(
        output.records["a"]
            .used()
            .contains(&Fact::Region("e".into()))
    );
    assert!(
        !output.records["a"]
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Callee(key) if key.region == "e"))
    );
}

#[test]
fn calls_with_backedges_or_suspension_are_not_leaf_callees() {
    let program: Program = r#"{"session":"eligibility","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! Call ["x","loop",{}]
main:3 ! Call ["x","wait",{}]
main:6 - Return "x"
region loop {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
loop:0 - Int ["x",0]
loop:1 ! Back "loop:0"
region wait {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
wait:0 - Yield
wait:1 - Int ["x",1]
wait:3 - Return "x"
"#
    .parse()
    .unwrap();
    let after = optimized(&program, Options::full());
    assert_eq!(calls(&after.module), 2);
    assert!(after.log.entries.is_empty());
}

#[test]
fn full_version_inlines_loops_and_reclassesifies_their_backedge_charges() {
    let program: Program = r#"{"session":"inline_loop","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":3,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":"main","lower":null}
main:0 ! Call ["x","loop",{}]
main:3 - Return "x"
region loop {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"sum":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
loop:0 - Int ["i",0]
loop:1 - Int ["sum",0]
loop:2 - Int ["one",1]
loop:3 - Int ["limit",3]
loop:4 ! Add ["sum","sum","i"]
loop:5 ! Add ["i","i","one"]
loop:6 - Less ["more","i","limit"]
loop:7 - Branch ["more","again:0","end:0"]
again:0 ! Back "loop:4"
end:0 - Return "sum"
"#
    .parse()
    .unwrap();
    assert_eq!(calls(&optimized(&program, Options::load()).module), 1);
    let after = optimized(&program, Options::full());
    assert_eq!(calls(&after.module), 0);
    let mut differ = Differ::new(&program, &after.module).unwrap();
    let frames = differ.run_metered(3, 3).unwrap();
    assert_eq!(frames.last().unwrap().outcome, Ok(Status::Done(json!(3))));
    let mut differ = Differ::new(&program, &after.module).unwrap();
    let frames = differ.run_metered(3, 2).unwrap();
    let fault = frames.last().unwrap().outcome.as_ref().unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::FuelExhausted);
    assert_eq!(fault.site.to_string(), "again:0");
}

#[test]
fn every_eligible_sample_call_disappears_bottom_up() {
    for (name, program) in programs() {
        let before = shape(&program);
        let after = optimized(&program, Options::load());
        for (id, function) in &before.functions {
            for block in &function.blocks {
                let Term::Call {
                    callee,
                    state: None,
                    ..
                } = &block.end.term
                else {
                    continue;
                };
                let callee = &after.module.functions[callee];
                let instructions = callee
                    .blocks
                    .iter()
                    .map(|block| block.body.len())
                    .sum::<usize>();
                let leaf = callee.blocks.iter().all(|block| {
                    !matches!(
                        block.end.term,
                        Term::Call { .. } | Term::Next { .. } | Term::Yield { .. }
                    )
                });
                let acyclic = {
                    let mut edges = vec![vec![]; callee.blocks.len()];
                    for (index, block) in callee.blocks.iter().enumerate() {
                        for target in targets(&block.end.term) {
                            if let Some(target) = callee.blocks.iter().position(|b| b.id == target)
                            {
                                edges[index].push(target);
                            }
                        }
                    }
                    !has_cycle(&edges)
                };
                let inline = callee.header.lower.is_none() && leaf && acyclic && instructions <= 64;
                let inlined_here = after.log.entries.iter().any(|entry| {
                    if entry.function != *id {
                        return false;
                    }
                    let Change::Inline { call, frame } = &entry.change else {
                        return false;
                    };
                    *call == block.id
                        && after.module.functions[id].frames[frame.0 as usize].region
                            == callee.frames[0].region
                });
                assert_eq!(
                    inlined_here, inline,
                    "{name}/{id} 的 {}",
                    callee.frames[0].region
                );
                if inline {
                    let site = block.end.at.as_ref().unwrap().site.clone();
                    assert!(!after.module.functions[id].blocks.iter().any(|candidate| {
                        candidate.end.at.as_ref().is_some_and(|at| at.site == site)
                            && matches!(candidate.end.term, Term::Call { .. })
                    }));
                }
            }
        }
        matches(&name, &program, &after.module);
    }
}

#[test]
fn evaluator_counts_all_budgeted_sample_calls_as_zero() {
    let (_, program) = programs()
        .into_iter()
        .find(|(name, _)| name == "loads/calls")
        .unwrap();
    let before = shape(&program);
    let after = optimized(&program, Options::load());
    assert_eq!(calls(&after.module), 0);
    for module in [&before, &after.module] {
        let mut differ = Differ::new(&program, module).unwrap();
        differ.record_entries();
        differ
            .run_metered(program.config.budget, program.config.fuel)
            .unwrap();
        let recording = differ.take_recording().unwrap();
        if std::ptr::eq(module, &before) {
            for region in ["seed", "pair", "mix", "finish"] {
                assert!(recording.count(region) > 0, "{region}");
            }
        } else {
            for region in ["seed", "pair", "mix", "finish"] {
                assert_eq!(recording.count(region), 0, "{region}");
            }
        }
    }
}

fn targets(term: &Term) -> Vec<BlockId> {
    match term {
        Term::Br(_, a, b) => vec![a.block, b.block],
        Term::Jump(target)
        | Term::Yield { next: target, .. }
        | Term::Call { next: target, .. }
        | Term::Next { next: target, .. } => vec![target.block],
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![normal.target.block, exhausted.target.block],
        Term::Ret(_) => vec![],
    }
}

fn has_cycle(edges: &[Vec<usize>]) -> bool {
    fn visit(edges: &[Vec<usize>], node: usize, state: &mut [u8]) -> bool {
        state[node] = 1;
        for &next in &edges[node] {
            if state[next] == 1 || state[next] == 0 && visit(edges, next, state) {
                return true;
            }
        }
        state[node] = 2;
        false
    }
    (0..edges.len()).any(|node| visit(edges, node, &mut vec![0; edges.len()]))
}

const LOCALS: &str = r#"{"session":"inline_locals","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"i32"},"av":{"Value":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["av",7]
main:1 - Local ["a","av"]
main:2 ! Call ["x","callee",{"p":"av"}]
main:5 ! Read ["x","a"]
main:6 - Return "x"
region callee {"signature":{"params":[["p",{"Value":"i32"}]],"result":"i32"},"slots":{"a":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
callee:0 - Local ["a","p"]
callee:1 ! TakeLocal ["x","a"]
callee:3 - Return "x"
"#;

#[test]
fn inlined_locals_have_their_own_activation_and_are_left_on_return() {
    let program: Program = LOCALS.parse().unwrap();
    let after = optimized(&program, Options::load());
    assert_eq!(calls(&after.module), 0);
    assert!(
        after.module.functions["main"]
            .blocks
            .iter()
            .flat_map(|b| &b.body)
            .any(|inst| {
                matches!(
                    inst.op,
                    Op::EnterInline(FrameId(1)) | Op::LeaveInline(FrameId(1))
                )
            })
    );
    let mut differ = Differ::new(&program, &after.module).unwrap();
    let frames = differ.run_metered(64, 64).unwrap();
    assert_eq!(frames.last().unwrap().outcome, Ok(Status::Done(json!(7))));
}

#[test]
fn inlined_suspended_frames_resume_in_both_directions() {
    let program: Program = r#"{"session":"inline_resume","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"source":{"Value":"i32"},"local":{"Inout":"i32"},"out":{"Value":"i32"},"after":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["source",12]
main:1 - Local ["local","source"]
main:2 ! Call ["out","leaf",{"value":"local"}]
main:5 - Yield
main:6 ! Read ["after","local"]
main:7 ! Add ["result","out","after"]
main:8 - Return "result"
region leaf {"signature":{"params":[["value",{"Inout":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
leaf:0 ! Read ["out","value"]
leaf:1 - Return "out"
"#
    .parse()
    .unwrap();
    let before = shape(&program);
    let after = inline::run(&before, Options::load()).unwrap().module;
    verify::verify(&after).unwrap();
    assert_eq!(calls(&after), 0);

    let machine = Machine::new(&after, &program);
    let mut differ = Differ::new(&program, &after).unwrap();
    assert_eq!(
        differ.advance(16, 8).unwrap().outcome,
        Ok(Status::Suspended)
    );
    let exec_task = differ.reference.task.clone();
    let eval_task = Task {
        session: program.config.session.clone(),
        schema: "exec.1".into(),
        segments: differ.tested.segments(&machine).unwrap(),
    };

    let mut exec_restored = differ.reference.clone();
    exec_restored.task = eval_task;
    exec_restored.world = differ.tested.world.clone();
    exec_restored.serial = differ.tested.serial;
    let mut exec_meter = FrameMeter {
        budget: 16,
        fuel: 8,
    };
    assert_eq!(
        exec_restored
            .advance_metered(&program, &mut vec![], &mut exec_meter, 0)
            .unwrap(),
        Ok(Status::Done(json!(24)))
    );

    let mut eval_restored = machine
        .restore(&exec_task, differ.reference.frame, differ.reference.serial)
        .unwrap();
    eval_restored.world = differ.reference.world.clone();
    let mut eval_meter = FrameMeter {
        budget: 16,
        fuel: 8,
    };
    assert_eq!(
        eval_restored
            .advance_metered(&machine, &mut eval_meter, 0)
            .unwrap(),
        Status::Done(json!(24))
    );
    assert_eq!(
        (exec_meter.budget, exec_meter.fuel),
        (eval_meter.budget, eval_meter.fuel)
    );
}

#[test]
fn inline_log_rejects_a_changed_call_phase() {
    let program = sized_callee(4);
    let before = shape(&program);
    let mut after = inline::run(&before, Options::load()).unwrap();
    let caller = after.module.functions.get_mut("main").unwrap();
    caller.blocks[0]
        .body
        .retain(|inst| !matches!(inst.op, Op::Charge(_)));
    let mut checker = Checker::default();
    checker.register(Kind::Inline, inline::check_inline);
    assert!(checker.check(&before, &after.module, &after.log).is_err());
}

#[test]
fn inline_log_rejects_a_changed_callee_site() {
    let program: Program = LOCALS.parse().unwrap();
    let before = shape(&program);
    let mut after = inline::run(&before, Options::load()).unwrap();
    let site = after
        .module
        .functions
        .get_mut("main")
        .unwrap()
        .blocks
        .iter_mut()
        .flat_map(|block| block.body.iter_mut())
        .filter_map(|inst| inst.at.as_mut())
        .find(|at| at.site.node == "callee")
        .unwrap();
    site.site = "changed:0".parse().unwrap();
    let mut checker = Checker::default();
    checker.register(Kind::Inline, inline::check_inline);
    assert!(checker.check(&before, &after.module, &after.log).is_err());
}

#[test]
fn inline_keeps_overlap_and_charge_ahead_of_the_callee() {
    let program: Program = r#"{"session":"inline_phases","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"left":["i32",4],"right":["i32",9]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"i32"},"b":{"Inout":"i32"},"x":{"Value":"i32"}},"owner":"main","lower":null}
main:0 - Resource ["a","left"]
main:1 - Resource ["b","right"]
main:2 ! Call ["x","read",{"a":"a","b":"b"}]
main:5 - Return "x"
region read {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
read:0 ! Read ["x","a"]
read:1 - Return "x"
"#
    .parse()
    .unwrap();
    let after = optimized(&program, Options::load());
    assert_eq!(calls(&after.module), 0);
    for (budget, fuel, kind, site) in [
        (0, 0, faux_exec::model::Fault::Abandoned, "main:3"),
        (1, 0, faux_exec::model::Fault::FuelExhausted, "main:3"),
    ] {
        let mut differ = Differ::new(&program, &after.module).unwrap();
        let frames = differ.run_metered(budget, fuel).unwrap();
        let fault = frames.last().unwrap().outcome.as_ref().unwrap_err();
        assert_eq!(fault.kind, kind);
        assert_eq!(fault.site.to_string(), site);
    }
    let mut differ = Differ::new(&program, &after.module).unwrap();
    let frames = differ.run_metered(2, 1).unwrap();
    assert_eq!(frames.last().unwrap().outcome, Ok(Status::Done(json!(4))));

    let mut aliased = program.clone();
    if let faux_exec::ir::Op::Call(_, _, args) =
        &mut aliased.regions.get_mut("main").unwrap().steps[2].op
    {
        args.insert("b".into(), "a".into());
    }
    let after = optimized(&aliased, Options::load());
    let mut differ = Differ::new(&aliased, &after.module).unwrap();
    let frames = differ.run_metered(0, 0).unwrap();
    let fault = frames.last().unwrap().outcome.as_ref().unwrap_err();
    assert_eq!(fault.kind, faux_exec::model::Fault::OverlappingInout);
    assert_eq!(fault.site.to_string(), "main:2");
}

#[test]
fn inlined_callee_faults_keep_their_original_sites() {
    let program: Program = r#"{"session":"inline_fault","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":2,"fuel":2}
region main {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! Call ["x","leaf",{}]
main:3 - Return "x"
region leaf {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"},"y":{"Value":"i32"},"z":{"Value":"i32"}},"owner":null,"lower":null}
leaf:0 - Int ["x",2147483647]
leaf:1 - Int ["y",1]
leaf:2 ! Add ["z","x","y"]
leaf:3 - Return "z"
"#
    .parse()
    .unwrap();
    let after = optimized(&program, Options::load());
    assert_eq!(calls(&after.module), 0);
    for (budget, kind, site) in [
        (0, faux_exec::model::Fault::Abandoned, "main:1"),
        (1, faux_exec::model::Fault::Overflow, "leaf:2"),
    ] {
        let mut differ = Differ::new(&program, &after.module).unwrap();
        let frames = differ.run_metered(budget, 2).unwrap();
        let fault = frames.last().unwrap().outcome.as_ref().unwrap_err();
        assert_eq!(fault.kind, kind);
        assert_eq!(fault.site.to_string(), site);
    }
}

struct SessionFacts;

impl Facts for SessionFacts {
    fn get(&self, key: &Fact) -> Option<String> {
        matches!(key, Fact::Region(_)).then(|| "schema".into())
    }

    fn site_fact(&self, _site: &faux_exec::ir::Site) -> Option<Fact> {
        None
    }

    fn callee(&self, region: &String) -> Option<Fact> {
        Some(Fact::Callee(EntryKey {
            region: region.into(),
            instance: vec![],
            domain: Domain::Sim,
            meter: Meter::Base,
            kind: EntryKind::Call,
        }))
    }
}

#[test]
fn inlining_replaces_the_callee_premise_with_its_recorded_facts() {
    let program = sized_callee(4);
    let (module, records) = build::module_with(&program, &SessionFacts).unwrap();
    assert!(records["main"].used().contains(&Fact::Callee(EntryKey {
        region: "leaf".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Call,
    })));
    let output = inline::run_with_records(&module, records, Options::load()).unwrap();
    assert!(
        output.records["main"]
            .used()
            .contains(&Fact::Region("leaf".into()))
    );
    assert!(
        !output.records["main"]
            .used()
            .iter()
            .any(|fact| { matches!(fact, Fact::Callee(key) if key.region == "leaf") })
    );
}


#[test]
fn callees_with_record_parameters_and_several_returns_inline_correctly() {
    let program: Program = r#"{"session":"inline_shapes","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{"seed":["i32",3]},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"pair":{"Value":"Pair"},"p":{"Inout":"i32"},"s":{"Value":"i32"},"x":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["pair",{"x":5,"y":9}]
main:1 - Resource ["p","seed"]
main:2 ! Read ["s","p"]
main:3 ! Call ["x","pick",{"pair":"pair","s":"s"}]
main:6 - Return "x"
region pick {"signature":{"params":[["pair",{"Value":"Pair"}],["s",{"Value":"i32"}]],"result":"i32"},"slots":{"q":{"Inout":"Pair"},"zero":{"Value":"i32"},"c":{"Value":"bool"},"left":{"Inout":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
pick:0 - Int ["zero",0]
pick:1 - Local ["q","pair"]
pick:3 - Less ["c","zero","s"]
pick:4 - Branch ["c","pick.big:0","pick.small:0"]
pick.big:0 ! Field ["left","q","x"]
pick.big:1 ! Read ["r","left"]
pick.big:2 - Return "r"
pick.small:0 ! Field ["left","q","y"]
pick.small:1 ! Read ["r","left"]
pick.small:2 - Return "r"
"#
    .parse()
    .unwrap();
    let after = optimized(&program, Options::load());
    assert_eq!(calls(&after.module), 0);
    matches("多叶参数与多个返回", &program, &after.module);
}

fn nexts(module: &Module) -> usize {
    module
        .functions
        .values()
        .flat_map(|function| &function.blocks)
        .filter(|block| matches!(block.end.term, Term::Next { .. }))
        .count()
}

#[test]
fn interpreter_inlining_expands_small_layers_bottom_up() {
    let mut expanded = 0;
    for (name, program) in programs() {
        let before = shape(&program);
        let after = optimized(&program, Options::interpreter());
        expanded += nexts(&before) - nexts(&after.module);
        matches(&name, &program, &after.module);
        let report = faux_mid::sweep::sweep(&program, &after.module).unwrap_or_else(|err| panic!("{name}：{err}"));
        assert!(report.total_cases() > 0, "{name}");
        // 展开的层帧带层标记，局部归属于调用它的那一层。
        for function in after.module.functions.values() {
            for frame in &function.frames {
                if frame.layer {
                    let caller = &function.frames[frame.caller.as_ref().unwrap().frame.0 as usize];
                    assert_eq!(after.module.functions[&caller.region].header.lower.as_ref(), Some(&frame.region), "{name}");
                }
            }
        }
    }
    let layers = programs().into_iter().find(|(name, _)| name == "layers").unwrap().1;
    let after = optimized(&layers, Options::interpreter());
    assert_eq!(nexts(&after.module), 0, "层链没有全部展开");
    assert_eq!(calls(&after.module), 0, "上层没有内联进入口");
    assert!(expanded >= 4, "只展开了 {expanded} 处进入下层");
}
