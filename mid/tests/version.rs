//! 循环版本化：批量预检与下标对长度的守卫、快版里的扣减、账本边界扫描。

mod common;

use faux_exec::ir::Program;
use faux_mid::{
    build, checks,
    eval::Differ,
    ir::{Function, Inst, Module, Op},
    meter, sweep,
    verify::verify,
    version,
};

/// 一个 8×8 的格子资源，另有一个空数组和一个标量。
fn program(regions: &str) -> Program {
    let cells = (0..64).map(|cell| (cell % 5).to_string()).collect::<Vec<_>>().join(",");
    format!(
        r#"{{"session":"version","entry":"main","layouts":{{"Ints":{{"Array":"i32"}},"Grid":{{"Record":{{"cells":"Ints","seen":"Ints","total":"i32"}}}},"bool":"Bool","i32":"I32","unit":{{"Record":{{}}}}}},"resources":{{"grid":["Grid",{{"cells":[{cells}],"seen":[],"total":0}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":256,"fuel":256}}
{regions}"#
    )
    .parse()
    .unwrap()
}

fn instructions(function: &Function) -> impl Iterator<Item = &Inst> {
    function.blocks.iter().flat_map(|block| &block.body)
}

fn count(module: &Module, test: impl Fn(&Op) -> bool) -> usize {
    module
        .functions
        .values()
        .flat_map(instructions)
        .filter(|inst| test(&inst.op))
        .count()
}

/// 全速版管线里版本化前后的几步：检查消除、余额局部化、循环版本化、再消除检查。
fn versioned(program: &Program) -> (Module, usize) {
    let mut module = build::module(program).unwrap();
    checks::eliminate(&mut module);
    meter::localize(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    let done = version::run(&mut module).len();
    checks::eliminate(&mut module);
    verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    meter::verify(&module).unwrap_or_else(|errors| panic!("{errors:#?}"));
    (module, done)
}

/// 两层计数循环扫一个资源数组：按下标读元素累加，写回资源。
const SCAN: &str = r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"g":{"Inout":"Grid"},"cs":{"Inout":"Ints"},"e":{"Inout":"i32"},"tp":{"Inout":"i32"},"y":{"Value":"i32"},"x":{"Value":"i32"},"rows":{"Value":"i32"},"cols":{"Value":"i32"},"one":{"Value":"i32"},"at":{"Value":"i32"},"v":{"Value":"i32"},"sum":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Resource ["g","grid"]
main:1 - Int ["sum",0]
main:2 - Int ["y",0]
main:3 - Int ["rows",8]
main:4 - Int ["cols",8]
main:5 - Int ["one",1]
row:0 - Less ["more","y","rows"]
row:1 - Branch ["more","row:2","end:0"]
row:2 - Int ["x",0]
col:0 - Less ["more","x","cols"]
col:1 - Branch ["more","col:2","next:0"]
col:2 ! Arithmetic32 ["at","Mul","y","cols"]
col:3 ! Add ["at","at","x"]
col:4 ! Field ["cs","g","cells"]
col:5 ! Index ["e","cs","at"]
col:6 ! Read ["v","e"]
col:7 ! Add ["sum","sum","v"]
col:8 ! Add ["x","x","one"]
col:9 ! Back "col:0"
next:0 ! Add ["y","y","one"]
next:1 ! Back "row:0"
end:0 ! Field ["tp","g","total"]
end:1 ! Write ["tp","sum"]
end:2 - Return "sum"
"#;

#[test]
fn a_counted_scan_gets_a_guarded_fast_version() {
    let program = program(SCAN);
    let (module, done) = versioned(&program);
    assert_eq!(done, 1);
    // 快版里计费都换成扣减，原样副本里仍是带检查的计费：两层回边各一条。
    assert_eq!(count(&module, |op| matches!(op, Op::DebitLocal(..))), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::ChargeLocal(..))), 2);
    assert_eq!(count(&module, |op| matches!(op, Op::MeterGuardLocal(..))), 1);
    // 守卫的上界：外层 8 圈，每圈内层 8 次回边加自己的一次回边，共 72 次；再加停在失败上的一圈
    // 至多走完内层的 8 次。都沿袭入口。
    let main = &module.functions["main"];
    let limits: Vec<u64> = instructions(main)
        .find_map(|inst| match &inst.op {
            Op::MeterGuardLocal(budget, owned, inherited, ..) => Some([*budget, *owned, *inherited]),
            _ => None,
        })
        .unwrap()
        .iter()
        .map(|value| {
            instructions(main)
                .find(|inst| inst.results.first().is_some_and(|(id, _)| id == value))
                .and_then(|inst| match &inst.op {
                    Op::Const(literal) => literal.as_u64(),
                    _ => None,
                })
                .unwrap()
        })
        .collect();
    assert_eq!(limits, [80, 0, 80]);
    // 快版里的下标检查已凭守卫里的长度条件证明：只剩原样副本里那一条。
    let bounds = count(&module, |op| matches!(op, Op::Check(faux_exec::model::Fault::OutOfBounds, _)));
    assert_eq!(bounds, 1, "{module}");
    let mut differ = Differ::new(&program, &module).unwrap();
    differ.run_metered(256, 256).unwrap();
}

