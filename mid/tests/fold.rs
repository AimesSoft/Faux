mod common;

use common::*;
use faux_exec::{
    abi::{Fact, Id, Names},
    ir::{Program, Site},
    model::Fault,
    reference::{ExecutionFault, Status},
};
use faux_mid::{
    build,
    eval::Differ,
    facts::{Facts, Record},
    fold::{self, Options},
    inline::{self, Options as InlineOptions},
    ir::*,
    promote,
    sweep::sweep,
    verify,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn bits(value: f64) -> u64 {
    value.to_bits()
}

fn program(layouts: &str, text: &str) -> Program {
    format!(
        r#"{{"session":"fold","entry":"main","layouts":{{"i32":"I32","bool":"Bool","f64":{{"Number":"F64"}},"f32":{{"Number":"F32"}},"fix":{{"Number":"Fix"}},"u8w":{{"Number":{{"Integer":{{"bits":8,"signed":false,"overflow":"Wrap"}}}}}},"i16s":{{"Number":{{"Integer":{{"bits":16,"signed":true,"overflow":"Saturate"}}}}}},"Reg":{{"RegistryId":["a","b"]}},"Row":{{"Record":{{"x":"i32","y":"i32"}}}}{layouts}}},"resources":{{"seed":["i32",3]}},"components":{{}},"installed":[],"before_resume":null,"budget":64,"fuel":64}}
{text}"#
    )
    .parse()
    .unwrap()
}

fn shape(name: &str, program: &Program) -> (Module, Names<Record>) {
    let (module, records) =
        build::module_with(program, &Nothing).unwrap_or_else(|err| panic!("{name}：{err}"));
    verify::verify(&module).unwrap_or_else(|errors| panic!("{name} 构形未通过校验：{errors:#?}"));
    (module, records)
}

struct Nothing;

impl Facts for Nothing {
    fn get(&self, _: &Fact) -> Option<Id> {
        None
    }
    fn site_fact(&self, _: &Site) -> Option<Fact> {
        None
    }
}

/// 给定位点都视为来自常量事实。
struct Backed(BTreeMap<Site, Fact>);

impl Facts for Backed {
    fn get(&self, _: &Fact) -> Option<Id> {
        None
    }
    fn site_fact(&self, site: &Site) -> Option<Fact> {
        self.0.get(site).cloned()
    }
}

fn outcomes(program: &Program, module: &Module) -> Vec<Result<Status, ExecutionFault>> {
    let mut differ = Differ::new(program, module).unwrap();
    differ
        .run_metered(program.config.budget, program.config.fuel)
        .unwrap_or_else(|err| panic!("{err}"))
        .into_iter()
        .map(|frame| frame.outcome)
        .collect()
}

fn done(value: Value) -> Result<Status, ExecutionFault> {
    Ok(Status::Done(value))
}

fn folded(module: &Module, records: &Names<Record>, options: Options) -> Module {
    let output = fold::run(module, records, options).unwrap();
    verify::verify(&output).unwrap();
    assert_eq!(fold::residual(&output, records, options), 0);
    output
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

fn blocks(module: &Module) -> usize {
    module.functions.values().map(|f| f.blocks.len()).sum()
}

/// 操作数全是常量的、折叠遍处理的纯指令。
fn constant_operations(module: &Module) -> usize {
    let mut found = 0;
    for function in module.functions.values() {
        let constants: Vec<ValueId> = function
            .blocks
            .iter()
            .flat_map(|block| &block.body)
            .filter(|inst| matches!(inst.op, Op::Const(_)))
            .map(|inst| inst.results[0].0)
            .collect();
        for inst in function.blocks.iter().flat_map(|block| &block.body) {
            let operands = verify::op_uses(&inst.op);
            if fold::foldable(&inst.op)
                && !operands.is_empty()
                && operands.iter().all(|value| constants.contains(value))
            {
                found += 1;
            }
        }
    }
    found
}

#[test]
fn integer_operations_with_constant_operands_fold_away() {
    let program = program(
        "",
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"c":{"Value":"i32"},"d":{"Value":"i32"},"t":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Int ["a",6]
main:1 - Int ["b",7]
main:2 ! Arithmetic32 ["c","Mul","a","b"]
main:3 ! Add ["d","c","a"]
main:4 - Less ["t","d","c"]
main:5 - Branch ["t","yes:0","no:0"]
yes:0 - Int ["d",0]
yes:1 - Return "d"
no:0 ! Arithmetic32 ["d","Rem","d","b"]
no:1 - Return "d"
"#,
    );
    let (module, records) = shape("整数", &program);
    assert!(constant_operations(&module) >= 1);
    let output = folded(&module, &records, Options::closed());
    assert_eq!(constant_operations(&output), 0);
    assert_eq!(
        count(&output, |op| matches!(
            op,
            Op::OvArith(..) | Op::Arith(..) | Op::Icmp(..)
        )),
        0
    );
    assert!(blocks(&output) < blocks(&module));
    assert_eq!(outcomes(&program, &output), vec![done(json!(6))]);
}

#[test]
fn faulting_constant_inputs_are_left_to_their_checks() {
    // 除数为零、溢出、MIN/-1：不折叠纯运算，检查原位报出同样的故障与位点。
    for (name, steps, kind, site) in [
        (
            "除零",
            r#"main:0 - Int ["a",5]
main:1 - Int ["z",0]
main:2 ! Arithmetic32 ["a","Div","a","z"]
main:3 - Return "a""#,
            Fault::DivideZero,
            "main:2",
        ),
        (
            "溢出",
            r#"main:0 - Int ["a",2147483647]
main:1 - Int ["z",1]
main:2 ! Add ["a","a","z"]
main:3 - Return "a""#,
            Fault::Overflow,
            "main:2",
        ),
        (
            "最小值除负一",
            r#"main:0 - Int ["a",-2147483648]
main:1 - Int ["z",-1]
main:2 ! Arithmetic32 ["a","Div","a","z"]
main:3 - Return "a""#,
            Fault::Overflow,
            "main:2",
        ),
    ] {
        let program = program(
            "",
            &format!(
                r#"region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"a":{{"Value":"i32"}},"z":{{"Value":"i32"}}}},"owner":null,"lower":null}}
{steps}
"#
            ),
        );
        let (module, records) = shape(name, &program);
        let output = fold::run(&module, &records, Options::closed()).unwrap();
        let result = outcomes(&program, &output);
        let fault = result[0].as_ref().unwrap_err();
        assert_eq!(
            (fault.kind, fault.site.to_string()),
            (kind, site.to_string()),
            "{name}"
        );
        // 必然失败的检查原位保留，它的条件不折成常量假。
        assert!(
            count(&output, |op| matches!(op, Op::Check(..))) >= 1,
            "{name}"
        );
    }
}

#[test]
fn wrapping_saturating_and_fixed_point_constants_fold_identically() {
    let program = program(
        "",
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"w":{"Value":"u8w"},"w1":{"Value":"u8w"},"s":{"Value":"i16s"},"s1":{"Value":"i16s"},"f":{"Value":"fix"},"f1":{"Value":"fix"},"r":{"Value":"i32"},"i":{"Value":"i32"},"lt":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Const ["w",250]
main:1 - Const ["w1",10]
main:2 ! Numeric ["w","Add","w","w1"]
main:3 - Const ["s",32000]
main:4 - Const ["s1",1000]
main:5 ! Numeric ["s","Add","s","s1"]
main:6 - Const ["f",12884901888]
main:7 - Const ["f1",4294967296]
main:8 ! Numeric ["f","Div","f","f1"]
main:9 ! Numeric ["lt","Lt","w","w1"]
main:10 ! Convert ["i","s"]
main:11 - Return "i"
"#,
    );
    let (module, records) = shape("回绕饱和定点", &program);
    let output = folded(&module, &records, Options::closed());
    assert_eq!(constant_operations(&output), 0);
    assert_eq!(outcomes(&program, &output), outcomes(&program, &module));
    assert_eq!(outcomes(&program, &output), vec![done(json!(32767))]);
}

fn float_program(body: &str, result: &str) -> Program {
    program(
        "",
        &format!(
            r#"region main {{"signature":{{"params":[],"result":"{result}"}},"slots":{{"x":{{"Value":"f64"}},"y":{{"Value":"f64"}},"z":{{"Value":"f64"}},"h":{{"Value":"f32"}},"g":{{"Value":"f32"}},"lt":{{"Value":"bool"}},"k":{{"Value":"i32"}},"r":{{"Value":"{result}"}}}},"owner":null,"lower":null}}
{body}
"#
        ),
    )
}

#[test]
fn floating_point_folding_is_bit_identical_to_exec() {
    let one_and_a_half = bits(1.5);
    let tenth = bits(0.1);
    let third = bits(1.0 / 3.0);
    let zero = bits(0.0);
    let negative_zero = bits(-0.0);
    let big = bits(1e308);
    let f32_tenth = u64::from(0.1f32.to_bits());
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "加乘",
            format!(
                r#"main:0 - Const ["x",{one_and_a_half}]
main:1 - Const ["y",{tenth}]
main:2 ! Numeric ["z","Mul","x","y"]
main:3 ! Numeric ["z","Add","z","y"]
main:4 - Copy ["r","z"]
main:5 - Return "r""#
            ),
            "f64",
        ),
        (
            "三分之一",
            format!(
                r#"main:0 - Const ["x",{third}]
main:1 - Const ["y",{tenth}]
main:2 ! Numeric ["z","Div","x","y"]
main:3 ! Numeric ["z","Rem","z","y"]
main:4 - Copy ["r","z"]
main:5 - Return "r""#
            ),
            "f64",
        ),
        (
            "零除零与无穷",
            format!(
                r#"main:0 - Const ["x",{zero}]
main:1 - Const ["y",{big}]
main:2 ! Numeric ["z","Div","x","x"]
main:3 ! Numeric ["x","Mul","y","y"]
main:4 ! Numeric ["z","Sub","x","x"]
main:5 - Copy ["r","z"]
main:6 - Return "r""#
            ),
            "f64",
        ),
        (
            "负零",
            format!(
                r#"main:0 - Const ["x",{negative_zero}]
main:1 - Const ["y",{zero}]
main:2 ! Numeric ["z","Add","x","y"]
main:3 ! Numeric ["x","Mul","x","y"]
main:4 ! Numeric ["lt","Eq","x","y"]
main:5 - Copy ["r","x"]
main:6 - Return "r""#
            ),
            "f64",
        ),
        (
            "单精度舍入",
            format!(
                r#"main:0 - Const ["h",{f32_tenth}]
main:1 - Const ["g",{f32_tenth}]
main:2 ! Numeric ["h","Add","h","g"]
main:3 ! Numeric ["h","Mul","h","g"]
main:4 ! Convert ["x","h"]
main:5 ! Convert ["g","x"]
main:6 - Copy ["r","g"]
main:7 - Return "r""#
            ),
            "f32",
        ),
        (
            "比较与转换",
            format!(
                r#"main:0 - Const ["x",{one_and_a_half}]
main:1 - Const ["y",{tenth}]
main:2 ! Numeric ["lt","Lt","y","x"]
main:3 ! Convert ["k","x"]
main:4 - Copy ["r","k"]
main:5 - Return "r""#
            ),
            "i32",
        ),
    ];
    for (name, body, result) in cases {
        let program = float_program(&body, result);
        let (module, records) = shape(name, &program);
        let output = folded(&module, &records, Options::closed());
        assert_eq!(constant_operations(&output), 0, "{name}");
        let expected = program.run().unwrap().1;
        let got = outcomes(&program, &output);
        let Status::Done(expected) = expected else {
            panic!("{name}：参考执行器没有完成")
        };
        assert_eq!(got, vec![done(expected)], "{name}");
        assert_eq!(got, outcomes(&program, &module), "{name}");
    }
}

