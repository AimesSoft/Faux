//! 测试共用的样例：执行形样例、展开后的负载、两个手写程序。

#![allow(dead_code)]

use faux_exec::{
    abi::{Layout, Names, QueryAccess, Ty},
    ir::{Config, Op as ExecOp, Program, Region, Step},
    number::Number,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

macro_rules! programs {
    ($dir:literal: $($name:ident),* $(,)?) => {
        &[$((stringify!($name), include_str!(concat!($dir, stringify!($name), ".exec"))),)*]
    };
}
pub const SAMPLES: &[(&str, &str)] = programs!("../../../exec/samples/":
    add, array, default, fields, map, query, reinsert, whole,
);
pub const LOADS: &[(&str, &str)] = programs!("../../../vm/loads/":
    array, calls, fields, map, math, patch0, patch1, patch3, query, tasks,
);

/// 纯标量：各种溢出策略的整数、`fix`、浮点的算术与比较，相等，转换，常量，汇合；入口即循环头。
pub const SCALAR: &str = r#"
{"session":"scalar","entry":"main","layouts":{"Pair":{"Record":{"x":"i32","y":"i32"}},"bool":"Bool","f32":{"Number":"F32"},"f64":{"Number":"F64"},"fix":{"Number":"Fix"},"i16s":{"Number":{"Integer":{"bits":16,"signed":true,"overflow":"Saturate"}}},"i32":"I32","i64":"I64","opt":{"Sum":{"none":"unit","some":"i32"}},"u8w":{"Number":{"Integer":{"bits":8,"signed":false,"overflow":"Wrap"}}},"unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",0]
main:1 - Return "n"
region mix {"signature":{"params":[["a",{"Value":"u8w"}],["b",{"Value":"i16s"}],["c",{"Value":"fix"}],["d",{"Value":"f64"}],["n",{"Value":"i32"}]],"result":"i32"},"slots":{"differ":{"Value":"bool"},"f":{"Value":"f32"},"long":{"Value":"i64"},"lt":{"Value":"bool"},"o":{"Value":"opt"},"p":{"Value":"Pair"},"q":{"Value":"Pair"},"s":{"Value":"i16s"},"same":{"Value":"bool"},"wide":{"Value":"f64"}},"owner":null,"lower":null}
mix:0 ! Numeric ["a","Add","a","a"]
mix:1 ! Numeric ["a","Shl","a","n"]
mix:2 ! Numeric ["s","Div","b","b"]
mix:3 ! Numeric ["c","Mul","c","c"]
mix:4 ! Numeric ["c","Rem","c","c"]
mix:5 ! Numeric ["d","Add","d","d"]
mix:6 ! Numeric ["lt","Lt","d","d"]
mix:7 - Equal ["same","d","d",false]
mix:8 - Equal ["differ","n","n",true]
mix:9 - Equal ["differ","d","d",true]
mix:10 ! Convert ["wide","n"]
mix:11 ! Convert ["long","n"]
mix:12 ! Convert ["f","d"]
mix:13 ! Convert ["s","d"]
mix:14 ! Convert ["n","d"]
mix:15 - Const ["p",{"x":1,"y":2}]
mix:16 - Const ["o",{"some":3}]
mix:17 - Copy ["q","p"]
mix:18 - Mark
mix:19 - Branch ["lt","mix.yes:0","mix.no:0"]
mix.yes:0 ! Arithmetic32 ["n","Sub","n","n"]
mix.yes:1 - Jump "mix.end:0"
mix.no:0 ! Arithmetic32 ["n","Div","n","n"]
mix.end:0 - Return "n"
region count {"signature":{"params":[["n",{"Value":"i32"}],["p",{"Value":"Pair"}]],"result":"Pair"},"slots":{"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":"mod","lower":null}
count:0 - Int ["one",1]
count:1 - Less ["more","one","n"]
count:2 - Branch ["more","count.body:0","count.end:0"]
count.body:0 ! Charge {"node":"count.body","ordinal":0}
count.body:1 ! Arithmetic32 ["n","Sub","n","one"]
count.body:2 - Const ["p",{"x":7,"y":8}]
count.again:0 ! Back "count:0"
count.end:0 - Return "p"
"#;

/// 结构：存档票交出后离场、重叠门禁、进入下层的窗口、原样终结与挂起点落到汇合块、
/// 没有叶的调用结果、`Todo`。
pub const SHAPES: &str = r#"
{"session":"shapes","entry":"main","layouts":{"HP":"I32","Snap":"Snapshot","Ticket":"SaveTicket","bool":"Bool","i32":"I32","text":"Text","unit":{"Record":{}}},"resources":{"left":["i32",1],"right":["i32",2]},"components":{"HP":"i32"},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"c":{"Value":"bool"},"r":{"Inout":"i32"},"s":{"Inout":"i32"},"u":{"Value":"unit"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main.r:0 - Resource ["r","left"]
main.s:0 - Resource ["s","right"]
main.call:0 ! Call ["v","guard",{"a":"r","b":"s"}]
main.test:0 - Less ["c","v","v"]
main.test:1 - Branch ["c","main.skip:0","main.noop:0"]
main.noop:0 ! Call ["u","noop",{}]
main.skip:0 - Return "v"
region guard {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":"inner"}
guard.in:0 ! GuardInout [["a","b"],true]
guard.next:0 ! ChargeNext
guard.down:0 ! Next ["v",{}]
guard.out:0 - Return "v"
region inner {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"v":{"Value":"i32"}},"owner":null,"lower":null}
inner:0 ! Read ["v","a"]
inner:1 - Return "v"
region noop {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
noop:0 - Const ["u",{}]
noop:1 - Return "u"
region save {"signature":{"params":[],"result":"unit"},"slots":{"name":{"Value":"text"},"snap":{"Value":"Snap"},"ticket":{"Value":"Ticket"},"u":{"Value":"unit"}},"owner":null,"lower":null}
save:0 - Const ["name","slot"]
save:1 ! Builtin ["ticket","IssueTicket",["name"],false]
save:2 ! Snapshot "snap"
save:3 ! Builtin ["u","WriteSave",["ticket","name","snap"],false]
save:4 - Yield
save:5 - Return "u"
region rows {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"q":{"Cursor":"HP"},"skip":{"Value":"bool"},"sum":{"Value":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
rows:0 - Int ["sum",0]
rows:1 - Open ["q","HP"]
rows:2 - Less ["skip","sum","sum"]
rows:3 - Branch ["skip","rows.end:0","rows.each:0"]
rows.each:0 - Row ["p","q","rows.end:0"]
rows.each:1 ! Read ["v","p"]
rows.each:2 ! Add ["sum","sum","v"]
rows.again:0 ! Back "rows.each:0"
rows.end:0 - Return "sum"
region wait {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"more":{"Value":"bool"},"one":{"Value":"i32"}},"owner":null,"lower":null}
wait:0 - Int ["one",1]
wait.top:0 - Less ["more","one","n"]
wait.top:1 - Branch ["more","wait.body:0","wait.end:0"]
wait.body:0 ! Arithmetic32 ["n","Sub","n","one"]
wait.body:1 - Branch ["more","wait.pause:0","wait.again:0"]
wait.pause:0 - Yield
wait.again:0 ! Back "wait.top:0"
wait.end:0 - Return "n"
region todo {"signature":{"params":[],"result":"i32"},"slots":{},"owner":null,"lower":null}
todo:0 ! Todo
"#;

/// 层：三层链，上层对同一窗口两次进入下层（第二次替换一个参数），中层建局部、进入下层后在本层取走，
/// 底层经可写参数改资源；上层被普通调用两次。
pub const LAYERS: &str = r#"
{"session":"layers","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"total":["i32",1]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Inout":"i32"},"v":{"Value":"i32"},"w":{"Value":"i32"}},"owner":null,"lower":null}
main.root:0 - Resource ["r","total"]
main.three:0 - Int ["v",3]
main.first:0 ! Call ["w","top",{"r":"r","v":"v"}]
main.second:0 ! Call ["w","top",{"r":"r","v":"w"}]
main.out:0 - Return "w"
region top {"signature":{"params":[["r",{"Inout":"i32"}],["v",{"Value":"i32"}]],"result":"i32"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"two":{"Value":"i32"}},"owner":"outer","lower":"middle"}
top.first:0 ! Next ["a",{}]
top.two:0 - Int ["two",2]
top.second:0 ! Next ["b",{"v":"two"}]
top.sum:0 ! Add ["a","a","b"]
top.out:0 - Return "a"
region middle {"signature":{"params":[["r",{"Inout":"i32"}],["v",{"Value":"i32"}]],"result":"i32"},"slots":{"x":{"Value":"i32"},"l":{"Inout":"i32"},"y":{"Value":"i32"}},"owner":"inner","lower":"bottom"}
middle.local:0 - Local ["l","v"]
middle.read:0 ! Read ["x","l"]
middle.down:0 ! Next ["y",{"v":"x"}]
middle.take:0 ! TakeLocal ["x","l"]
middle.sum:0 ! Add ["y","y","x"]
middle.out:0 - Return "y"
region bottom {"signature":{"params":[["r",{"Inout":"i32"}],["v",{"Value":"i32"}]],"result":"i32"},"slots":{"t":{"Value":"i32"}},"owner":null,"lower":null}
bottom.read:0 ! Read ["t","r"]
bottom.sum:0 ! Add ["t","t","v"]
bottom.write:0 ! Write ["r","t"]
bottom.out:0 - Return "t"
"#;

/// 一个区域的步：位点、操作名、操作数。
type Rows = Vec<(String, String, Value)>;

/// 把负载文本里虚拟机私有的快捷操作展开成执行形操作，得到能过执行形检查的程序。
///
/// 带立即数的乘、余用一个整数常量槽；定点的进出与加、除以四改成数值转换和数值运算，相关的槽改成
/// `fix`；记录构造是 `PackRecord`，常量池字面量是 `Const`；三元的 `Start` 去掉不读的结果槽；
/// 带组件的 `Spawn` 拆成新建实体加装组件。负载中的 `DestroyRow` 紧跟取行；对应游标用
/// `OpenQuery` 冻结相同的候选，`AdvanceQuery` 额外写出实体号，交给 `Destroy`。
pub fn canonical(text: &str) -> Program {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let mut config: Config = serde_json::from_str(lines.next().unwrap()).unwrap();
    let mut regions: Names<Region> = Names::new();
    let mut rows: Vec<(String, Rows)> = vec![];
    for line in lines {
        if let Some(rest) = line.strip_prefix("region ") {
            let (name, header) = rest.split_once(' ').unwrap();
            let header = serde_json::from_str(header).unwrap();
            regions.insert(
                name.into(),
                Region {
                    header,
                    steps: vec![],
                },
            );
            rows.push((name.into(), vec![]));
            continue;
        }
        let mut parts = line.splitn(4, ' ');
        let site = parts.next().unwrap().to_owned();
        parts.next().unwrap();
        let op = parts.next().unwrap().to_owned();
        let args = parts
            .next()
            .map_or(Value::Null, |args| serde_json::from_str(args).unwrap());
        rows.last_mut().unwrap().1.push((site, op, args));
    }
    for (name, rows) in rows {
        let entries: BTreeMap<String, String> = rows
            .iter()
            .map(|(site, op, _)| {
                let first = match op.as_str() {
                    "MulImm" | "RemImm" => format!("$imm.{site}"),
                    "Quarter" => format!("$four.{site}"),
                    _ => site.clone(),
                };
                (site.clone(), first)
            })
            .collect();
        let remap = |site: &Value| json!(entries[site.as_str().unwrap()]);
        let region = regions.get_mut(&name).unwrap();
        let slots = &mut region.header.slots;
        let destroyed: BTreeSet<_> = rows
            .iter()
            .filter(|(_, op, _)| op == "DestroyRow")
            .map(|(_, _, args)| args[1].as_str().unwrap().to_owned())
            .collect();
        let destroy_cursors: BTreeSet<_> = rows
            .iter()
            .filter(|(_, op, args)| op == "Row" && destroyed.contains(args[0].as_str().unwrap()))
            .map(|(_, _, args)| args[1].as_str().unwrap().to_owned())
            .collect();
        let row_entity = |row: &Value| format!("$entity.{}", row.as_str().unwrap());
        for cursor in &destroy_cursors {
            let Ty::Cursor(component) = &slots[cursor] else {
                unreachable!()
            };
            let terms = vec![(component.clone(), QueryAccess::Write)];
            slots.insert(cursor.clone(), Ty::QueryCursor(terms, false));
        }
        if !destroyed.is_empty() {
            config.layouts.insert("entity".into(), Layout::Entity);
        }
        let mut ops: Vec<(String, Value)> = vec![];
        for (site, op, args) in rows {
            let mut push = |site: String, op: Value| ops.push((site, op));
            match op.as_str() {
                "MulImm" | "RemImm" => {
                    slots.insert("$imm".into(), Ty::Value("i32".into()));
                    push(format!("$imm.{site}"), json!({"Int": ["$imm", args[2]]}));
                    let arith = json!([args[0], &op[..3], args[1], "$imm"]);
                    push(site, json!({ "Arithmetic32": arith }));
                }
                "ToFix" | "FromFix" | "FixAdd" | "Quarter" => {
                    config
                        .layouts
                        .insert("fix".into(), Layout::Number(Number::Fix));
                    if op != "FromFix" {
                        let dst = args[0].as_str().unwrap();
                        slots.insert(dst.into(), Ty::Value("fix".into()));
                    }
                    match op.as_str() {
                        "FixAdd" => {
                            push(site, json!({"Numeric": [args[0], "Add", args[1], args[2]]}))
                        }
                        "Quarter" => {
                            slots.insert("$imm".into(), Ty::Value("i32".into()));
                            slots.insert("$four".into(), Ty::Value("fix".into()));
                            push(format!("$four.{site}"), json!({"Int": ["$imm", 4]}));
                            push(
                                format!("$fix.{site}"),
                                json!({"Convert": ["$four", "$imm"]}),
                            );
                            push(site, json!({"Numeric": [args[0], "Div", args[1], "$four"]}));
                        }
                        _ => push(site, json!({ "Convert": args })),
                    }
                }
                "Record" => push(site, json!({"PackRecord": [args[0], args[2]]})),
                "Literal" => {
                    let (_, value) = &config.resources[args[1].as_str().unwrap()];
                    push(site, json!({"Const": [args[0], value]}));
                }
                "Start" if args.as_array().unwrap().len() == 3 => {
                    push(site, json!({"Start": [args[1], args[2]]}))
                }
                "Spawn" if args.is_array() => {
                    config.layouts.insert("entity".into(), Layout::Entity);
                    slots.insert("$entity".into(), Ty::Value("entity".into()));
                    push(site.clone(), json!({"Spawn": "$entity"}));
                    push(
                        format!("$attach.{site}"),
                        json!({"Attach": ["$entity", args[0], args[1]]}),
                    );
                }
                "Open" if destroy_cursors.contains(args[0].as_str().unwrap()) => push(
                    site,
                    json!({"OpenQuery": [args[0], [[args[1], "Write"]], false]}),
                ),
                "Row" if destroy_cursors.contains(args[1].as_str().unwrap()) => {
                    let entity = destroyed.contains(args[0].as_str().unwrap()).then(|| {
                        let entity = row_entity(&args[0]);
                        slots.insert(entity.clone(), Ty::Value("entity".into()));
                        entity
                    });
                    push(
                        site,
                        json!({"AdvanceQuery": [args[1], [entity, args[0]], remap(&args[2])]}),
                    );
                }
                "DestroyRow" => push(site, json!({"Destroy": row_entity(&args[1])})),
                "Branch" => push(
                    site,
                    json!({"Branch": [args[0], remap(&args[1]), remap(&args[2])]}),
                ),
                "Jump" | "Back" => push(site, json!({ op: remap(&args) })),
                "Row" => push(site, json!({"Row": [args[0], args[1], remap(&args[2])]})),
                _ if args.is_null() => push(site, json!(op)),
                _ => push(site, json!({ op: args })),
            }
        }
        region.steps = ops
            .into_iter()
            .map(|(site, op)| {
                let op: ExecOp = serde_json::from_value(op).unwrap();
                Step {
                    site: site.parse().unwrap(),
                    failure: op.can_fail(),
                    op,
                }
            })
            .collect();
    }
    Program { config, regions }
}

/// 全部样例：执行形样例原样，负载展开后，加上本文件里的两个程序。
pub fn programs() -> Vec<(String, Program)> {
    let samples = SAMPLES
        .iter()
        .map(|(name, text)| (format!("exec/{name}"), text.parse().unwrap()));
    let loads = LOADS
        .iter()
        .map(|(name, text)| (format!("loads/{name}"), canonical(text)));
    let custom = [("scalar", SCALAR), ("shapes", SHAPES), ("layers", LAYERS)]
        .map(|(name, text)| (name.to_owned(), text.parse().unwrap()));
    samples.chain(loads).chain(custom).collect()
}

// —— 演示程序：编译、装载、逐帧与参考执行器对照 ——

use faux::SourceFile;
use faux_exec::{
    abi::Layout as AbiLayout,
    reference::{Event, FrameMeter},
};
use faux_mid::{eval::SessionDiffer, ir::Module};
use faux_pipeline::{Loaded, Script, load_modules};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn read_sorted_fx(dir: &Path, is_mod: bool) -> Vec<SourceFile> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            (path.extension().and_then(|ext| ext.to_str()) == Some("fx")).then_some(path)
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| SourceFile {
            path: path.file_name().unwrap().to_string_lossy().into_owned(),
            text: fs::read_to_string(&path).unwrap(),
            is_mod,
        })
        .collect()
}

/// 编译并装载演示程序（只含本体，不带模组）。
pub fn compile_demo() -> Loaded {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let game = read_sorted_fx(&root.join("demo/src/game"), false);
    let count = game.len();
    let sources = faux::library::complete(game);
    let hosts = sources.len() - count;
    let artifacts =
        faux::emit_artifacts(&sources).unwrap_or_else(|errs| panic!("编译失败：{errs:#?}"));
    let script: Script =
        serde_json::from_value(json!({ "frames": 1, "budget": 400_000, "fuel": 40_000 })).unwrap();
    load_modules(artifacts, hosts, &script).unwrap_or_else(|err| panic!("装载失败：{err}"))
}

fn sample_value(program: &Program, layout: &str) -> Value {
    match &program.config.layouts[layout] {
        AbiLayout::Record(fields) => Value::Object(
            fields
                .keys()
                .map(|field| (field.clone(), sample_value(program, &fields[field])))
                .collect(),
        ),
        AbiLayout::Array(_) => json!([]),
        AbiLayout::Map(_) => json!({}),
        AbiLayout::Sum(cases) => {
            let (tag, payload) = cases.iter().next().unwrap();
            json!({ tag: sample_value(program, payload) })
        }
        AbiLayout::FixedArray(element, len) => {
            Value::Array(vec![sample_value(program, element); *len])
        }
        AbiLayout::RegistryId(values) => json!(values.first().unwrap()),
        AbiLayout::RegistryMap(..) => json!({}),
        AbiLayout::I32
        | AbiLayout::I64
        | AbiLayout::Entity
        | AbiLayout::Number(_)
        | AbiLayout::Snapshot => json!(0),
        AbiLayout::Bool => json!(false),
        AbiLayout::Text | AbiLayout::SaveTicket => json!("replay"),
    }
}

fn command_event(program: &Program, tag: &str) -> Event {
    let layout = program
        .config
        .layouts
        .iter()
        .find_map(|(name, layout)| {
            let AbiLayout::Sum(cases) = layout else {
                return None;
            };
            (name.ends_with("::Command")
                && cases.contains_key("Plant")
                && cases.contains_key("Save"))
            .then_some(name)
        })
        .unwrap();
    let AbiLayout::Sum(cases) = &program.config.layouts[layout] else {
        panic!("Command 布局不是和类型");
    };
    let payload = sample_value(program, &cases[tag]);
    Event {
        layout: layout.into(),
        value: json!({ tag: payload }),
    }
}

/// 在演示程序上先建局，再逐帧推进（含一次种植和一次存档），每一帧都与参考执行器逐项对照。
pub fn run_demo(loaded: &Loaded, module: &Module, frames: u64) -> Result<(), String> {
    let mut differ = SessionDiffer::new(&loaded.program, module)?;
    let meter = || FrameMeter {
        budget: 400_000,
        fuel: 40_000,
    };
    let setup = loaded
        .program
        .regions
        .keys()
        .find(|name| name.ends_with("::new_game"))
        .unwrap();
    differ
        .root(setup, 0, false, meter())?
        .map_err(|f| format!("建局故障 {f:?}"))?;
    let systems = loaded.systems().to_vec();
    let views = loaded.views().to_vec();
    for frame in 0..frames {
        let inputs = match frame {
            5 => vec![command_event(&loaded.program, "Plant")],
            9 => vec![command_event(&loaded.program, "Save")],
            _ => vec![],
        };
        let segments = differ
            .step(&systems, inputs, meter())
            .map_err(|err| format!("第 {frame} 帧：{err}"))?
            .map_err(|fault| format!("第 {frame} 帧故障：{fault:?}"))?;
        for result in differ.views(&views, segments, meter())? {
            result.map_err(|fault| format!("第 {frame} 帧视图故障：{fault:?}"))?;
        }
    }
    Ok(())
}