#[test]
fn the_fast_version_matches_the_reference_at_every_balance() {
    let program = program(SCAN);
    let (module, _) = versioned(&program);
    let report = sweep::sweep(&program, &module).unwrap_or_else(|error| panic!("{error}"));
    assert!(report.modes.iter().all(|mode| mode.total_cases() > 0));
}

fn bounds_checks(module: &Module) -> usize {
    let main = &module.functions["main"];
    instructions(main)
        .filter(|inst| match &inst.op {
            Op::Check(_, test) => instructions(main).any(|other| {
                other.results.first().is_some_and(|(id, _)| id == test)
                    && matches!(other.op, Op::IndexInBounds(..))
            }),
            _ => false,
        })
        .count()
}

fn swept(program: &Program, module: &Module) {
    let report = sweep::sweep(program, module).unwrap_or_else(|error| panic!("{error}"));
    assert!(report.modes.iter().all(|mode| mode.total_cases() > 0));
}

/// 一层计数循环：读 cells[i]，把读到的值追加到 `target` 数组。
fn appending(target: &str) -> Program {
    program(&format!(
        r#"region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"g":{{"Inout":"Grid"}},"cs":{{"Inout":"Ints"}},"out":{{"Inout":"Ints"}},"e":{{"Inout":"i32"}},"i":{{"Value":"i32"}},"n":{{"Value":"i32"}},"one":{{"Value":"i32"}},"v":{{"Value":"i32"}},"more":{{"Value":"bool"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
main:0 - Resource ["g","grid"]
main:1 - Int ["i",0]
main:2 - Int ["n",64]
main:3 - Int ["one",1]
head:0 - Less ["more","i","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Field ["cs","g","cells"]
body:1 ! Index ["e","cs","i"]
body:2 ! Read ["v","e"]
body:3 ! Field ["out","g","{target}"]
body:4 ! Builtin ["u","ArrayPush",["out","v"],false]
body:5 ! Add ["i","i","one"]
body:6 ! Back "head:0"
done:0 - Return "i"
"#
    ))
}

#[test]
fn a_length_guard_needs_the_length_to_stay_put() {
    // 追加到别的数组：被读数组的长度在循环里不变，下标检查并进守卫，快版里不再有。
    let other = appending("seen");
    let (module, done) = versioned(&other);
    assert_eq!(done, 1);
    assert_eq!(bounds_checks(&module), 1, "{module}");
    swept(&other, &module);

    // 追加到被读的数组自己：长度每圈都变，只做批量预检，两份循环里的下标检查都留着。
    let same = appending("cells");
    let (module, done) = versioned(&same);
    assert_eq!(done, 1);
    assert!(count(&module, |op| matches!(op, Op::DebitLocal(..))) > 0);
    assert_eq!(bounds_checks(&module), 2, "{module}");
    swept(&same, &module);
}

#[test]
fn paths_with_different_charges_and_an_early_exit_keep_their_balances() {
    // 一条路径多一次计费并提前跳出，跳出时带走循环里定义的值；另一条路径走回边。守卫按最贵的
    // 路径预检，快版里每条路径扣自己走过的次数，出口处两份循环的值汇合。
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"g":{"Inout":"Grid"},"cs":{"Inout":"Ints"},"e":{"Inout":"i32"},"i":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"four":{"Value":"i32"},"v":{"Value":"i32"},"sum":{"Value":"i32"},"hit":{"Value":"bool"},"more":{"Value":"bool"}},"owner":"mod","lower":null}
main:0 - Resource ["g","grid"]
main:1 - Int ["i",0]
main:2 - Int ["n",64]
main:3 - Int ["one",1]
main:4 - Int ["four",4]
main:5 - Int ["sum",0]
main:6 - Int ["v",0]
head:0 - Less ["more","i","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Field ["cs","g","cells"]
body:1 ! Index ["e","cs","i"]
body:2 ! Read ["v","e"]
body:3 ! Add ["sum","sum","v"]
body:4 - Equal ["hit","v","four",false]
body:5 - Branch ["hit","found:0","next:0"]
found:0 ! Charge {"node":"found","ordinal":0}
found:1 ! Add ["sum","sum","i"]
found:2 - Jump "done:0"
next:0 ! Add ["i","i","one"]
next:1 ! Back "head:0"
done:0 ! Add ["sum","sum","v"]
done:1 - Return "sum"
"#,
    );
    let (module, done) = versioned(&program);
    assert_eq!(done, 1, "{module}");
    assert_eq!(bounds_checks(&module), 1, "{module}");
    swept(&program, &module);
}