#[test]
fn constant_branches_fold_and_dead_blocks_disappear() {
    let program = program(
        "",
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"c":{"Value":"bool"},"a":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["c",true]
main:1 - Branch ["c","yes:0","no:0"]
yes:0 - Int ["a",1]
yes:1 - Return "a"
no:0 - Int ["a",2]
no:1 ! Charge {"node":"no","ordinal":1}
no:2 - Return "a"
"#,
    );
    let (module, records) = shape("分支", &program);
    let output = folded(&module, &records, Options::closed());
    assert!(
        count(&output, |op| matches!(op, Op::Charge(_))) == 0,
        "死分支里的计费一并消失"
    );
    assert!(
        !output.functions["main"]
            .blocks
            .iter()
            .any(|b| matches!(b.end.term, Term::Br(..)))
    );
    assert_eq!(outcomes(&program, &output), vec![done(json!(1))]);
}

#[test]
fn jumps_through_empty_branch_blocks_are_threaded() {
    // 一侧给出常量假，另一侧是读来的条件；汇合处只做分支。
    let program = program(
        "",
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"x":{"Value":"i32"},"z":{"Value":"i32"},"c":{"Value":"bool"},"t":{"Value":"bool"},"r":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["p","seed"]
main:1 ! Read ["x","p"]
main:2 - Int ["z",0]
main:3 - Less ["c","z","x"]
main:4 - Branch ["c","yes:0","no:0"]
yes:0 - Less ["t","x","z"]
yes:1 - Jump "merge:0"
no:0 - Const ["t",false]
no:1 - Jump "merge:0"
merge:0 - Branch ["t","a:0","b:0"]
a:0 - Int ["r",10]
a:1 - Return "r"
b:0 - Int ["r",20]
b:1 - Return "r"
"#,
    );
    let (module, records) = shape("穿线", &program);
    let output = folded(&module, &records, Options::closed());
    let function = &output.functions["main"];
    // 汇合块只剩一条入边（来自 yes 一侧），no 一侧直接去 b。
    let merges: Vec<&Block> = function
        .blocks
        .iter()
        .filter(|block| block.body.is_empty() && matches!(block.end.term, Term::Br(..)))
        .collect();
    assert_eq!(merges.len(), 1);
    let incoming = function
        .blocks
        .iter()
        .flat_map(|block| faux_mid_targets(&block.end.term))
        .filter(|target| *target == merges[0].id)
        .count();
    assert_eq!(incoming, 1);
    assert_eq!(outcomes(&program, &output), vec![done(json!(20))]);
}

