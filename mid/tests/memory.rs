mod common;

use common::programs;
use faux_exec::ir::Program;
use faux_mid::{
    build,
    eval::{Differ, Failure, Machine},
    ir::{Module, Op, ValueId},
    memory,
    transform_log::{Change, Checker, Entry, InstRef, Log},
    verify,
};
use std::collections::BTreeMap;

const CONFIG: &str = r#"{"session":"memory","entry":"main","layouts":{"Box":{"Record":{"items":"Ints"}},"Choice":{"Sum":{"none":"unit","some":"i32"}},"Fixed":{"FixedArray":["i32",2]},"Ints":{"Array":"i32"},"Map":{"Map":"Ints"},"Pair":{"Record":{"x":"i32","y":"i32"}},"bool":"Bool","entity":"Entity","i32":"I32","i64":"I64","unit":{"Record":{}},"u64":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"Check"}}}},"resources":{"choice":["Choice",{"some":1}],"fixed":["Fixed",[1,2]],"items":["Ints",[1,2]],"other":["Ints",[3,4]],"pairs":["Pair",{"x":1,"y":2}],"table":["Map",{"1":[1,2]}]},"components":{"First":"i32","Second":"i32"},"installed":[],"before_resume":null,"budget":8,"fuel":4}"#;

fn shape(params: &str, body: &str) -> Module {
    format!(
        r#"{CONFIG}
func main {{"header":{{"signature":{{"params":[{params}],"result":"i32"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}}]}}
{body}"#
    )
    .parse()
    .unwrap()
}

fn load_count(module: &Module) -> usize {
    module
        .functions
        .values()
        .flat_map(|function| &function.blocks)
        .flat_map(|block| &block.body)
        .filter(|inst| matches!(inst.op, Op::Load(_)))
        .count()
}

fn checker() -> Checker {
    let mut checker = Checker::default();
    memory::register_rules(&mut checker);
    checker
}

fn optimize(module: &mut Module) -> Log {
    let before = module.clone();
    let log = memory::eliminate(module);
    verify::verify(module).unwrap_or_else(|errors| panic!("变换后未通过校验：{errors:#?}"));
    checker()
        .check(&before, module, &log)
        .unwrap_or_else(|error| panic!("变换日志未通过检查：{error}"));
    log
}

#[test]
fn merges_repeated_reads_of_the_same_place() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  v3: i32 = Load "v1"
  v4: i32 = Arith ["Add","Wrap","v2","v3"]
  Ret ["v4"]
"#,
    );
    let log = optimize(&mut module);
    assert_eq!(load_count(&module), 1);
    assert_eq!(log.entries.len(), 1);
    assert!(matches!(
        &log.entries[0].change,
        Change::ReadMerge { replacement, .. } if replacement == &vec![ValueId(2)]
    ));
}

#[test]
fn merges_repeated_projections_with_the_same_dynamic_operand() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Ints" = Resource "items"
  v1: i32 = Const 0
  v2: u64 = Len "v0"
  v3: bool = IndexInBounds ["v1","v2",false]
  Check ["OutOfBounds","v3"] @"index:0" f0
  v4: inout "i32" = ProjIndex ["v0","v1"]
  v5: i32 = Load "v4"
  v6: inout "i32" = ProjIndex ["v0","v1"]
  v7: i32 = Load "v6"
  v8: i32 = Arith ["Add","Wrap","v5","v7"]
  Ret ["v8"]
"#,
    );
    optimize(&mut module);
    assert_eq!(load_count(&module), 1);
}

#[test]
fn forwards_a_whole_record_store_to_a_field_read() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: i32 = Const 7
  v2: i32 = Const 8
  Store ["v0",["v1","v2"]] @"store:0" f0
  v3: inout "i32" = ProjField ["v0","x"]
  v4: i32 = Load "v3"
  Ret ["v4"]
"#,
    );
    let log = optimize(&mut module);
    assert_eq!(load_count(&module), 0);
    assert!(matches!(
        &log.entries[0].change,
        Change::StoreForward { replacement, .. } if replacement == &vec![ValueId(1)]
    ));
}

#[test]
fn patches_a_whole_record_read_after_a_field_store() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: i32, v2: i32 = Load "v0"
  v3: i32 = Const 7
  v4: inout "i32" = ProjField ["v0","x"]
  Store ["v4",["v3"]] @"store:0" f0
  v5: i32, v6: i32 = Load "v0"
  v7: i32 = Arith ["Add","Wrap","v5","v6"]
  Ret ["v7"]
