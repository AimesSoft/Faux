mod common;

use common::*;
use faux_exec::{
    ir::{Program, Site},
    model::{Fault, World},
    reference::{ExecutionFault, Segment, Status},
};
use faux_mid::{
    build,
    eval::{Differ, Frame, Pairing},
    ir::*,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// 在程序里加几个区域；区域文本按执行形文本写，会话头沿用原程序的。
fn with_regions(program: &Program, regions: &str) -> Program {
    let config = serde_json::to_string(&program.config).unwrap();
    let extra: Program = format!("{config}\n{regions}").parse().unwrap();
    let mut program = program.clone();
    program.regions.extend(extra.regions);
    program
}

fn entry(program: &Program, region: &str) -> Program {
    let mut program = program.clone();
    program.config.entry = region.into();
    program
}

/// 构形后差分，每帧给定预算和燃料；两边不一致就失败。返回参考执行器各帧的结果。
fn differ(name: &str, program: &Program, budget: u64, fuel: u64) -> Vec<Frame> {
    let module = build::module(program).unwrap_or_else(|err| panic!("{name}：{err}"));
    let mut differ = Differ::new(program, &module).unwrap();
    differ
        .run_metered(budget, fuel)
        .unwrap_or_else(|err| panic!("{name}（预算 {budget}，燃料 {fuel}）：{err}"))
}

/// 按会话头的余额差分，并核对与 `Program::run` 的结局相同。
fn matches_run(name: &str, program: &Program) -> Vec<Frame> {
    let frames = differ(name, program, program.config.budget, program.config.fuel);
    let (_, status) = program.run().unwrap();
    let last = &frames.last().unwrap().outcome;
    match (&status, last) {
        (Status::Failed(kind), Err(fault)) => assert_eq!(*kind, fault.kind, "{name}"),
        (status, Ok(last)) => assert_eq!(status, last, "{name}"),
        _ => panic!("{name}：Program::run 是 {status:?}，差分最后一帧是 {last:?}"),
    }
    frames
}

fn fault(kind: Fault, frame: u64, segment: u64, site: &str) -> Result<Status, ExecutionFault> {
    Err(ExecutionFault {
        kind,
        frame,
        segment,
        site: site.parse().unwrap(),
    })
}

fn done(value: Value) -> Result<Status, ExecutionFault> {
    Ok(Status::Done(value))
}

fn outcomes(frames: &[Frame]) -> Vec<Result<Status, ExecutionFault>> {
    frames.iter().map(|frame| frame.outcome.clone()).collect()
}

/// 扫一遍预算和燃料，每种组合都差分；返回见到的计费耗尽故障。
fn sweep(name: &str, program: &Program, budgets: &[u64], fuels: &[u64]) -> Vec<ExecutionFault> {
    let mut exhausted = vec![];
    for &budget in budgets {
        for &fuel in fuels {
            for frame in differ(name, program, budget, fuel) {
                if let Err(fault) = frame.outcome
                    && matches!(fault.kind, Fault::Abandoned | Fault::FuelExhausted)
                {
                    exhausted.push(fault);
                }
            }
        }
    }
    exhausted
}

#[test]
fn every_sample_matches_program_run() {
    for (name, program) in programs() {
        matches_run(&name, &program);
    }
}

#[test]
fn exec_samples_under_every_small_meter() {
    let mut exhausted = vec![];
    for (name, program) in programs()
        .into_iter()
        .filter(|(name, _)| name.starts_with("exec/"))
    {
        exhausted.extend(sweep(
            &name,
            &program,
            &(0..=8).collect::<Vec<_>>(),
            &[0, 1, 2, 3, 4],
        ));
    }
    assert!(exhausted.iter().any(|fault| fault.kind == Fault::Abandoned));
    assert!(
        exhausted
            .iter()
            .any(|fault| fault.kind == Fault::FuelExhausted)
    );
}

#[test]
fn loads_under_assorted_meters() {
    let budgets = [0, 1, 2, 3, 5, 8, 13, 100, 1000, 5000, 100000];
    let fuels = [0, 1, 2, 3, 100000];
    let mut exhausted = vec![];
    for (name, program) in programs()
        .into_iter()
        .filter(|(name, _)| name.starts_with("loads/"))
    {
        exhausted.extend(sweep(&name, &program, &budgets, &fuels));
    }
    assert!(exhausted.iter().any(|fault| fault.kind == Fault::Abandoned));
    assert!(
        exhausted
            .iter()
            .any(|fault| fault.kind == Fault::FuelExhausted)
    );
}

/// 会溢出、除零、MIN/-1、移位越界、浮点转整数越界、计费耗尽的小程序；每个区域单独作入口。
const FAULTS: &str = r#"
{"session":"faults","entry":"overflow","layouts":{"bool":"Bool","f64":{"Number":"F64"},"fix":{"Number":"Fix"},"i16s":{"Number":{"Integer":{"bits":16,"signed":true,"overflow":"Saturate"}}},"i16w":{"Number":{"Integer":{"bits":16,"signed":true,"overflow":"Wrap"}}},"i32":"I32","i64":"I64"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":8}
region overflow {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"}},"owner":null,"lower":null}
overflow:0 - Int ["a",2147483647]
overflow:1 - Int ["b",1]
overflow:2 ! Add ["a","a","b"]
overflow:3 - Return "a"
region divide {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"z":{"Value":"i32"}},"owner":null,"lower":null}
divide:0 - Int ["a",7]
divide:1 - Int ["z",0]
divide:2 ! Arithmetic32 ["a","Div","a","z"]
divide:3 - Return "a"
region minus {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"m":{"Value":"i32"},"q":{"Value":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
minus:0 - Int ["a",-2147483648]
minus:1 - Int ["m",-1]
minus:2 ! Arithmetic32 ["r","Rem","a","m"]
minus:3 ! Arithmetic32 ["q","Div","a","m"]
minus:4 - Return "q"
region remainder {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"i32"},"m":{"Value":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
remainder:0 - Int ["a",-2147483648]
remainder:1 - Int ["m",-1]
remainder:2 ! Arithmetic32 ["r","Rem","a","m"]
remainder:3 - Return "r"
region wrap {"signature":{"params":[],"result":"i16w"},"slots":{"a":{"Value":"i16w"},"m":{"Value":"i16w"},"q":{"Value":"i16w"},"r":{"Value":"i16w"}},"owner":null,"lower":null}
wrap:0 - Const ["a",-32768]
wrap:1 - Const ["m",-1]
wrap:2 ! Numeric ["q","Div","a","m"]
wrap:3 ! Numeric ["r","Rem","a","m"]
wrap:4 ! Numeric ["q","Add","q","r"]
wrap:5 - Return "q"
region saturate {"signature":{"params":[],"result":"i16s"},"slots":{"a":{"Value":"i16s"},"m":{"Value":"i16s"},"q":{"Value":"i16s"},"r":{"Value":"i16s"}},"owner":null,"lower":null}
saturate:0 - Const ["a",-32768]
saturate:1 - Const ["m",-1]
saturate:2 ! Numeric ["q","Div","a","m"]
saturate:3 ! Numeric ["r","Rem","a","m"]
saturate:4 ! Numeric ["q","Add","q","r"]
saturate:5 - Return "q"
region fixzero {"signature":{"params":[],"result":"fix"},"slots":{"a":{"Value":"fix"},"z":{"Value":"fix"}},"owner":null,"lower":null}
fixzero:0 - Const ["a",4294967296]
fixzero:1 - Const ["z",0]
fixzero:2 ! Numeric ["a","Div","a","z"]
fixzero:3 - Return "a"
region fixmin {"signature":{"params":[],"result":"fix"},"slots":{"a":{"Value":"fix"},"m":{"Value":"fix"}},"owner":null,"lower":null}
fixmin:0 - Const ["a",-9223372036854775808]
fixmin:1 - Const ["m",-4294967296]
fixmin:2 ! Numeric ["a","Div","a","m"]
fixmin:3 - Return "a"
region shift {"signature":{"params":[],"result":"i64"},"slots":{"a":{"Value":"i64"},"n":{"Value":"i32"}},"owner":null,"lower":null}
shift:0 - Const ["a",1]
shift:1 - Int ["n",63]
shift:2 ! Numeric ["a","Shl","a","n"]
shift:3 - Return "a"
region float {"signature":{"params":[],"result":"i32"},"slots":{"d":{"Value":"f64"},"n":{"Value":"i32"}},"owner":null,"lower":null}
float:0 - Const ["d",9094988921128908188]
float:1 ! Numeric ["d","Mul","d","d"]
float:2 ! Convert ["n","d"]
float:3 - Return "n"
region nan {"signature":{"params":[],"result":"bool"},"slots":{"d":{"Value":"f64"},"e":{"Value":"bool"},"l":{"Value":"bool"}},"owner":null,"lower":null}
nan:0 - Const ["d",9221120237041090560]
nan:1 - Equal ["e","d","d",false]
nan:2 ! Numeric ["l","Lt","d","d"]
nan:3 - Equal ["e","e","l",true]
nan:4 - Return "e"
region fuel {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"one":{"Value":"i32"}},"owner":"mod","lower":null}
fuel:0 - Int ["i",0]
fuel:1 - Int ["one",1]
fuel.loop:0 ! Add ["i","i","one"]
fuel.again:0 ! Back "fuel.loop:0"
region budget {"signature":{"params":[],"result":"i32"},"slots":{"i":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
budget:0 - Int ["i",0]
budget:1 - Int ["one",1]
budget.loop:0 ! Add ["i","i","one"]
budget.again:0 ! Back "budget.loop:0"
"#;

fn faults() -> Program {
    FAULTS.parse().unwrap()
}

#[test]
fn handwritten_faults() {
    let program = faults();
    for (region, expected) in [
        ("overflow", fault(Fault::Overflow, 0, 0, "overflow:2")),
        ("divide", fault(Fault::DivideZero, 0, 0, "divide:2")),
        ("minus", fault(Fault::Overflow, 0, 0, "minus:3")),
        ("remainder", done(json!(0))),
        ("wrap", done(json!(-32768))),
        ("saturate", done(json!(32767))),
        ("fixzero", fault(Fault::DivideZero, 0, 0, "fixzero:2")),
        ("fixmin", fault(Fault::Overflow, 0, 0, "fixmin:2")),
        ("shift", fault(Fault::Overflow, 0, 0, "shift:2")),
        ("float", fault(Fault::Overflow, 0, 0, "float:2")),
        ("nan", done(json!(true))),
        ("fuel", fault(Fault::FuelExhausted, 0, 0, "fuel.again:0")),
        ("budget", fault(Fault::Abandoned, 0, 0, "budget.again:0")),
    ] {
        let program = entry(&program, region);
        let frames = matches_run(region, &program);
        assert_eq!(outcomes(&frames), [expected], "{region}");
    }
}

#[test]
fn handwritten_faults_under_small_meters() {
    let program = faults();
    for region in program.regions.keys() {
        sweep(
            region,
            &entry(&program, region),
            &[0, 1, 2, 5, 9, 64],
            &[0, 1, 7, 8],
        );
    }
}

/// 让测试里的纯标量函数真的跑起来：几组实参分别走到正常返回和各个故障位点。
const MIX_DRIVER: &str = r#"
region drive {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"u8w"},"b":{"Value":"i16s"},"c":{"Value":"fix"},"d":{"Value":"f64"},"n":{"Value":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
drive:0 - Const ["a",200]
drive:1 - Const ["b",B]
drive:2 - Const ["c",C]
drive:3 - Const ["d",D]
drive:4 - Int ["n",3]
drive.call:0 ! Call ["r","mix",{"a":"a","b":"b","c":"c","d":"d","n":"n"}]
drive:5 - Return "r"
"#;

/// 有归属的计数循环。
const COUNT_DRIVER: &str = r#"
region tally {"signature":{"params":[],"result":"Pair"},"slots":{"n":{"Value":"i32"},"p":{"Value":"Pair"},"r":{"Value":"Pair"}},"owner":null,"lower":null}
tally:0 - Int ["n",4]
tally:1 - Const ["p",{"x":1,"y":2}]
tally.call:0 ! Call ["r","count",{"n":"n","p":"p"}]
tally:2 - Return "r"
"#;

#[test]
fn scalar_functions_driven() {
    let base: Program = SCALAR.parse().unwrap();
    let one = "4294967296";
    let two = "4611686018427387904";
    for ((b, c, d), expected) in [
        (("-32768", one, two), done(json!(1))),
        (("0", one, two), fault(Fault::DivideZero, 0, 0, "mix:2")),
        (
            ("5", "9223372036854775807", two),
            fault(Fault::Overflow, 0, 0, "mix:3"),
        ),
        (("5", "0", two), fault(Fault::DivideZero, 0, 0, "mix:4")),
        (
            ("5", one, "9094988921128908188"),
            fault(Fault::Overflow, 0, 0, "mix:14"),
        ),
    ] {
        let drivers = MIX_DRIVER
            .replace("\"b\",B", &format!("\"b\",{b}"))
            .replace("\"c\",C", &format!("\"c\",{c}"))
            .replace("\"d\",D", &format!("\"d\",{d}"));
        let program = entry(&with_regions(&base, &drivers), "drive");
        let frames = matches_run("scalar drive", &program);
        assert_eq!(outcomes(&frames), [expected], "b={b} c={c} d={d}");
        sweep("scalar drive", &program, &[0, 1, 2], &[0, 1]);
    }
    // 有归属的计数循环：强制计费和回边计费都计燃料，扫一遍每个耗尽点。
    let program = entry(&with_regions(&base, COUNT_DRIVER), "tally");
    let frames = matches_run("scalar tally", &program);
    assert_eq!(outcomes(&frames), [done(json!({"x":7,"y":8}))]);
    let exhausted = sweep(
        "scalar tally",
        &program,
        &(0..=8).collect::<Vec<_>>(),
        &(0..=7).collect::<Vec<_>>(),
    );
    let sites: std::collections::BTreeSet<String> = exhausted
        .iter()
        .map(|fault| fault.site.to_string())
        .collect();
    for site in ["tally.call:1", "count.body:0", "count.again:0"] {
        assert!(sites.contains(site), "没有在 {site} 耗尽过：{sites:?}");
    }
}

/// 结构程序：组件游标要有组件可走；循环里挂起的区域由一个入口调起来。
const SHAPES_DRIVERS: &str = r#"
region drive {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
drive:0 - Int ["n",3]
drive.call:0 ! Call ["r","wait",{"n":"n"}]
drive:1 - Return "r"
"#;

#[test]
fn shapes_driven() {
    let mut base: Program = SHAPES.parse().unwrap();
    base.config.installed = vec![(7, "HP".into(), json!(5)), (9, "HP".into(), json!(6))];
    let program = with_regions(&base, SHAPES_DRIVERS);
    for (region, expected) in [
        ("main", vec![done(json!(1))]),
        ("noop", vec![done(json!({}))]),
        ("rows", vec![done(json!(11))]),
        ("save", vec![Ok(Status::Suspended), done(json!({}))]),
        ("todo", vec![fault(Fault::Todo, 0, 0, "todo:0")]),
        (
            "drive",
            vec![Ok(Status::Suspended), Ok(Status::Suspended), done(json!(1))],
        ),
    ] {
        let program = entry(&program, region);
        let frames = matches_run(region, &program);
        assert_eq!(outcomes(&frames), expected, "{region}");
        sweep(region, &program, &[0, 1, 2, 3, 5], &[0, 2]);
    }
}

/// 负载里由 `Start` 排出去的工人任务：挂起一次，恢复后读写资源、调用。
#[test]
fn load_worker_driven() {
    let tasks = programs()
        .into_iter()
        .find(|(name, _)| name == "loads/tasks")
        .unwrap()
        .1;
    let program = entry(
        &with_regions(
            &tasks,
            r#"
region drive {"signature":{"params":[],"result":"i32"},"slots":{"l":{"Value":"bool"},"r":{"Value":"i32"},"v":{"Value":"i32"},"z":{"Value":"i32"}},"owner":null,"lower":null}
drive:0 - Int ["v",5]
drive:1 - Int ["z",0]
drive:2 - Less ["l","z","v"]
drive.call:0 ! Call ["r","worker",{"last":"l","value":"v"}]
drive:3 - Return "r"
"#,
        ),
        "drive",
    );
    let frames = matches_run("worker", &program);
    assert_eq!(outcomes(&frames)[0], Ok(Status::Suspended));
    assert_eq!(frames.len(), 2);
    sweep("worker", &program, &[0, 1, 2, 3, 4, 10], &[0, 1]);
}

// —— 陷阱：优化形本身错了 ——

/// 用手写的优化形函数体替换构形结果，函数头取自执行形程序。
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

fn traps(program: &Program, module: &Module) -> String {
    let mut differ = Differ::new(program, module).unwrap();
    let err = differ.run().expect_err("应当陷入");
    assert!(err.contains("陷入"), "{err}");
    err
}

#[test]
fn wrong_assume_traps() {
    let program = entry(&faults(), "overflow");
    let mut module = build::module(&program).unwrap();
    for block in &mut module.functions.get_mut("overflow").unwrap().blocks {
        for inst in &mut block.body {
            if let Op::Check(kind, test) = inst.op {
                inst.op = Op::Assume(kind, test, Evidence::Range);
            }
        }
    }
    assert!(traps(&program, &module).contains("overflow:2"));
}

#[test]
fn deleted_divide_check_traps() {
    let program = entry(&faults(), "divide");
    let mut module = build::module(&program).unwrap();
    for block in &mut module.functions.get_mut("divide").unwrap().blocks {
        block
            .body
            .retain(|inst| !matches!(inst.op, Op::Check(Fault::DivideZero, _)));
    }
    assert!(traps(&program, &module).contains("除数为零"));
}

#[test]
fn pure_division_traps() {
    let program = entry(&faults(), "wrap");
    for (body, reason) in [
        (
            "b0():\n  v0: i16.wrap = Const -32768\n  v1: i16.wrap = Const -1\n  v2: i16.wrap = Arith [\"Div\",\"Wrap\",\"v0\",\"v1\"]\n  Ret [\"v2\"]",
            "MIN/-1",
        ),
        (
            "b0():\n  v0: i16.wrap = Const -32768\n  v1: i16.wrap = Const -1\n  v2: i16.wrap = Arith [\"Rem\",\"Wrap\",\"v0\",\"v1\"]\n  Ret [\"v2\"]",
            "MIN/-1",
        ),
        (
            "b0():\n  v0: i16.wrap = Const 5\n  v1: i16.wrap = Const 0\n  v2: i16.wrap = Arith [\"Div\",\"Wrap\",\"v0\",\"v1\"]\n  Ret [\"v2\"]",
            "除数为零",
        ),
    ] {
        let module = handwritten(&program, &[("wrap", body)]);
        assert!(traps(&program, &module).contains(reason));
    }
}

#[test]
fn using_an_overflowed_value_traps() {
    let program = entry(&faults(), "overflow");
    let body = "b0():\n  v0: i32 = Const 2147483647\n  v1: i32 = Const 1\n  v2: i32, v3: bool = OvArith [\"Add\",\"v0\",\"v1\"]\n  Ret [\"v2\"]";
    let module = handwritten(&program, &[("overflow", body)]);
    assert!(traps(&program, &module).contains("没有意义"));
}

#[test]
fn unmarked_suspending_call_traps() {
    let (_, program) = programs()
        .into_iter()
        .find(|(name, _)| name == "exec/default")
        .unwrap();
    let mut module = build::module(&program).unwrap();
    for block in &mut module.functions.get_mut("main").unwrap().blocks {
        if let Term::Call { state, .. } = &mut block.end.term {
            *state = None;
        }
    }
    assert!(traps(&program, &module).contains("不会挂起"));
}

#[test]
fn wrong_result_is_reported() {
    let program = entry(&faults(), "remainder");
    let body = "b0():\n  v0: i32 = Const 1\n  Ret [\"v0\"]";
    let module = handwritten(&program, &[("remainder", body)]);
    let mut differ = Differ::new(&program, &module).unwrap();
    let err = differ.run().expect_err("结果不同");
    assert!(err.contains("段的结果"), "{err}");
}

// —— 单射表 ——

#[test]
fn pairing_is_injective() {
    let mut pairing = Pairing::default();
    pairing.witness(5, 7).unwrap();
    pairing.witness(5, 7).unwrap();
    assert!(pairing.witness(5, 8).is_err(), "同一个参考号配两个被测号");
    assert!(pairing.witness(6, 7).is_err(), "两个参考号配同一个被测号");
    pairing.activation(1, 3).unwrap();
    assert!(pairing.activation(1, 4).is_err());
    assert!(pairing.activation(2, 3).is_err());
    // 见证号和激活号是两张表。
    pairing.activation(5, 9).unwrap();
}

/// 被测一侧多建过一个局部再撤掉，之后的见证号和激活号都错开了；按一一对应比较仍然相等，
/// 值不同或对应关系冲突时不等。
#[test]
fn renumbered_worlds_pair() {
    let program: Program = r#"{"session":"pair","entry":"main","layouts":{"bool":"Bool","i32":"I32"},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":1}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",0]
main:1 - Return "n"
"#
    .parse()
    .unwrap();
    let config = &program.config;
    let mut reference = World::new(config);
    let mut tested = World::new(config);
    tested.local(9, "i32", &json!(0), config);
    tested.leave(9);
    let a = reference.local(1, "i32", &json!(5), config);
    let b = tested.local(3, "i32", &json!(5), config);
    assert_ne!(a.root, b.root);
    let segment = |activation, place| Segment {
        activation,
        region: "main".into(),
        point: Site {
            node: "main".into(),
            ordinal: 1,
        },
        result: None,
        layer: false,
        window: BTreeMap::new(),
        slots: BTreeMap::from([("p".into(), faux_exec::reference::Operand::Place(place))]),
        owner: None,
    };
    let mut pairing = Pairing::default();
    pairing
        .task(&[segment(1, a.clone())], &[segment(3, b.clone())])
        .unwrap();
    pairing.world(&reference, &tested).unwrap();

    let mut changed = tested.clone();
    changed.write(&b, "i32", &json!(6), config).unwrap();
    assert!(Pairing::default().world(&reference, &changed).is_err());

    // 激活 1 已经配了 3，再拿它配别的激活不行。
    let c = tested.local(4, "i32", &json!(5), config);
    assert!(pairing.task(&[segment(1, a)], &[segment(4, c)]).is_err());
}

/// 同一帧里两次捕获快照应给不同句柄（`Stepper` 跨步保留本帧快照表），跨帧后新帧的表从 0 重计。
#[test]
fn snapshots_share_a_per_frame_table() {
    let program: Program = r#"{"session":"snap_frame","entry":"main","layouts":{"Snap":"Snapshot","bool":"Bool","i32":"I32"},"resources":{"n":["i32",1]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"Snap"},"b":{"Value":"Snap"},"c":{"Value":"Snap"},"eq_ab":{"Value":"bool"},"eq_ac":{"Value":"bool"},"eq_bc":{"Value":"bool"},"out":{"Value":"i32"},"p":{"Inout":"i32"},"two":{"Value":"i32"}},"owner":null,"lower":null}
m:0 ! Snapshot "a"
m:1 - Resource ["p","n"]
m:2 - Int ["two",2]
m:3 ! Write ["p","two"]
m:4 ! Snapshot "b"
m:5 - Equal ["eq_ab","a","b",false]
m:6 - Branch ["eq_ab","bad:0","pause:0"]
pause:0 - Yield
resume:0 ! Snapshot "c"
resume:1 - Equal ["eq_ac","a","c",false]
resume:2 - Branch ["eq_ac","check_bc:0","bad:0"]
check_bc:0 - Equal ["eq_bc","b","c",false]
check_bc:1 - Branch ["eq_bc","bad:0","ok:0"]
ok:0 - Int ["out",1]
ok:1 - Return "out"
bad:0 - Int ["out",0]
bad:1 - Return "out"
"#
    .parse()
    .unwrap();
    let frames = matches_run("snap_frame", &program);
    assert_eq!(outcomes(&frames), vec![Ok(Status::Suspended), done(json!(1))]);
}