fn faux_mid_targets(term: &Term) -> Vec<BlockId> {
    match term {
        Term::Br(_, a, b) => vec![a.block, b.block],
        Term::Jump(t)
        | Term::Yield { next: t, .. }
        | Term::Call { next: t, .. }
        | Term::Next { next: t, .. } => {
            vec![t.block]
        }
        Term::RawTerm {
            normal, exhausted, ..
        } => vec![normal.target.block, exhausted.target.block],
        Term::Ret(_) => vec![],
    }
}

#[test]
fn loop_carried_constants_propagate_through_block_parameters() {
    let program = program(
        "",
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"k":{"Value":"i32"},"i":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"r":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["k",7]
main:1 - Int ["i",0]
main:2 - Int ["one",1]
main:3 - Int ["limit",3]
loop:0 ! Add ["r","k","i"]
loop:1 ! Add ["i","i","one"]
loop:2 - Int ["k",7]
loop:3 - Less ["more","i","limit"]
loop:4 - Branch ["more","again:0","end:0"]
again:0 ! Back "loop:0"
end:0 - Return "r"
"#,
    );
    let (module, records) = shape("循环常量", &program);
    let before = module.functions["main"]
        .blocks
        .iter()
        .map(|b| b.params.len())
        .sum::<usize>();
    let output = folded(&module, &records, Options::closed());
    let after = output.functions["main"]
        .blocks
        .iter()
        .map(|b| b.params.len())
        .sum::<usize>();
    assert!(after < before, "{before} -> {after}");
    assert_eq!(outcomes(&program, &output), outcomes(&program, &module));
    assert_eq!(outcomes(&program, &output), vec![done(json!(9))]);
}