"#,
    );
    let log = optimize(&mut module);
    assert_eq!(load_count(&module), 1);
    assert!(matches!(
        &log.entries[0].change,
        Change::StoreForward { replacement, .. } if replacement == &vec![ValueId(3), ValueId(2)]
    ));
}

#[test]
fn a_disjoint_field_store_does_not_expire_another_field_read() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: inout "i32" = ProjField ["v0","y"]
  v3: i32 = Load "v1"
  v4: i32 = Const 9
  Store ["v2",["v4"]] @"store:0" f0
  v5: i32 = Load "v1"
  v6: i32 = Arith ["Add","Wrap","v3","v5"]
  Ret ["v6"]
"#,
    );
    let log = optimize(&mut module);
    assert_eq!(load_count(&module), 1);
    assert!(matches!(log.entries[0].change, Change::ReadMerge { .. }));
}

#[test]
fn push_expires_a_cached_array_value() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Ints" = Resource "items"
  v1: opaque {"Value":"Ints"} = Load "v0"
  v2: i32 = Const 9
  Push ["v0",["v2"]] @"push:0" f0
  v3: opaque {"Value":"Ints"} = Load "v0"
  Ret ["v2"]
"#,
    );
    let log = optimize(&mut module);
    assert_eq!(load_count(&module), 2);
    assert!(log.entries.is_empty());
}

#[test]
fn whole_fixed_array_assignment_does_not_forward_to_an_old_member() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Fixed" = Resource "fixed"
  v1: i32 = Const 0
  v2: u64 = Len "v0"
  v3: bool = IndexInBounds ["v1","v2",false]
  Check ["OutOfBounds","v3"] @"index:0" f0
  v4: inout "i32" = ProjIndex ["v0","v1"]
  v5: i32 = Load "v4"
  v6: opaque {"Value":"Fixed"} = Load "v0"
  Store ["v0",["v6"]] @"store:0" f0
  v7: i32 = Load "v4"
  Ret ["v7"]
"#,
    );
    verify::verify_structure(&module).unwrap();
    let log = memory::eliminate(&mut module);
    assert_eq!(load_count(&module), 3);
    assert!(log.entries.is_empty());
}

#[test]
fn put_does_not_forward_to_an_old_nested_array_member() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Map" = Resource "table"
  v1: i32 = Const 1
  v2: bool = HasKey ["v0","v1"]
  Check ["MissingKey","v2"] @"key:0" f0
  v3: inout "Ints" = ProjKey ["v0","v1"]
  v4: i32 = Const 0
  v5: u64 = Len "v3"
  v6: bool = IndexInBounds ["v4","v5",false]
  Check ["OutOfBounds","v6"] @"index:0" f0
  v7: inout "i32" = ProjIndex ["v3","v4"]
  v8: i32 = Load "v7"
  v9: opaque {"Value":"Ints"} = Load "v3"
  v10: opaque {"Value":"Ints"} = Const []
  Put ["v0","v1",["v10"]] @"put:0" f0
  v11: i32 = Load "v7"
  Ret ["v11"]
"#,
    );
    verify::verify_structure(&module).unwrap();
    let log = memory::eliminate(&mut module);
    assert_eq!(load_count(&module), 3);
    assert!(log.entries.is_empty());
}

#[test]
fn take_local_expires_a_cached_value() {
    let mut module = shape(
        "",
        r#"b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  v2: i32 = Load "v1"
  v3: i32 = TakeLocal "v1" @"take:0" f0
  v4: i32 = Load "v1"
  Ret ["v4"]
"#,
    );
    verify::verify_structure(&module).unwrap();
    let log = memory::eliminate(&mut module);
    assert_eq!(load_count(&module), 2);
    assert!(log.entries.is_empty());
}

#[test]
fn a_loop_local_is_forwarded_only_within_its_iteration() {
    let mut module = shape(
        r#"["go",{"Value":"bool"}]"#,
        r#"b0(v0: bool):
  v1: i32 = Const 0
  v2: inout "i32" = Local ["v1"] @"first:0" f0
  Jump ["b1",["v2"]]
b1(v3: inout "i32"):
  v4: i32 = Load "v3"
  v5: i32 = Const 9
  Store ["v3",["v5"]] @"store:0" f0
  v6: i32 = Load "v3"
  v7: i32 = Const 1
  v8: inout "i32" = Local ["v7"] @"next:0" f0
  Br ["v0",["b1",["v8"]],["b2",["v6"]]]
b2(v9: i32):
  Ret ["v9"]
"#,
    );
    let log = optimize(&mut module);
    assert_eq!(load_count(&module), 1);
    assert_eq!(log.entries.len(), 1);
    assert!(matches!(log.entries[0].change, Change::StoreForward { .. }));
}