#[test]
fn loops_without_a_sound_trip_bound_or_with_observers_are_left_alone() {
    // 回绕整数作归纳变量：加法不报溢出，回边上的值不单调，没有回边次数的上界。
    let wrapping: Program = r#"{"session":"version.wrap","entry":"main","layouts":{"bool":"Bool","i32":"I32","narrow":{"Number":{"Integer":{"bits":8,"signed":false,"overflow":"Wrap"}}},"unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":512,"fuel":512}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"narrow"},"n":{"Value":"narrow"},"one":{"Value":"narrow"},"more":{"Value":"bool"},"out":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["i",0]
main:1 - Const ["n",200]
main:2 - Const ["one",1]
head:0 ! Numeric ["more","Lt","i","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Numeric ["i","Add","i","one"]
body:1 ! Back "head:0"
done:0 ! Convert ["out","i"]
done:1 - Return "out"
"#
    .parse()
    .unwrap();
    let (module, done) = versioned(&wrapping);
    assert_eq!(done, 0);
    assert_eq!(count(&module, |op| matches!(op, Op::DebitLocal(..) | Op::MeterGuardLocal(..))), 0);

    // 循环里有未内联的调用：被调者自己计费，是账本观察者，循环不做快版。
    let calling: Program = r#"{"session":"version.call","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":512,"fuel":512}
region main {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"more":{"Value":"bool"},"u":{"Value":"unit"}},"owner":null,"lower":null}
main:0 - Int ["i",0]
main:1 - Int ["n",100]
main:2 - Int ["one",1]
head:0 - Less ["more","i","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Call ["u","noop",{}]
step:0 ! Add ["i","i","one"]
step:1 ! Back "head:0"
done:0 - Return "i"
region noop {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
noop:0 - Const ["u",{}]
noop:1 - Return "u"
"#
    .parse()
    .unwrap();
    let (module, done) = versioned(&calling);
    assert_eq!(done, 0);
    assert_eq!(count(&module, |op| matches!(op, Op::DebitLocal(..))), 0);
}

/// 手写的局部余额形：守卫、成立一侧 `fast`、另一侧照常计费。
fn guarded(limits: [u64; 3], fast: &str) -> Module {
    format!(
        r#"{{"session":"debit","entry":"main","layouts":{{"bool":"Bool","i32":"I32","u64":{{"Number":{{"Integer":{{"bits":64,"signed":false,"overflow":"Check"}}}}}}}},"resources":{{}},"components":{{}},"installed":[],"before_resume":null,"budget":8,"fuel":8}}
func main {{"header":{{"signature":{{"params":[],"result":"i32"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}}]}}
b0():
  v0: u64, v1: u64 = ReadLedger
  v2: u64 = Const {}
  v3: u64 = Const {}
  v4: u64 = Const {}
  v5: bool = MeterGuardLocal ["v2","v3","v4","v0","v1"]
  Br ["v5",["b1",["v0","v1"]],["b2",["v0","v1"]]]
{fast}
b2(v14: u64, v15: u64):
  v16: u64, v17: u64 = ChargeLocal ["Forced","v14","v15"] @"main.next:0" f0
  Jump ["b3",["v16","v17"]]
b3(v18: u64, v19: u64):
  v9: i32 = Const 0
  WriteLedger ["v18","v19"]
  Ret ["v9"]
"#,
        limits[0], limits[1], limits[2]
    )
    .parse()
    .unwrap()
}

fn rejected(module: &Module, reason: &str) {
    let errors = verify(module).expect_err("应被校验器拒绝");
    assert!(
        errors.iter().any(|error| error.to_string().contains(reason)),
        "{errors:#?}"
    );
}

#[test]
fn the_verifier_recomputes_what_a_guard_covers() {
    let once = r#"b1(v10: u64, v11: u64):
  v12: u64, v13: u64 = DebitLocal ["Forced","v10","v11","v5"] @"main.next:0" f0
  Jump ["b3",["v12","v13"]]"#;
    verify(&guarded([1, 1, 0], once)).unwrap_or_else(|errors| panic!("{errors:#?}"));
    // 守卫的数比成立一侧实际可能的计费少。
    rejected(&guarded([0, 1, 0], once), "超过预检");
    rejected(&guarded([1, 0, 0], once), "超过预检");
    // 成立一侧里有没有上界的循环。
    let spinning = r#"b1(v10: u64, v11: u64):
  v12: u64, v13: u64 = DebitLocal ["Forced","v10","v11","v5"] @"main.next:0" f0
  v20: bool = Const true
  Br ["v20",["b1",["v12","v13"]],["b3",["v12","v13"]]]"#;
    rejected(&guarded([9, 9, 0], spinning), "算不出计费上界");
    // 扣减用的守卫不是它所在一侧的分支条件。
    let stray: Module = guarded([1, 1, 0], once)
        .to_string()
        .replace(r#"ChargeLocal ["Forced","v14","v15"]"#, r#"DebitLocal ["Forced","v14","v15","v5"]"#)
        .parse()
        .unwrap();
    rejected(&stray, "不在守卫");
}

#[test]
fn a_last_lap_that_ends_in_a_fault_is_counted() {
    // 检查把下标收紧到 64 以内，回边至多走 64 次；但第 65 圈会先付费，再在检查上失败。这一圈
    // 不经过任何出口，守卫也得付得起它，否则余额恰差一次时报出的是后面的越界，不是耗尽。
    let looping = r#"b1(v10: u64, v11: u64):
  v20: i32 = Const 0
  v21: i32 = Const 1
  v22: i32 = Const 64
  Jump ["b4",["v20","v10","v11"]]
b4(v23: i32, v24: u64, v25: u64):
  v26: bool = Icmp ["Eq","v24","v25"]
  Br ["v26",["b3",["v24","v25"]],["b5",["v24","v25"]]]
b5(v27: u64, v28: u64):
  v12: u64, v13: u64 = DebitLocal ["Forced","v27","v28","v5"] @"main.next:0" f0
  v29: bool = Icmp ["Lt","v23","v22"]
  Check ["OutOfBounds","v29"] @"main.at:0" f0
  v30: i32, v31: bool = OvArith ["Add","v23","v21"]
  Check ["Overflow","v31"] @"main.add:0" f0
  Jump ["b4",["v30","v12","v13"]]"#;
    rejected(&guarded([64, 64, 0], looping), "超过预检");
    verify(&guarded([65, 65, 0], looping)).unwrap_or_else(|errors| panic!("{errors:#?}"));
}