// —— 开口版与事实 ——

const FACT_PROGRAM: &str = r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"c":{"Value":"i32"},"d":{"Value":"i32"}},"owner":null,"lower":null}
k:0 - Const ["a",5]
main:1 - Int ["b",3]
main:2 ! Add ["c","a","b"]
main:3 - Int ["d",4]
main:4 ! Add ["d","d","b"]
main:5 ! Add ["c","c","d"]
main:6 - Return "c"
"#;

fn fact_sites() -> Backed {
    Backed(BTreeMap::from([(
        "k:0".parse().unwrap(),
        Fact::Constant("limit".into()),
    )]))
}

#[test]
fn open_versions_do_not_fold_values_that_came_from_facts() {
    let program = program("", FACT_PROGRAM);
    let (module, records) = build::module_with(&program, &fact_sites()).unwrap();
    verify::verify(&module).unwrap();
    assert!(records["main"].folds());
    let closed = folded(&module, &records, Options::closed());
    assert_eq!(count(&closed, |op| matches!(op, Op::OvArith(..))), 0);
    assert_eq!(outcomes(&program, &closed), vec![done(json!(15))]);

    let open = folded(&module, &records, Options::open());
    // a 来自事实，a+b 留着；只含字面量的 d+b 折掉了。
    assert!(count(&open, |op| matches!(op, Op::OvArith(..))) >= 2);
    assert_eq!(outcomes(&program, &open), vec![done(json!(15))]);
    // 事实还在记录里，版本归属照旧能认出它。
    assert!(
        records["main"]
            .sites()
            .iter()
            .any(|(site, _)| site == "k:0")
    );
}