#[test]
fn reads_in_different_blocks_are_not_merged() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  Jump ["b1",["v0"]]
b1(v3: inout "Pair"):
  v4: inout "i32" = ProjField ["v3","x"]
  v5: i32 = Load "v4"
  Ret ["v5"]
"#,
    );
    let log = optimize(&mut module);
    assert!(log.entries.is_empty());
    assert_eq!(load_count(&module), 2);
}

#[test]
fn replacement_values_stay_within_their_function() {
    let mut module: Module = format!(
        r#"{CONFIG}
func main {{"header":{{"signature":{{"params":[],"result":"i32"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}}]}}
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  v3: i32 = Load "v1"
  v4: i32 = Arith ["Add","Wrap","v2","v3"]
  Ret ["v4"]
func helper {{"header":{{"signature":{{"params":[],"result":"i32"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"helper","caller":null,"layer":false,"owner":null}}]}}
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: i32, v2: i32 = Load "v0"
  v3: i32, v4: i32 = Load "v0"
  v5: i32 = Arith ["Add","Wrap","v1","v3"]
  Ret ["v5"]
"#
    )
    .parse()
    .unwrap();

    optimize(&mut module);

    let helper = &module.functions["helper"];
    let add = helper.blocks[0]
        .body
        .iter()
        .find_map(|inst| match inst.op {
            Op::Arith(faux_mid::ir::ArithOp::Add, _, a, b) => Some((a, b)),
            _ => None,
        })
        .unwrap();
    assert_eq!(add, (ValueId(1), ValueId(1)));
}

#[test]
fn log_rules_reject_wrong_replacements_and_killing_intervening_writes() {
    let mut module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  v3: i32 = Load "v1"
  Ret ["v3"]
"#,
    );
    let before = module.clone();
    let log = memory::eliminate(&mut module);
    let mut bad = log.clone();
    bad.entries[0].change = match bad.entries[0].change.clone() {
        Change::ReadMerge { kept, removed, .. } => Change::ReadMerge {
            kept,
            removed,
            replacement: vec![ValueId(0)],
        },
        other => other,
    };
    assert!(checker().check(&before, &module, &bad).is_err());

    let before = shape(
        "",
        r#"b0():
  v0: inout "Ints" = Resource "items"
  v1: opaque {"Value":"Ints"} = Load "v0"
  v2: i32 = Const 9
  Push ["v0",["v2"]] @"push:0" f0
  v3: opaque {"Value":"Ints"} = Load "v0"
  Ret ["v2"]
"#,
    );
    let mut after = before.clone();
    after.functions.get_mut("main").unwrap().blocks[0]
        .body
        .remove(4);
    let log = Log {
        entries: vec![Entry {
            function: "main".into(),
            change: Change::ReadMerge {
                kept: InstRef {
                    block: faux_mid::ir::BlockId(0),
                    index: 1,
                },
                removed: InstRef {
                    block: faux_mid::ir::BlockId(0),
                    index: 4,
                },
                replacement: vec![ValueId(1)],
            },
        }],
    };
    assert!(checker().check(&before, &after, &log).is_err());

    let before = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: i32 = Const 7
  v2: i32 = Const 8
  Store ["v0",["v1","v2"]] @"store:0" f0
  v3: inout "i32" = ProjField ["v0","x"]
  v4: i32 = Load "v3"
  Ret ["v4"]
"#,
    );
    let mut after = before.clone();
    let log = memory::eliminate(&mut after);
    after.functions.get_mut("main").unwrap().blocks[0].body[2].op =
        Op::Store(ValueId(0), vec![ValueId(1), ValueId(1)]);
    assert!(checker().check(&before, &after, &log).is_err());
}

