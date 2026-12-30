mod common;

use common::*;
use faux_exec::{
    ir::{Program, Site},
    model::{Fault, World},
    reference::{Event, ExecutionFault, FrameMeter, Operand, Segment, Status, Task},
};
use faux_mid::{
    build,
    eval::{Differ, Frame, Machine, Pairing, Session, SessionDiffer},
    ir::*,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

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
    let module = shape(name, program);
    run_differ(name, program, &module, budget, fuel)
}

fn shape(name: &str, program: &Program) -> Module {
    let module = build::module(program).unwrap_or_else(|err| panic!("{name}：{err}"));
    if let Err(errors) = faux_mid::verify::verify(&module) {
        panic!("{name}：构形未通过校验：{errors:#?}");
    }
    module
}

fn run_differ(
    name: &str,
    program: &Program,
    module: &Module,
    budget: u64,
    fuel: u64,
) -> Vec<Frame> {
    let mut differ = Differ::new(program, module).unwrap();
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
    let module = shape(name, program);
    let mut exhausted = vec![];
    for &budget in budgets {
        for &fuel in fuels {
            for frame in run_differ(name, program, &module, budget, fuel) {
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

/// 每个用例只列出相关的访问。共用布局包含嵌套数组、整数表和注册表。
fn world_case(steps: &str) -> Program {
    let head = r#"
{"session":"world","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"u64":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"Check"}}},"Items":{"Array":"i32"},"Matrix":{"Array":"Items"},"Table":{"Map":"i32"},"Colors":{"RegistryId":["red","blue"]},"Palette":{"RegistryMap":["Colors","i32"]},"Record":{"Record":{"table":"Table"}},"Choice":{"Sum":{"left":"i32","right":"i32"}},"opt":{"Sum":{"none":"unit","some":"i32"}},"opt_items":{"Sum":{"none":"unit","some":"Items"}}},"resources":{"items":["Items",[4,1]],"matrix":["Matrix",[[6]]],"table":["Table",{"1":3}],"palette":["Palette",{"red":8}],"choice":["Choice",{"left":5}]},"components":{"Bag":"Record","Score":"i32"},"installed":[[1,"Bag",{"table":{"1":7}}],[1,"Score",2]],"before_resume":null,"budget":32,"fuel":32}
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"Items"},"cell":{"Inout":"i32"},"choice":{"Inout":"Choice"},"component":{"Inout":"Record"},"entity":{"Value":"entity"},"found":{"Value":"opt"},"found_items":{"Value":"opt_items"},"keep":{"Value":"opt"},"key":{"Value":"i32"},"len":{"Value":"i32"},"matrix":{"Inout":"Matrix"},"matrix_value":{"Value":"Matrix"},"maybe":{"Maybe":"i32"},"n":{"Value":"i32"},"palette":{"Inout":"Palette"},"present":{"Value":"bool"},"registry":{"Value":"Colors"},"second":{"ReadOnly":"i32"},"table":{"Inout":"Table"},"unit":{"Value":"unit"},"wide":{"Value":"u64"},"zero":{"Value":"i32"}},"owner":"world","lower":null}
begin:0 - Int ["n",9]
begin:1 - Int ["zero",0]
begin:2 - Int ["key",1]
"#;
    format!("{head}{steps}\nend:0 - Return \"n\"")
        .parse()
        .unwrap()
}

const NESTED_STALE: &str = r#"
base:0 - Resource ["matrix","matrix"]
base:1 ! Index ["array","matrix","zero"]
base:2 ! Read ["matrix_value","matrix"]
base:3 ! Write ["matrix","matrix_value"]
"#;
const TABLE_STALE: &str = r#"
base:0 ! Component ["component",1,"Bag"]
base:1 ! Field ["table","component","table"]
base:2 ! Detach [1,"Bag"]
"#;
const CELL_STALE: &str = r#"
base:0 - Resource ["array","items"]
base:1 ! Index ["cell","array","zero"]
base:2 ! Sort "array"
"#;

#[test]
fn world_checks_report_the_reference_fault() {
    for (prefix, attempt, kind) in [
        (
            NESTED_STALE,
            r#"Index ["cell","array","key"]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Insert ["array","zero","n"]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Erase ["array","zero"]"#,
            Fault::InvalidLocation,
        ),
        (NESTED_STALE, r#"Sort "array""#, Fault::InvalidLocation),
        (NESTED_STALE, r#"Clear "array""#, Fault::InvalidLocation),
        (
            NESTED_STALE,
            r#"Builtin ["unit","ArrayPush",["array","n"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Builtin ["found","ArrayPop",["array"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Builtin ["unit","ArrayClear",["array"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Builtin ["found","ArrayFirst",["array"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Builtin ["present","ArrayContains",["array","n"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            NESTED_STALE,
            r#"Builtin ["len","ArrayLength",["array"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            TABLE_STALE,
            r#"Key ["cell","table","zero"]"#,
            Fault::InvalidLocation,
        ),
        (
            TABLE_STALE,
            r#"Field ["table","component","table"]"#,
            Fault::InvalidLocation,
        ),
        (
            TABLE_STALE,
            r#"Put ["table","key","n"]"#,
            Fault::InvalidLocation,
        ),
        (
            TABLE_STALE,
            r#"Remove ["table","key"]"#,
            Fault::InvalidLocation,
        ),
        (
            TABLE_STALE,
            r#"Builtin ["found","MapRemove",["table","key"],false]"#,
            Fault::InvalidLocation,
        ),
        (
            TABLE_STALE,
            r#"Builtin ["len","MapLength",["table"],false]"#,
            Fault::InvalidLocation,
        ),
        (CELL_STALE, r#"Read ["n","cell"]"#, Fault::InvalidLocation),
        (CELL_STALE, r#"Write ["cell","n"]"#, Fault::InvalidLocation),
        (
            r#"base:0 - Resource ["choice","choice"]"#,
            r#"Case ["cell","choice","right"]"#,
            Fault::InvalidLocation,
        ),
        (
            r#"base:0 - Resource ["array","items"]"#,
            r#"Index ["cell","array","n"]"#,
            Fault::OutOfBounds,
        ),
        (
            r#"base:0 - Resource ["array","items"]"#,
            r#"Insert ["array","n","key"]"#,
            Fault::InvalidLocation,
        ),
        (
            "base:0 - Resource [\"array\",\"items\"]\nbase:1 - Int [\"key\",-1]",
            r#"Erase ["array","key"]"#,
            Fault::InvalidLocation,
        ),
        (
            "base:0 - Resource [\"array\",\"items\"]\nbase:1 - Int [\"key\",2]",
            r#"Erase ["array","key"]"#,
            Fault::InvalidLocation,
        ),
        (
            r#"base:0 - Resource ["table","table"]"#,
            r#"Key ["cell","table","zero"]"#,
            Fault::MissingKey,
        ),
        (
            "base:0 - Resource [\"palette\",\"palette\"]\nbase:1 - Const [\"registry\",\"blue\"]",
            r#"Key ["cell","palette","registry"]"#,
            Fault::MissingKey,
        ),
        (
            "",
            r#"Component ["component",2,"Bag"]"#,
            Fault::InvalidLocation,
        ),
        (
            r#"base:0 - Const ["entity",2]"#,
            r#"EntityComponent ["cell","entity","Score",true]"#,
            Fault::InvalidLocation,
        ),
        (
            r#"base:0 - Const ["entity",2]"#,
            r#"Attach ["entity","Score","n"]"#,
            Fault::InvalidLocation,
        ),
        (
            r#"base:0 - Const ["entity",2]"#,
            r#"DetachEntity ["entity","Score"]"#,
            Fault::InvalidLocation,
        ),
        ("", r#"Install [1,"Score","n"]"#, Fault::AlreadyInstalled),
        ("", r#"Detach [2,"Score"]"#, Fault::InvalidLocation),
    ] {
        let program = world_case(&format!("{prefix}\nattempt:17 ! {attempt}"));
        let module = shape(attempt, &program);
        assert!(
            module.functions["main"]
                .blocks
                .iter()
                .flat_map(|block| &block.body)
                .all(|inst| !matches!(inst.op, Op::RawOp { .. })),
            "{attempt}"
        );
        let frames = run_differ(attempt, &program, &module, 32, 32);
        assert_eq!(
            outcomes(&frames),
            [fault(kind, 0, 0, "attempt:17")],
            "{attempt}"
        );
    }
}

#[test]
fn world_checks_keep_fault_and_charge_order() {
    let program = world_case(&format!(
        "{NESTED_STALE}\nlarge:0 - Const [\"wide\",18446744073709551615]\nattempt:17 ! Index [\"cell\",\"array\",\"wide\"]"
    ));
    assert_eq!(
        outcomes(&matches_run("下标先验范围", &program)),
        [fault(Fault::OutOfBounds, 0, 0, "attempt:17")]
    );

    let program = world_case(&format!(
        "{NESTED_STALE}\nattempt:17 ! Builtin [\"found\",\"ArrayPop\",[\"array\"],true]"
    ));
    for (budget, fuel, kind, site) in [
        (0, 0, Fault::Abandoned, "attempt:18"),
        (1, 0, Fault::FuelExhausted, "attempt:18"),
        (1, 1, Fault::InvalidLocation, "attempt:19"),
    ] {
        assert_eq!(
            outcomes(&differ("弹出先计费", &program, budget, fuel)),
            [fault(kind, 0, 0, site)]
        );
    }

    let mut program = world_case(r#"attempt:17 ! Spawn "entity""#);
    program.config.installed[0].0 = u64::MAX;
    for (budget, fuel, kind, site) in [
        (0, 0, Fault::Abandoned, "attempt:17"),
        (1, 0, Fault::FuelExhausted, "attempt:17"),
        (1, 1, Fault::Overflow, "attempt:18"),
    ] {
        assert_eq!(
            outcomes(&differ("生成先计费", &program, budget, fuel)),
            [fault(kind, 0, 0, site)]
        );
    }
}

#[test]
fn probes_and_edits_preserve_values_and_witnesses() {
    let program = world_case(
        r#"
array:0 - Resource ["array","items"]
array:1 ! Index ["cell","array","zero"]
push:0 ! Builtin ["unit","ArrayPush",["array","n"],true]
array:3 ! Read ["len","cell"]
array:4 ! Builtin ["len","ArrayLength",["array"],false]
array:5 ! Insert ["array","len","key"]
array:6 ! Erase ["array","key"]
array:7 ! Builtin ["present","ArrayContains",["array","n"],false]
array:8 ! Builtin ["keep","ArrayFirst",["array"],false]
array:9 ! Builtin ["found","ArrayPop",["array"],false]
array:10 ! Builtin ["unit","ArrayClear",["array"],false]
array:11 - TryRead ["maybe","cell"]
array:12 - Const ["wide",18446744073709551615]
array:13 - ProbeIndex ["found","array","wide"]
first_pause:0 - Yield
map:0 - Resource ["palette","palette"]
map:1 - Const ["registry","red"]
map:2 ! Key ["cell","palette","registry"]
map:3 - Int ["n",-7]
map:4 ! Put ["palette","registry","n"]
map:5 - BorrowRead ["second","cell"]
map:6 ! Read ["n","second"]
map:7 - TryRead ["maybe","second"]
map:8 - ProbeIndex ["keep","palette","registry"]
map:9 ! Builtin ["found","MapRemove",["palette","registry"],false]
map:10 ! Builtin ["len","MapLength",["palette"],false]
map:11 - Resource ["matrix","matrix"]
map:12 - ProbeIndex ["found_items","matrix","zero"]
map:13 - Yield
local:0 - Local ["cell","n"]
local:1 ! TakeLocal ["n","cell"]
local:2 - ReadOnlyLocal ["second","n"]
local:3 ! Read ["n","second"]
case:0 - Resource ["choice","choice"]
case:1 ! Case ["cell","choice","left"]
case:2 ! Write ["cell","n"]
entity:0 - Const ["entity",2]
entity:1 ! Install [2,"Score","n"]
entity:2 - ProbeComponent ["keep","entity","Score"]
entity:3 ! EntityComponent ["cell","entity","Score",true]
entity:4 ! Detach [2,"Score"]
entity:5 - ProbeComponent ["found","entity","Score"]
entity:6 - Yield
entity:7 - Destroy "entity"
"#,
    );
    let module = shape("探测和编辑", &program);
    let mut differ = Differ::new(&program, &module).unwrap();
    for expected in [
        vec![
            ("maybe", Value::Null),
            ("found", json!({"none":{}})),
            ("keep", json!({"some":4})),
            ("present", json!(true)),
        ],
        vec![
            ("maybe", json!({"some":-7})),
            ("found", json!({"some":-7})),
            ("keep", json!({"some":-7})),
            ("found_items", json!({"some":[6]})),
            ("len", json!(0)),
        ],
        vec![("keep", json!({"some":-7})), ("found", json!({"none":{}}))],
    ] {
        assert_eq!(
            differ.advance(32, 32).unwrap().outcome,
            Ok(Status::Suspended)
        );
        let slots = &differ.reference.task.segments[0].slots;
        for (slot, value) in expected {
            assert_eq!(slots[slot], Operand::Data(value), "{slot}");
        }
    }
    assert_eq!(differ.advance(32, 32).unwrap().outcome, done(json!(-7)));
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

#[test]
fn suspended_frame_restores_across_exec_and_eval() {
    let program = programs()
        .into_iter()
        .find(|(name, _)| name == "exec/default")
        .unwrap()
        .1;
    let module = shape("default", &program);
    let machine = Machine::new(&module, &program);
    let mut differ = Differ::new(&program, &module).unwrap();
    assert_eq!(
        differ.advance(64, 64).unwrap().outcome,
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
    let mut reference_meter = FrameMeter {
        budget: 64,
        fuel: 64,
    };
    let mut restored_meter = FrameMeter {
        budget: 64,
        fuel: 64,
    };
    let reference = differ
        .reference
        .advance_metered(&program, &mut vec![], &mut reference_meter, 0)
        .unwrap();
    let restored = exec_restored
        .advance_metered(&program, &mut vec![], &mut restored_meter, 0)
        .unwrap();
    assert_eq!(reference, restored);
    assert_eq!(
        (reference_meter.budget, reference_meter.fuel),
        (restored_meter.budget, restored_meter.fuel)
    );
    assert_eq!(differ.reference.world, exec_restored.world);
    Pairing::default()
        .task(
            &differ.reference.task.segments,
            &exec_restored.task.segments,
        )
        .unwrap();

    let mut eval_restored = machine
        .restore(&exec_task, differ.reference.frame, differ.reference.serial)
        .unwrap();
    eval_restored.world = differ.tested.world.clone();
    let mut tested_meter = FrameMeter {
        budget: 64,
        fuel: 64,
    };
    let mut eval_meter = FrameMeter {
        budget: 64,
        fuel: 64,
    };
    let tested = differ
        .tested
        .advance_metered(&machine, &mut tested_meter, 0)
        .unwrap();
    let restored = eval_restored
        .advance_metered(&machine, &mut eval_meter, 0)
        .unwrap();
    assert_eq!(tested, restored);
    assert_eq!(
        (tested_meter.budget, tested_meter.fuel),
        (eval_meter.budget, eval_meter.fuel)
    );
    Pairing::default()
        .world(&differ.tested.world, &eval_restored.world)
        .unwrap();
}

fn assert_same_sessions(reference: &faux_exec::reference::Session, tested: &Session) {
    assert_eq!(reference.events, tested.events);
    assert_eq!(reference.output, tested.output);
    assert_eq!(reference.log, tested.log);
    assert_eq!(reference.overlay, tested.overlay);
    assert_eq!(reference.host_requests, tested.host_requests);
    assert_eq!(reference.saves, tested.saves);
    assert_eq!(reference.timers(), tested.timers());
    let reference_tasks = reference.tasks();
    let tested_tasks = tested.tasks().unwrap();
    assert_eq!(reference_tasks.len(), tested_tasks.len());
    let mut pairing = Pairing::default();
    for (reference, tested) in reference_tasks.iter().zip(&tested_tasks) {
        pairing.task(&reference.segments, &tested.segments).unwrap();
    }
    pairing.world(&reference.world, &tested.world).unwrap();
}

#[test]
fn suspended_task_queue_restores_across_exec_and_eval() {
    let program = programs()
        .into_iter()
        .find(|(name, _)| name == "loads/tasks")
        .unwrap()
        .1;
    let module = shape("tasks", &program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    let meter = || FrameMeter {
        budget: 100000,
        fuel: 100000,
    };
    differ
        .step(&["tick".into()], vec![], meter())
        .unwrap()
        .unwrap();
    assert_eq!(differ.reference.tasks().len(), 64);
    assert_eq!(differ.tested.tasks().unwrap().len(), 64);

    let mut tested_source = differ.tested.clone();
    let eval_tasks = tested_source
        .save_suspended(|task| Ok(task.clone()))
        .unwrap();
    let mut reference_source = differ.reference.clone();
    let exec_tasks = reference_source
        .save_suspended(|task| Ok(task.clone()))
        .unwrap();

    let mut exec_restored = differ.reference.clone();
    exec_restored
        .save_suspended(|task| Ok(task.clone()))
        .unwrap();
    exec_restored.restore_suspended(eval_tasks).unwrap();
    let mut eval_restored = differ.tested.clone();
    eval_restored
        .save_suspended(|task| Ok(task.clone()))
        .unwrap();
    eval_restored.restore_suspended(exec_tasks).unwrap();

    let reference = differ
        .reference
        .step(&["tick".into()], vec![], meter())
        .unwrap();
    let exec = exec_restored
        .step(&["tick".into()], vec![], meter())
        .unwrap();
    assert_eq!(reference, exec);
    assert_eq!(differ.reference.world, exec_restored.world);
    assert_eq!(differ.reference.events, exec_restored.events);
    assert_eq!(differ.reference.output, exec_restored.output);
    assert_eq!(differ.reference.log, exec_restored.log);
    assert_eq!(differ.reference.overlay, exec_restored.overlay);
    assert_eq!(differ.reference.host_requests, exec_restored.host_requests);
    assert_eq!(differ.reference.saves, exec_restored.saves);
    assert_eq!(differ.reference.timers(), exec_restored.timers());
    assert_eq!(differ.reference.tasks(), exec_restored.tasks());

    let tested = differ
        .tested
        .step(&["tick".into()], vec![], meter())
        .unwrap();
    let eval = eval_restored
        .step(&["tick".into()], vec![], meter())
        .unwrap();
    assert_eq!(tested, eval);
    assert_same_sessions(&differ.reference, &differ.tested);
    assert_same_sessions(&differ.reference, &eval_restored);
}

#[test]
fn restoring_tasks_advances_the_activation_serial() {
    let program = programs()
        .into_iter()
        .find(|(name, _)| name == "exec/default")
        .unwrap()
        .1;
    let program = with_regions(
        &program,
        r#"
region launch {"signature":{"params":[],"result":"i32"},"slots":{"x":{"Value":"i32"},"y":{"Value":"i32"}},"owner":null,"lower":null}
launch.x:0 - Int ["x",4]
launch.y:0 - Int ["y",2]
launch.start:0 ! Start ["body",{"x":"x","y":"y"}]
launch.out:0 - Return "x"
"#,
    );
    let module = shape("default", &program);
    let machine = Machine::new(&module, &program);
    let mut differ = Differ::new(&program, &module).unwrap();
    assert_eq!(
        differ.advance(64, 64).unwrap().outcome,
        Ok(Status::Suspended)
    );
    let exec_task = differ.reference.task.clone();
    let eval_task = Task {
        session: program.config.session.clone(),
        schema: "exec.1".into(),
        segments: differ.tested.segments(&machine).unwrap(),
    };
    let highest = eval_task
        .segments
        .iter()
        .map(|segment| segment.activation)
        .max()
        .unwrap();
    assert_eq!(machine.restore(&eval_task, 0, 0).unwrap().serial, highest);

    let mut reference = faux_exec::reference::Session::new(&program).unwrap();
    reference.restore_suspended(vec![exec_task]).unwrap();
    let mut tested = Session::new(&module, &program).unwrap();
    tested.restore_suspended(vec![eval_task]).unwrap();
    let meter = || FrameMeter {
        budget: 64,
        fuel: 64,
    };
    let expected = reference.step(&["launch".into()], vec![], meter()).unwrap();
    let actual = tested.step(&["launch".into()], vec![], meter()).unwrap();
    assert_eq!(expected.unwrap(), actual.unwrap());
    let tasks = tested.tasks().unwrap();
    assert_eq!(tasks.len(), 2);
    let activations = tasks
        .iter()
        .flat_map(|task| &task.segments)
        .filter(|segment| !segment.layer)
        .map(|segment| segment.activation)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        activations.len(),
        tasks
            .iter()
            .flat_map(|task| &task.segments)
            .filter(|segment| !segment.layer)
            .count()
    );
    assert_same_sessions(&reference, &tested);
}

#[test]
fn restore_rejects_incomplete_frame_state() {
    let program = programs()
        .into_iter()
        .find(|(name, _)| name == "exec/default")
        .unwrap()
        .1;
    let module = shape("default", &program);
    let machine = Machine::new(&module, &program);
    let mut differ = Differ::new(&program, &module).unwrap();
    assert_eq!(
        differ.advance(64, 64).unwrap().outcome,
        Ok(Status::Suspended)
    );
    for missing in ["slot", "window"] {
        let mut task = differ.reference.task.clone();
        let segment = task.segments.last_mut().unwrap();
        if missing == "slot" {
            segment.slots.remove("x");
        } else {
            segment.window.remove("y");
        }
        assert!(
            machine
                .restore(&task, differ.reference.frame, differ.reference.serial)
                .is_err(),
            "缺少{missing}仍被接受"
        );
    }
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
    let source = r#"{"session":"snap_frame","entry":"main","layouts":{"Snap":"Snapshot","Ticket":"SaveTicket","bool":"Bool","i32":"I32","text":"Text","unit":{"Record":{}}},"resources":{"n":["i32",1]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Value":"Snap"},"b":{"Value":"Snap"},"c":{"Value":"Snap"},"eq_ab":{"Value":"bool"},"eq_ac":{"Value":"bool"},"eq_bc":{"Value":"bool"},"name":{"Value":"text"},"out":{"Value":"i32"},"p":{"Inout":"i32"},"ticket":{"Value":"Ticket"},"two":{"Value":"i32"},"u":{"Value":"unit"}},"owner":"main","lower":null}
m:0 ! Snapshot "a"
m:1 - Resource ["p","n"]
m:2 - Int ["two",2]
m:3 ! Write ["p","two"]
timer:0 ! Schedule ["later",{"value":"two"},"two"]
m:4 ! Snapshot "b"
save:0 - Const ["name","slot"]
save:1 ! Builtin ["ticket","IssueTicket",["name"],false]
save:2 ! Builtin ["u","WriteSave",["ticket","name","b"],false]
m:5 - Equal ["eq_ab","a","b",false]
m:6 - Branch ["eq_ab","bad:0","pause:0"]
pause:0 - Yield
fresh:0 ! Snapshot "a"
fresh:1 ! Snapshot "b"
resume:0 - Copy ["c","a"]
again:0 ! Builtin ["ticket","IssueTicket",["name"],false]
again:1 ! Builtin ["u","WriteSave",["ticket","name","c"],false]
resume:1 - Equal ["eq_ac","a","c",false]
resume:2 - Branch ["eq_ac","check_bc:0","bad:0"]
check_bc:0 - Equal ["eq_bc","b","c",false]
check_bc:1 - Branch ["eq_bc","bad:0","ok:0"]
ok:0 - Int ["out",1]
ok:1 - Return "out"
bad:0 - Int ["out",0]
bad:1 - Return "out"
region later {"signature":{"params":[["value",{"Value":"i32"}]],"result":"i32"},"slots":{},"owner":null,"lower":null}
later:0 - Return "value"
"#;
    // 原用例恢复后直接比较旧 a、b 和新 c，误把两张表的相同下标当作相同快照。
    // 先确认构形拒绝旧用法，再用新一段的两个快照和其中一份的副本做差分。
    let stale: Program = source
        .replace(
            "fresh:0 ! Snapshot \"a\"\nfresh:1 ! Snapshot \"b\"\nresume:0 - Copy [\"c\",\"a\"]",
            "resume:0 ! Snapshot \"c\"",
        )
        .parse()
        .unwrap();
    let error = build::module(&stale).err().expect("构形不应接受过期快照");
    assert!(error.contains("pause:0") && error.contains("世界快照"), "{error}");

    let program: Program = source.parse().unwrap();
    let frames = matches_run("snap_frame", &program);
    assert_eq!(
        outcomes(&frames),
        vec![Ok(Status::Suspended), done(json!(1))]
    );

    // 两帧的下标都从 0 开始。帧一的第二次捕获与帧二的第一次捕获均可写出。
    let mut state = program.start().unwrap();
    for (first, saved) in [(1, 1), (2, 0)] {
        let mut meter = FrameMeter { budget: 64, fuel: 64 };
        let (_, effects) = state
            .advance_observed(&program, &mut Vec::new(), &mut meter, 0)
            .unwrap()
            .unwrap();
        assert_eq!(effects.snapshots.len(), 2);
        assert_eq!(effects.snapshots.get(0).unwrap().world.resources["n"], first);
        assert_eq!(effects.outbox.saves.len(), 1);
        assert_eq!(effects.outbox.saves[0].snapshot.as_ref(), effects.snapshots.get(saved));
    }

    let module = shape("定时溢出", &program);
    let mut differ = Differ::new(&program, &module).unwrap();
    differ.reference.frame = u64::MAX - 1;
    differ.tested.frame = u64::MAX - 1;
    assert_eq!(
        differ.advance(64, 64).unwrap().outcome,
        fault(Fault::Overflow, u64::MAX - 1, 0, "timer:0")
    );
}

#[test]
fn session_differ_matches_timers_snapshots_saves_events_inputs_views_and_rollback() {
    let text = r#"{"session":"sess_diff","entry":"root","layouts":{"i32":"I32","u32":{"Number":{"Integer":{"bits":32,"signed":false,"overflow":"Check"}}},"f64":{"Number":"F64"},"bool":"Bool","text":"Text","unit":{"Record":{}},"Snap":"Snapshot","Ticket":"SaveTicket","Msg":{"Record":{"val":"i32"}},"ArrMsg":{"Array":"Msg"},"Color":{"Record":{"0":"f64","1":"f64","2":"f64"}}},"resources":{"score":["i32",10],"hits":["i32",0],"slot_a":["text","slot_a"]},"components":{},"installed":[],"before_resume":null,"budget":128,"fuel":128}
region root {"signature":{"params":[],"result":"unit"},"slots":{"r":{"Inout":"i32"},"cur":{"Value":"i32"},"five":{"Value":"i32"},"four":{"Value":"i32"},"delay":{"Value":"i32"},"next":{"Value":"i32"},"ev":{"Value":"Msg"},"u":{"Value":"unit"}},"owner":null,"lower":null}
r:0 - Resource ["r","score"]
r:1 ! Read ["cur","r"]
r:2 - Int ["five",5]
r:3 ! Add ["next","cur","five"]
r:4 ! Write ["r","next"]
r:5 - PackRecord ["ev",{"val":"five"}]
r:6 - Emit ["Msg","ev"]
r:7 - Int ["four",4]
r:8 - Int ["delay",2]
r:9 ! Schedule ["on_timer",{"add":"four"},"delay"]
r:11 ! Start ["bg_worker",{"n":"five"}]
r:13 - PackRecord ["u",{}]
r:14 - Return "u"
region bg_worker {"signature":{"params":[["n",{"Value":"i32"}]],"result":"unit"},"slots":{"hr":{"Inout":"i32"},"hcur":{"Value":"i32"},"hnext":{"Value":"i32"},"msg":{"Value":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
bw:0 - Resource ["hr","hits"]
bw:1 ! Read ["hcur","hr"]
bw:2 ! Add ["hnext","hcur","n"]
bw:3 ! Write ["hr","hnext"]
bw:4 - Const ["msg","bg"]
bw:5 ! Builtin ["u","Print",["msg"],false]
bw:6 - PackRecord ["u",{}]
bw:7 - Return "u"
region sys_main {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Inout":"i32"},"hr":{"Inout":"i32"},"cur":{"Value":"i32"},"cur2":{"Value":"i32"},"hcur":{"Value":"i32"},"h1":{"Value":"i32"},"h2":{"Value":"i32"},"cmd":{"Value":"Msg"},"cmd_p":{"Inout":"Msg"},"cmd_f":{"Inout":"i32"},"delta":{"Value":"i32"},"cursor":{"InputCursor":"Msg"},"evs":{"Value":"ArrMsg"},"evs_p":{"Inout":"ArrMsg"},"ev":{"Value":"Msg"},"evlen":{"Value":"i32"},"ext":{"Value":"i32"},"snap":{"Value":"Snap"},"sr":{"Inout":"text"},"sname":{"Value":"text"},"ticket":{"Value":"Ticket"},"msg":{"Value":"text"},"u":{"Value":"unit"}},"owner":"sys_main","lower":null}
m:0 - Resource ["r","score"]
m:1 - OpenInputs ["cursor","Msg"]
in:0 - AdvanceInput ["cursor","cmd","after_in:0"]
in:1 - Local ["cmd_p","cmd"]
in:2 ! Field ["cmd_f","cmd_p","val"]
in:3 ! Read ["delta","cmd_f"]
in:4 ! Read ["cur","r"]
in:5 ! Add ["cur2","cur","delta"]
in:6 ! Write ["r","cur2"]
in:7 ! Back "in:0"
after_in:0 ! Read ["cur","r"]
after_in:1 ! ExternCall ["ext","host.math::bump",["cur"],false]
after_in:2 - Resource ["hr","hits"]
after_in:3 ! Read ["hcur","hr"]
after_in:4 ! Add ["h1","hcur","ext"]
after_in:5 - Events ["evs","Msg"]
after_in:6 - Local ["evs_p","evs"]
after_in:7 ! Builtin ["evlen","ArrayLength",["evs_p"],false]
after_in:8 ! Add ["h2","h1","evlen"]
after_in:9 ! Write ["hr","h2"]
after_in:10 - PackRecord ["ev",{"val":"cur"}]
after_in:11 - Emit ["Msg","ev"]
after_in:12 - Const ["msg","step"]
after_in:13 ! Builtin ["u","Print",["msg"],false]
after_in:14 ! Snapshot "snap"
after_in:15 - Resource ["sr","slot_a"]
after_in:16 ! Read ["sname","sr"]
after_in:17 ! Builtin ["ticket","IssueTicket",["sname"],false]
after_in:18 ! Builtin ["u","WriteSave",["ticket","sname","snap"],false]
after_in:19 - Yield
after_in:20 ! Read ["cur","r"]
after_in:21 - Return "cur"
region on_timer {"signature":{"params":[["add",{"Value":"i32"}]],"result":"unit"},"slots":{"r":{"Inout":"i32"},"cur":{"Value":"i32"},"next":{"Value":"i32"},"msg":{"Value":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
t:0 - Resource ["r","score"]
t:1 ! Read ["cur","r"]
t:2 ! Add ["next","cur","add"]
t:3 ! Write ["r","next"]
t:4 - Const ["msg","timer"]
t:5 ! Builtin ["u","Print",["msg"],false]
t:6 - PackRecord ["u",{}]
t:7 - Return "u"
region hud_view {"signature":{"params":[],"result":"unit"},"slots":{"r":{"Inout":"i32"},"cur":{"Value":"i32"},"idx":{"Value":"u32"},"half":{"Value":"f64"},"color":{"Value":"Color"},"layer":{"Value":"text"},"panel":{"Value":"text"},"panel_msg":{"Value":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
v:0 - Resource ["r","score"]
v:1 ! Read ["cur","r"]
v:2 - Const ["idx",0]
v:3 - Const ["half",0]
v:4 - PackRecord ["color",{"0":"half","1":"half","2":"half"}]
v:5 - Const ["layer","grid"]
v:6 ! Builtin ["u","FillCell",["layer","idx","color"],false]
v:7 - Const ["panel","hud"]
v:8 - Const ["panel_msg","ok"]
v:9 ! Builtin ["u","PanelText",["panel","panel_msg"],false]
v:10 ! ExternCall ["u","host.ui::sync",["cur"],true]
v:13 - PackRecord ["u",{}]
v:14 - Return "u""#;
    let program: Program = text.parse().unwrap();
    program.check().unwrap();
    let module = shape("sess_diff", &program);
    let mut differ = SessionDiffer::new(&program, &module).unwrap();
    differ.register_extern("host.math::bump", |args| {
        let v = args[0].as_i64().unwrap();
        Ok(json!(v % 2 + 1))
    });

    let meter = FrameMeter {
        budget: 128,
        fuel: 128,
    };
    differ.root("root", 0, false, meter).unwrap().unwrap();
    assert_eq!(differ.reference.tasks().len(), 1);

    let systems = vec!["sys_main".to_string()];
    let views = vec!["hud_view".to_string()];
    for frame in 0..4u64 {
        let inputs = if frame == 0 || frame == 2 {
            vec![Event {
                layout: "Msg".into(),
                value: json!({"val": 3}),
            }]
        } else {
            vec![]
        };
        let segs = differ
            .step(
                &systems,
                inputs,
                FrameMeter {
                    budget: 128,
                    fuel: 128,
                },
            )
            .unwrap()
            .unwrap();
        let view_res = differ
            .views(
                &views,
                segs,
                FrameMeter {
                    budget: 128,
                    fuel: 128,
                },
            )
            .unwrap();
        assert_eq!(view_res, vec![Ok(())]);
    }
    assert_eq!(
        differ
            .reference
            .world
            .read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource("score".into()),
                path: vec![],
            })
            .unwrap(),
        json!(25)
    );
    assert!(!differ.reference.saves.is_empty());
    assert!(
        differ.reference.saves[0]
            .snapshot
            .as_ref()
            .unwrap()
            .timers
            .len()
            == 1
    );
    assert!(differ.reference.output.iter().any(|line| line == "timer"));
    assert!(differ.reference.output.iter().any(|line| line == "step"));
    assert!(differ.reference.output.iter().any(|line| line == "bg"));
    assert!(!differ.reference.log.is_empty());
    assert!(!differ.reference.overlay.is_empty());
    assert!(!differ.reference.host_requests.is_empty());
    assert!(
        differ
            .reference
            .world
            .read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource("hits".into()),
                path: vec![],
            })
            .unwrap()
            .as_i64()
            .unwrap()
            > 0
    );

    // 燃料与预算耗尽时的会话级回滚一致性（step 在中途修改后再受阻回滚，view 同样）
    let err = differ
        .step(
            &systems,
            vec![
                Event {
                    layout: "Msg".into(),
                    value: json!({"val": 9}),
                },
                Event {
                    layout: "Msg".into(),
                    value: json!({"val": 11}),
                },
            ],
            FrameMeter {
                budget: 128,
                fuel: 1,
            },
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind, Fault::FuelExhausted);

    let view_errs = differ
        .views(
            &views,
            0,
            FrameMeter {
                budget: 0,
                fuel: 128,
            },
        )
        .unwrap();
    assert_eq!(view_errs[0].as_ref().unwrap_err().kind, Fault::Abandoned);
}

/// 读表版里没有任何字面量的值：整数全部改掉之后，由原程序构形、经各遍优化的模块仍与参考执行器一致。
#[test]
fn open_modules_do_not_depend_on_literal_values() {
    for (name, program) in programs() {
        let mut module = build::open_module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        module = faux_mid::inline::run(&module, faux_mid::inline::Options::open()).unwrap().module;
        module = faux_mid::promote::run(&module).unwrap().module;
        faux_mid::memory::eliminate(&mut module);
        faux_mid::checks::eliminate(&mut module);
        faux_mid::meter::localize(&mut module);
        faux_mid::verify::verify(&module).unwrap_or_else(|errors| panic!("{name}：{errors:#?}"));
        let printed = module.to_string();
        assert_eq!(printed.parse::<Module>().unwrap(), module, "{name}");
        for shift in [0, 1, -3] {
            let mut changed = program.clone();
            let mut literals = 0;
            for region in changed.regions.values_mut() {
                for step in &mut region.steps {
                    if let faux_exec::ir::Op::Int(_, value) = &mut step.op {
                        *value = value.wrapping_add(shift);
                        literals += 1;
                    }
                }
            }
            if shift != 0 && literals == 0 {
                continue;
            }
            run_differ(&format!("{name}，字面量加 {shift}"), &changed, &module, program.config.budget.min(2000), program.config.fuel.min(2000));
        }
    }
}