#[test]
fn open_versions_do_not_fold_i32_constants_that_came_from_facts() {
    let program = program("", FACT_PROGRAM);
    let sites = Backed(BTreeMap::from([(
        "main:1".parse().unwrap(),
        Fact::Constant("step".into()),
    )]));
    let (module, records) = build::module_with(&program, &sites).unwrap();
    verify::verify(&module).unwrap();
    let open = folded(&module, &records, Options::open());
    // b 来自 i32 常量事实：用到 b 的三次加法都留着。
    assert!(count(&open, |op| matches!(op, Op::OvArith(..))) >= 3, "{open}");
    assert_eq!(outcomes(&program, &open), vec![done(json!(15))]);
    let closed = folded(&module, &records, Options::closed());
    assert_eq!(count(&closed, |op| matches!(op, Op::OvArith(..))), 0);
}

const REGISTRY_PROGRAM: &str = r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"key":{"Value":"Reg"},"row":{"Value":"Row"},"p":{"Inout":"Row"},"r":{"Value":"i32"},"x":{"Inout":"i32"}},"owner":null,"lower":null}
k:0 - Const ["key","b"]
main:1 - RegistryLookup ["row","key",{"a":{"x":1,"y":2},"b":{"x":30,"y":40}}]
main:2 - Local ["p","row"]
main:3 ! Field ["x","p","y"]
main:4 ! Read ["r","x"]
main:5 - Return "r"
"#;