#[test]
fn store_forward_rule_rejects_a_later_overlapping_store() {
    let before = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: i32, v2: i32 = Load "v0"
  v3: i32 = Const 7
  v4: inout "i32" = ProjField ["v0","x"]
  Store ["v4",["v3"]] @"first:0" f0
  v5: i32 = Const 8
  v6: inout "i32" = ProjField ["v0","y"]
  Store ["v6",["v5"]] @"second:0" f0
  v7: i32, v8: i32 = Load "v0"
  v9: i32 = Arith ["Add","Wrap","v7","v8"]
  Ret ["v9"]
"#,
    );
    let mut after = before.clone();
    let block = &mut after.functions.get_mut("main").unwrap().blocks[0];
    block.body.remove(8);
    let Op::Arith(_, _, a, b) = &mut block.body[8].op else {
        panic!("应为算术指令");
    };
    *a = ValueId(3);
    *b = ValueId(2);
    let log = Log {
        entries: vec![Entry {
            function: "main".into(),
            change: Change::StoreForward {
                store: InstRef {
                    block: faux_mid::ir::BlockId(0),
                    index: 4,
                },
                removed: InstRef {
                    block: faux_mid::ir::BlockId(0),
                    index: 8,
                },
                replacement: vec![ValueId(3), ValueId(2)],
            },
        }],
    };

    assert!(checker().check(&before, &after, &log).is_err());
}

#[test]
fn log_rules_reject_an_unproven_use_rewrite() {
    let before = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  v3: i32 = Load "v1"
  v4: i32 = Const 9
  v5: i32 = Arith ["Add","Wrap","v2","v3"]
  Ret ["v5"]
"#,
    );
    let mut after = before.clone();
    let log = memory::eliminate(&mut after);
    let Op::Arith(_, _, _, b) = &mut after.functions.get_mut("main").unwrap().blocks[0].body[4].op
    else {
        panic!("应为算术指令");
    };
    *b = ValueId(4);

    assert!(checker().check(&before, &after, &log).is_err());
}

#[test]
fn evaluator_load_counts_survive_fault_rollback() {
    let program: Program = format!(
        r#"{CONFIG}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{}},"owner":null,"lower":null}}
"#
    )
    .parse()
    .unwrap();
    let module = shape(
        "",
        r#"b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  v3: bool = Const false
  Check ["Overflow","v3"] @"fail:0" f0
  v4: i32 = Load "v1"
  Ret ["v2"]
"#,
    );
    verify::verify(&module).unwrap();
    let machine = Machine::new(&module, &program);
    let mut state = machine.start();
    let mut meter = faux_exec::reference::FrameMeter {
        budget: program.config.budget,
        fuel: program.config.fuel,
    };

    assert!(matches!(
        state.advance_metered(&machine, &mut meter, 0),
        Err(Failure::Fault(_))
    ));
    assert_eq!(
        state.load_counts.get(&("main".into(), ValueId(1))),
        Some(&1)
    );
}

#[test]
fn public_samples_drop_repeated_reads_and_match_exec() {
    let mut dynamic = BTreeMap::new();
    let mut static_counts = BTreeMap::new();
    for (name, program) in programs() {
        let before = build::module(&program).unwrap();
        verify::verify(&before).unwrap();
        let mut after = before.clone();
        let log = optimize(&mut after);
        assert!(load_count(&after) <= load_count(&before), "{name}");

        let run = |module: &Module| {
            let mut differ = Differ::new(&program, module).unwrap();
            let frames = differ
                .run_metered(program.config.budget, program.config.fuel)
                .unwrap();
            let outcomes: Vec<_> = frames.into_iter().map(|frame| frame.outcome).collect();
            let loads = differ.tested.load_counts.values().sum::<usize>();
            (outcomes, loads)
        };
        let (before_outcomes, before_loads) = run(&before);
        let (after_outcomes, after_loads) = run(&after);
        assert_eq!(before_outcomes, after_outcomes, "{name}");
        assert!(after_loads <= before_loads, "{name}");
        if !log.entries.is_empty() {
            assert!(after_loads < before_loads, "{name}");
        }
        static_counts.insert(name.clone(), (load_count(&before), load_count(&after)));
        dynamic.insert(name, (before_loads, after_loads));
    }

    assert_eq!(dynamic["exec/array"], (4, 2));
    assert_eq!(dynamic["loads/array"], (1027, 515));
    assert_eq!(dynamic["loads/fields"], (1541, 1029));
    assert_eq!(static_counts["exec/array"], (2, 1));
    assert!(dynamic.values().any(|(before, after)| after < before));
}
