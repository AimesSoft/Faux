//! 结构性恒真与重复检查的消除：凭据、反例、样例上的静态与动态计数、求值器差分。

mod common;

use common::*;
use faux_exec::{ir::Program, model::Fault, reference::FrameMeter};
use faux_mid::{
    build, checks,
    eval::{Differ, Failure, Machine},
    ir::{Evidence, Function, Inst, Module, Op, ValueId},
    verify::verify,
};
use std::collections::BTreeSet;

const CONFIG: &str = r#"{"session":"checks","entry":"main","layouts":{"Ints":{"Array":"i32"},"Pair":{"Record":{"x":"i32","y":"i32"}},"bool":"Bool","i32":"I32","u64":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"Check"}}},"unit":{"Record":{}}},"resources":{"items":["Ints",[1,2]],"pairs":["Pair",{"x":1,"y":2}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}"#;

fn shape(params: &str, body: &str) -> Module {
    format!(
        r#"{CONFIG}
func main {{"header":{{"signature":{{"params":[{params}],"result":"unit"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}}]}}
{body}"#
    )
    .parse()
    .unwrap()
}

fn instructions(function: &Function) -> impl Iterator<Item = &Inst> {
    function.blocks.iter().flat_map(|block| &block.body)
}

fn definition(function: &Function, value: ValueId) -> Option<&Inst> {
    instructions(function).find(|inst| inst.results.iter().any(|(id, _)| *id == value))
}

/// 条件值是不是「资源上的静态字段路径」的有效性读。
fn resource_field_validity(function: &Function, test: ValueId) -> bool {
    let Some(&Op::Valid(place)) = definition(function, test).map(|inst| &inst.op) else {
        return false;
    };
    let mut place = place;
    let mut fields = 0;
    loop {
        let Some(inst) = definition(function, place) else {
            return false;
        };
        match &inst.op {
            Op::ProjField(base, _) => {
                place = *base;
                fields += 1;
            }
            Op::BorrowRead(base) => place = *base,
            Op::Resource(_) => return fields > 0,
            _ => return false,
        }
    }
}

/// 资源字段路径上仍是检查的（函数，条件）。
fn validity_checks(module: &Module) -> BTreeSet<(String, ValueId)> {
    let mut targets = BTreeSet::new();
    for (name, function) in &module.functions {
        for inst in instructions(function) {
            if let Op::Check(Fault::InvalidLocation, test) = inst.op
                && resource_field_validity(function, test)
            {
                targets.insert((name.clone(), test));
            }
        }
    }
    targets
}

/// 指令序列里的断言及其凭据，按出现顺序。
fn assumptions(module: &Module) -> Vec<Evidence> {
    let mut proofs = vec![];
    for function in module.functions.values() {
        for inst in instructions(function) {
            if let Op::Assume(_, _, evidence) = &inst.op {
                proofs.push(evidence.clone());
            }
        }
    }
    proofs
}

fn check_count(module: &Module) -> usize {
    module
        .functions
        .values()
        .flat_map(instructions)
        .filter(|inst| matches!(inst.op, Op::Check(..)))
        .count()
}

/// 目标条件在求值器里实际执行的检查次数。
fn executed(differ: &Differ<'_>, targets: &BTreeSet<(String, ValueId)>) -> usize {
    targets
        .iter()
        .map(|key| differ.tested.check_counts.get(key).copied().unwrap_or(0))
        .sum()
}

#[test]
fn structural_and_duplicate_checks_become_assumes() {
    let mut module = shape(
        "",
        r#"
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: readonly "Pair" = BorrowRead "v0"
  v2: readonly "i32" = ProjField ["v1","x"]
  v3: bool = Valid "v2"
  Check ["InvalidLocation","v3"] @"read:0" f0
  Check ["InvalidLocation","v3"] @"read:1" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert_eq!(
        check_count(&module),
        0,
        "资源字段路径上的有效性检查没有消掉"
    );
    // 资源上的静态字段路径本身就恒有效，两次检查各自都能凭结构性恒真删掉。
    assert_eq!(
        assumptions(&module),
        [Evidence::Structural, Evidence::Structural]
    );

    // 非世界条件的重复检查同样由前一次检查支配。
    let mut module = shape(
        r#"["n",{"Value":"i32"}]"#,
        r#"
b0(v0: i32):
  v1: i32 = Const 4
  v2: i32, v3: bool = OvArith ["Mul","v0","v1"]
  Check ["Overflow","v3"] @"mul:0" f0
  Check ["Overflow","v3"] @"mul:1" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert_eq!(check_count(&module), 1);
    assert_eq!(assumptions(&module), [Evidence::Dominated]);
}

#[test]
fn checks_without_credentials_stay() {
    // 局部位置的参数没有有效性事实，不能凭结构性恒真删除。
    let mut module = shape(
        r#"["p",{"Inout":"i32"}]"#,
        r#"
b0(v0: inout "i32"):
  v1: bool = Valid "v0"
  Check ["InvalidLocation","v1"] @"read:0" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert_eq!(check_count(&module), 1);
    assert!(
        assumptions(&module).is_empty(),
        "{:?}",
        assumptions(&module)
    );

    // 参数上的比较既不在值域里恒真，也没有前一次检查支配。
    let mut module = shape(
        r#"["n",{"Value":"i32"}]"#,
        r#"
b0(v0: i32):
  v1: i32 = Const 0
  v2: bool = Icmp ["Lt","v1","v0"]
  Check ["OutOfBounds","v2"] @"index:0" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert_eq!(check_count(&module), 1);
    assert!(
        assumptions(&module).is_empty(),
        "{:?}",
        assumptions(&module)
    );
}

#[test]
fn killed_duplicate_stays_a_check() {
    let mut module = shape(
        "",
        r#"
b0():
  v0: inout "Ints" = Resource "items"
  v1: i32 = Const 1
  v2: bool = ArrayContains ["v0",["v1"]]
  Check ["InvalidLocation","v2"] @"contains:0" f0
  Check ["InvalidLocation","v2"] @"contains:1" f0
  Push ["v0",["v1"]] @"push:0" f0
  Check ["InvalidLocation","v2"] @"contains:2" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    // 紧邻的第二次由第一次支配；追加之后那次读已经失效，必须留作检查。
    assert_eq!(assumptions(&module), [Evidence::Dominated]);
    assert_eq!(check_count(&module), 2);
}

#[test]
fn local_validity_ends_at_take_local() {
    let mut module = shape(
        "",
        r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  v2: bool = Valid "v1"
  Check ["InvalidLocation","v2"] @"before:0" f0
  v3: i32 = TakeLocal "v1" @"take:0" f0
  v4: bool = Valid "v1"
  Check ["InvalidLocation","v4"] @"after:0" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert_eq!(assumptions(&module), [Evidence::Structural]);
    assert_eq!(check_count(&module), 1);
}

#[test]
fn duplicate_check_requires_a_dominating_check_on_every_path() {
    let mut module = shape(
        r#"["go",{"Value":"bool"}],["test",{"Value":"bool"}]"#,
        r#"
b0(v0: bool, v1: bool):
  Br ["v0",["b1",[]],["b3",[]]]
b1():
  Check ["Overflow","v1"] @"loop:0" f0
  Check ["Overflow","v1"] @"loop:1" f0
  Br ["v0",["b1",[]],["b2",[]]]
b2():
  Jump ["b3",[]]
b3():
  Check ["Overflow","v1"] @"after:0" f0
  Ret []
"#,
    );
    verify(&module).unwrap();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    // 循环内的第二次检查由第一次支配；零次循环和未经检查的出口都不能继承该事实。
    assert_eq!(assumptions(&module), [Evidence::Dominated]);
    assert_eq!(check_count(&module), 2);
}

#[test]
fn evaluator_check_counts_survive_fault_rollback() {
    let program: Program = format!(
        r#"{CONFIG}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"a":{{"Inout":"Ints"}},"b":{{"Inout":"i32"}},"i":{{"Value":"i32"}},"j":{{"Value":"i32"}},"v":{{"Value":"i32"}}}},"owner":null,"lower":null}}
main:0 - Resource ["a","items"]
main:1 - Int ["i",0]
main:2 ! Index ["b","a","i"]
main:3 - Int ["j",-1]
main:4 ! Index ["b","a","j"]
main:5 - Int ["v",0]
main:6 - Return "v"
"#
    )
    .parse()
    .unwrap();
    let module = build::module(&program).unwrap();
    verify(&module).unwrap();
    let failed_test = instructions(&module.functions["main"])
        .filter_map(|inst| match inst.op {
            Op::Check(_, test) => Some(test),
            _ => None,
        })
        .last()
        .unwrap();
    let machine = Machine::new(&module, &program);
    let mut state = machine.start();
    let mut meter = FrameMeter {
        budget: program.config.budget,
        fuel: program.config.fuel,
    };
    assert!(matches!(
        state.advance_metered(&machine, &mut meter, 0),
        Err(Failure::Fault(_))
    ));
    assert_eq!(
        state.check_counts.get(&("main".into(), failed_test)),
        Some(&1),
        "故障帧回滚后仍应保留实际执行过的检查计数"
    );
}

#[test]
fn sample_resource_field_validity_checks_are_eliminated() {
    let mut total = 0;
    for (name, program) in programs() {
        let module = build::module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        verify(&module).unwrap_or_else(|errors| panic!("{name}：{errors:#?}"));
        total += validity_checks(&module).len();
        let mut eliminated = module.clone();
        checks::eliminate(&mut eliminated);
        verify(&eliminated).unwrap_or_else(|errors| panic!("{name}：{errors:#?}"));
        let left = validity_checks(&eliminated);
        assert!(left.is_empty(), "{name} 还剩 {left:?}");
    }
    assert!(total > 0, "样例里没有资源字段路径上的有效性检查");
}

#[test]
fn evaluator_resource_field_validity_checks_reach_zero() {
    let mut before_total = 0;
    for (name, program) in programs() {
        let module = build::module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        let targets = validity_checks(&module);
        let (budget, fuel) = (program.config.budget, program.config.fuel);
        let mut differ = Differ::new(&program, &module).unwrap();
        differ
            .run_metered(budget, fuel)
            .unwrap_or_else(|err| panic!("{name}：{err}"));
        let before = executed(&differ, &targets);

        let mut eliminated = module.clone();
        checks::eliminate(&mut eliminated);
        let mut differ = Differ::new(&program, &eliminated).unwrap();
        differ
            .run_metered(budget, fuel)
            .unwrap_or_else(|err| panic!("{name}：{err}"));
        let after = executed(&differ, &targets);
        assert_eq!(after, 0, "{name}");
        if before > 0 {
            eprintln!("{name}：资源字段有效性检查 {before} -> {after}");
        }
        before_total += before;
    }
    assert!(
        before_total > 0,
        "样例里没有执行到资源字段路径上的有效性检查"
    );
}

#[test]
fn check_elimination_preserves_sample_execution() {
    for (name, program) in programs() {
        let module = build::module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        let mut eliminated = module.clone();
        checks::eliminate(&mut eliminated);
        verify(&eliminated).unwrap_or_else(|errors| panic!("{name}：{errors:#?}"));
        for budget in [0, 1, program.config.budget] {
            for fuel in [0, 1, program.config.fuel] {
                let mut before = Differ::new(&program, &module).unwrap();
                let expected = before
                    .run_metered(budget, fuel)
                    .unwrap_or_else(|err| panic!("{name}：{err}"));
                let mut after = Differ::new(&program, &eliminated).unwrap();
                let actual = after
                    .run_metered(budget, fuel)
                    .unwrap_or_else(|err| panic!("{name}：{err}"));
                assert_eq!(
                    actual, expected,
                    "{name}（预算 {budget}，燃料 {fuel}）的故障、结果或余额不同"
                );
            }
        }
    }
}

fn program(regions: &str) -> Program {
    format!("{CONFIG}\n{regions}").parse().unwrap()
}

/// 消除检查后仍是检查的故障种类，按出现顺序。
fn remaining(module: &Module) -> Vec<Fault> {
    module
        .functions
        .values()
        .flat_map(instructions)
        .filter_map(|inst| match inst.op {
            Op::Check(kind, _) => Some(kind),
            _ => None,
        })
        .collect()
}

/// 消除检查，过校验器，并在几组余额下与参考执行器、与消除前逐项对照。
fn eliminated(program: &Program) -> Module {
    let module = build::module(program).unwrap();
    verify(&module).unwrap();
    let mut eliminated = module.clone();
    checks::eliminate(&mut eliminated);
    verify(&eliminated).unwrap_or_else(|errors| panic!("{errors:#?}"));
    for budget in [0, 1, 2, program.config.budget] {
        for fuel in [0, 1, program.config.fuel] {
            let expected = Differ::new(program, &module)
                .unwrap()
                .run_metered(budget, fuel)
                .unwrap();
            let actual = Differ::new(program, &eliminated)
                .unwrap()
                .run_metered(budget, fuel)
                .unwrap_or_else(|err| panic!("预算 {budget}，燃料 {fuel}：{err}"));
            assert_eq!(actual, expected, "预算 {budget}，燃料 {fuel}");
        }
    }
    eliminated
}

#[test]
fn an_upward_counted_loop_keeps_its_lower_bound() {
    // 归纳变量从 0 往上走：拓宽只放开上界，循环体里它在 [0, n)，乘常数与自增都不溢出；
    // 累加的和没有上界，那条加法的检查留着。
    let module = eliminated(&program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"n":{"Value":"i32"},"k":{"Value":"i32"},"one":{"Value":"i32"},"idx":{"Value":"i32"},"more":{"Value":"bool"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["i",0]
main:1 - Int ["n",3]
main:2 - Int ["sum",0]
head:0 - Less ["more","i","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 - Int ["k",715827882]
body:1 ! Arithmetic32 ["idx","Mul","i","k"]
body:2 - Int ["one",1]
body:3 ! Add ["i","i","one"]
body:4 ! Add ["sum","sum","idx"]
body:5 ! Back "head:0"
done:0 - Return "sum"
"#,
    ));
    assert_eq!(remaining(&module), [Fault::Overflow]);
    assert_eq!(assumptions(&module), [Evidence::Range, Evidence::Range]);
}

#[test]
fn a_bound_that_moves_is_widened_away() {
    // 起点来自世界、往下走的归纳变量：循环体里只知道它大于 0。减一不会溢出；乘常数可能溢出，
    // 检查必须留着（起点 1 时不溢出，对照在这组输入上仍然一致）。
    let module = eliminated(&program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"pp":{"Inout":"Pair"},"px":{"Inout":"i32"},"i":{"Value":"i32"},"zero":{"Value":"i32"},"k":{"Value":"i32"},"one":{"Value":"i32"},"idx":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Resource ["pp","pairs"]
main:1 ! Field ["px","pp","x"]
main:2 ! Read ["i","px"]
main:3 - Int ["zero",0]
main:4 - Int ["idx",0]
head:0 - Less ["more","zero","i"]
head:1 - Branch ["more","body:0","done:0"]
body:0 - Int ["one",1]
body:1 ! Arithmetic32 ["i","Sub","i","one"]
body:2 - Int ["k",3]
body:3 ! Arithmetic32 ["idx","Mul","i","k"]
body:4 ! Back "head:0"
done:0 - Return "idx"
"#,
    ));
    assert_eq!(remaining(&module), [Fault::Overflow]);
    assert!(assumptions(&module).contains(&Evidence::Range));

    // 上下都动的变量两界都拓宽：一圈加一、一圈减二，循环体里的自增不能凭值域删。
    let module = eliminated(&program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"two":{"Value":"i32"},"more":{"Value":"bool"},"odd":{"Value":"bool"},"count":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["i",0]
main:1 - Int ["count",0]
main:2 - Int ["n",3]
main:3 - Int ["one",1]
main:4 - Int ["two",2]
head:0 - Less ["more","count","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Add ["count","count","one"]
body:1 - Equal ["odd","count","two",false]
body:2 - Branch ["odd","down:0","up:0"]
down:0 ! Arithmetic32 ["i","Sub","i","two"]
down:1 - Jump "again:0"
up:0 ! Add ["i","i","one"]
up:1 - Jump "again:0"
again:0 ! Back "head:0"
done:0 - Return "i"
"#,
    ));
    // count 的自增可证（count < 3）；i 的加与减都留着。
    assert_eq!(remaining(&module), [Fault::Overflow, Fault::Overflow]);
}

#[test]
fn a_projected_element_is_valid_until_something_kills_it() {
    // 下标投影刚建立的元素位置是有效的：随后的读不必再验；清空数组之后同一个位置的读必须再验，
    // 并且确实在那里以无效位置失败。
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"Ints"},"e":{"Inout":"i32"},"i":{"Value":"i32"},"v":{"Value":"i32"},"w":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
main:0 - Resource ["a","items"]
main:1 - Int ["i",1]
main:2 ! Index ["e","a","i"]
main:3 ! Read ["v","e"]
main:4 ! Builtin ["u","ArrayClear",["a"],false]
main:5 ! Read ["w","e"]
main:6 - Return "v"
"#,
    );
    let module = eliminated(&program);
    let function = &module.functions["main"];
    let validity: Vec<bool> = instructions(function)
        .filter_map(|inst| match &inst.op {
            Op::Check(Fault::InvalidLocation, test) | Op::Assume(Fault::InvalidLocation, test, _)
                if matches!(definition(function, *test).map(|inst| &inst.op), Some(Op::Valid(_))) =>
            {
                Some(matches!(inst.op, Op::Check(..)))
            }
            _ => None,
        })
        .collect();
    // 依次是：数组本身（结构性恒真）、投影出的元素（刚建立）、清空时的数组、清空后的元素。
    assert_eq!(validity.last(), Some(&true), "清空之后的元素读必须仍是检查");
    assert_eq!(validity.iter().filter(|check| **check).count(), 1, "{validity:?}");
    let mut differ = Differ::new(&program, &module).unwrap();
    let frames = differ.run_metered(program.config.budget, program.config.fuel).unwrap();
    assert!(format!("{frames:?}").contains("InvalidLocation"), "{frames:?}");
}

#[test]
fn a_branch_on_the_length_proves_the_index_until_the_array_changes() {
    // 循环条件 i < len(a) 留下「i 在界内」的世界事实，循环体里同一数组的下标检查由它证明；
    // 追加之后长度事实被杀，同一下标的第二次投影要重新检查。
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"Ints"},"r":{"ReadOnly":"Ints"},"e":{"Inout":"i32"},"f":{"Inout":"i32"},"i":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"more":{"Value":"bool"},"v":{"Value":"i32"},"w":{"Value":"i32"},"sum":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
main:0 - Resource ["a","items"]
main:1 - Int ["i",0]
main:2 - Int ["sum",0]
main:3 - BorrowRead ["r","a"]
head:0 ! Builtin ["n","ArrayLength",["r"],false]
head:1 - Less ["more","i","n"]
head:2 - Branch ["more","body:0","done:0"]
body:0 ! Index ["e","a","i"]
body:1 ! Read ["v","e"]
body:2 ! Builtin ["u","ArrayPush",["a","v"],false]
body:3 ! Index ["f","a","i"]
body:4 ! Read ["w","f"]
body:5 - Int ["one",1]
body:6 ! Add ["i","i","one"]
body:7 - Equal ["more","i","one",false]
body:8 - Branch ["more","again:0","done:0"]
again:0 ! Back "head:0"
done:0 - Return "sum"
"#,
    );
    let module = eliminated(&program);
    // 两次下标投影各有一条「下标对长度」的检查：第一条由分支证明，第二条在追加之后，留着。
    assert_eq!(
        remaining(&module).iter().filter(|kind| **kind == Fault::OutOfBounds).count(),
        1,
        "{:?}",
        remaining(&module)
    );
}

#[test]
fn a_short_circuit_result_carries_the_ranges_of_the_path_that_set_it() {
    // 布尔槽在两条路径上分别置真置假后汇合：之后按它分支，真的一侧只可能从置真的路径来，
    // 那条路径上「j < 4」成立，j * k 不溢出；假的一侧没有这个范围，同样的乘法检查留着。
    let module = eliminated(&program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"pp":{"Inout":"Pair"},"px":{"Inout":"i32"},"j":{"Value":"i32"},"zero":{"Value":"i32"},"four":{"Value":"i32"},"k":{"Value":"i32"},"t":{"Value":"bool"},"ok":{"Value":"bool"},"r":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["pp","pairs"]
main:1 ! Field ["px","pp","x"]
main:2 ! Read ["j","px"]
main:3 - Int ["zero",0]
main:4 - Int ["four",4]
main:5 - Int ["k",500000000]
main:6 - Less ["t","j","zero"]
main:7 - Branch ["t","no:0","low:0"]
low:0 - Less ["t","j","four"]
low:1 - Branch ["t","yes:0","no:0"]
yes:0 - Const ["ok",true]
yes:1 - Jump "join:0"
no:0 - Const ["ok",false]
no:1 - Jump "join:0"
join:0 - Branch ["ok","in:0","out:0"]
in:0 ! Arithmetic32 ["r","Mul","j","k"]
in:1 - Return "r"
out:0 ! Arithmetic32 ["r","Sub","j","j"]
out:1 ! Arithmetic32 ["r","Mul","r","k"]
out:2 - Return "r"
"#,
    ));
    // 真的一侧的乘法已证明；假的一侧 j - j 的减法与随后的乘法都没有范围可凭（j 任意）……
    // 其中减法结果恒为 0 分析不出，两条都留着。
    assert_eq!(remaining(&module), [Fault::Overflow, Fault::Overflow], "{module}");
}