#[test]
fn registry_rows_fold_only_in_closed_versions() {
    let program = program("", REGISTRY_PROGRAM);
    program.check().unwrap();
    let facts = Backed(BTreeMap::from([
        ("k:0".parse().unwrap(), Fact::Registry("reg".into())),
        ("main:1".parse().unwrap(), Fact::Registry("reg".into())),
    ]));
    let (module, records) = build::module_with(&program, &facts).unwrap();
    verify::verify(&module).unwrap();
    let lookups = |module: &Module| {
        count(
            module,
            |op| matches!(op, Op::RawOp { raw, .. } if matches!(raw.op, faux_exec::ir::Op::RegistryLookup(..))),
        )
    };
    assert_eq!(lookups(&module), 1);
    let closed = folded(&module, &records, Options::closed());
    assert_eq!(lookups(&closed), 0);
    assert_eq!(outcomes(&program, &closed), vec![done(json!(40))]);
    let open = folded(&module, &records, Options::open());
    assert_eq!(lookups(&open), 1, "开口版里表内容不折叠");
    assert_eq!(outcomes(&program, &open), vec![done(json!(40))]);

    // 没有事实标记时（字面量键），键是常量就足够在全速版里展开。
    let (plain, records) = shape("无事实", &program);
    let closed = folded(&plain, &records, Options::closed());
    assert_eq!(lookups(&closed), 0);
}

// —— 样例整体 ——

fn pipeline(module: &Module, records: Names<Record>) -> (Module, Names<Record>) {
    let output = inline::run_with_records(module, records, InlineOptions::load()).unwrap();
    let promoted = promote::run(&output.module).unwrap().module;
    (promoted, output.records)
}

#[test]
fn samples_have_no_constant_operations_left_and_match_exec() {
    let mut folded_any = 0;
    for (name, program) in programs() {
        let (module, records) = shape(&name, &program);
        let (module, records) = pipeline(&module, records);
        for options in [Options::closed(), Options::open()] {
            let output = folded(&module, &records, options);
            assert_eq!(constant_operations(&output), 0, "{name}");
            folded_any += constant_operations(&module);
            let result = outcomes(&program, &output);
            assert_eq!(result, outcomes(&program, &module), "{name}");
            if options == Options::closed() {
                sweep(&program, &output).unwrap_or_else(|err| panic!("{name} 账本扫描失败：{err}"));
            }
        }
    }
    assert!(folded_any > 20, "{folded_any}");
}

#[test]
fn the_demo_folds_and_matches_exec_in_both_versions() {
    let loaded = compile_demo();
    let facts = Backed(loaded.folded_sites());
    assert!(!facts.0.is_empty());
    let (module, records) = build::module_with(&loaded.program, &facts).unwrap();
    verify::verify(&module).unwrap();
    let (module, records) = pipeline(&module, records);
    let before = constant_operations(&module);
    for options in [Options::closed(), Options::open()] {
        let output = folded(&module, &records, options);
        let after = constant_operations(&output);
        if options == Options::closed() {
            assert_eq!(after, 0);
        } else {
            assert!(after < before);
        }
        // 开口版留下来的都以事实字面量为操作数。
        assert_eq!(literal_operations(&output, &records), 0);
        run_demo(&loaded, &output, 12).unwrap_or_else(|err| panic!("折叠后的演示程序：{err}"));
    }
}

/// 操作数全是不来自事实的常量的可折叠指令。
fn literal_operations(module: &Module, records: &Names<Record>) -> usize {
    let mut found = 0;
    for (name, function) in &module.functions {
        let backed: Vec<&str> = records[name]
            .sites()
            .iter()
            .map(|(site, _)| site.as_str())
            .collect();
        let literals: Vec<ValueId> = function
            .blocks
            .iter()
            .flat_map(|block| &block.body)
            .filter(|inst| {
                matches!(inst.op, Op::Const(_))
                    && !inst
                        .at
                        .as_ref()
                        .is_some_and(|at| backed.contains(&at.site.to_string().as_str()))
            })
            .map(|inst| inst.results[0].0)
            .collect();
        for inst in function.blocks.iter().flat_map(|block| &block.body) {
            let operands = verify::op_uses(&inst.op);
            if fold::foldable(&inst.op)
                && !operands.is_empty()
                && operands.iter().all(|value| literals.contains(value))
            {
                found += 1;
            }
        }
    }
    found
}
