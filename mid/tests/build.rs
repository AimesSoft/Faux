use faux_exec::{
    abi::{Layout, Names, Ty},
    ir::{Config, Op as ExecOp, Program, Region, Step},
    number::Number,
};
use faux_mid::{build, ir::*};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

macro_rules! programs {
    ($dir:literal: $($name:ident),* $(,)?) => {
        &[$((stringify!($name), include_str!(concat!($dir, stringify!($name), ".exec"))),)*]
    };
}
const SAMPLES: &[(&str, &str)] = programs!("../../exec/samples/":
    add, array, default, fields, query, reinsert, whole,
);
const LOADS: &[(&str, &str)] = programs!("../../vm/loads/":
    array, calls, fields, map, math, patch0, patch1, patch3, query, tasks,
);

/// 纯标量：各种溢出策略的整数、`fix`、浮点的算术与比较，相等，转换，常量，汇合；入口即循环头。
const SCALAR: &str = r#"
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
const SHAPES: &str = r#"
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

/// 一个区域的步：位点、操作名、操作数。
type Rows = Vec<(String, String, Value)>;

/// 把负载文本里虚拟机私有的快捷操作展开成执行形操作，得到能过执行形检查的程序。
///
/// 带立即数的乘、余用一个整数常量槽；定点的进出与加、除以四改成数值转换和数值运算，相关的槽改成
/// `fix`；记录构造是 `PackRecord`，常量池字面量是 `Const`；三元的 `Start` 去掉不读的结果槽；
/// 带组件的 `Spawn` 拆成新建实体加装组件。执行形没有"按组件位置销毁实体"的操作，`DestroyRow`
/// 换成对同一位置的读，与虚拟机自己做类型检查时的替身相同，只为构形，语义不等价。
fn canonical(text: &str) -> Program {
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
                "DestroyRow" => push(site, json!({ "Read": args })),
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
fn programs() -> Vec<(String, Program)> {
    let samples = SAMPLES
        .iter()
        .map(|(name, text)| (format!("exec/{name}"), text.parse().unwrap()));
    let loads = LOADS
        .iter()
        .map(|(name, text)| (format!("loads/{name}"), canonical(text)));
    let custom = [("scalar", SCALAR), ("shapes", SHAPES)]
        .map(|(name, text)| (name.to_owned(), text.parse().unwrap()));
    samples.chain(loads).chain(custom).collect()
}

/// 构形产生的普通指令用到的值。只认构形会产生的指令。
fn op_uses(op: &Op) -> Vec<ValueId> {
    match op {
        Op::Const(_) | Op::Charge(_) => vec![],
        Op::Icmp(_, left, right)
        | Op::OvArith(_, left, right)
        | Op::Arith(_, _, left, right)
        | Op::EqBits(left, right)
        | Op::Fcmp(_, left, right)
        | Op::Farith(_, left, right) => vec![*left, *right],
        Op::Fconvert(value) | Op::Check(_, value) => vec![*value],
        Op::Disjoint(places) => places.clone(),
        Op::RawOp { raw, .. } => raw.inputs.values().flatten().copied().collect(),
        other => panic!("构形不应产生 {other:?}"),
    }
}

fn state_values(state: &FrameState) -> Vec<ValueId> {
    state
        .slots
        .values()
        .chain(state.window.values())
        .flatten()
        .copied()
        .collect()
}

/// 终结指令用到的值（不含跳转实参），及各跳转目标连同"边上写出的值"的个数。
fn term_uses(term: &Term) -> (Vec<ValueId>, Vec<(&Target, Option<usize>)>) {
    match term {
        Term::Br(test, yes, no) => (vec![*test], vec![(yes, Some(0)), (no, Some(0))]),
        Term::Jump(next) => (vec![], vec![(next, Some(0))]),
        Term::Ret(values) => (values.clone(), vec![]),
        Term::Yield { state, next } => (state_values(state), vec![(next, Some(0))]),
        Term::Call {
            args: values,
            state,
            next,
            ..
        }
        | Term::Next {
            window: values,
            state,
            next,
            ..
        } => {
            let mut used: Vec<ValueId> = values.values().flatten().copied().collect();
            used.extend(state.iter().flat_map(state_values));
            // 调用结果的叶数由被调者决定，这里只核对后面的实参。
            (used, vec![(next, None)])
        }
        Term::RawTerm {
            raw,
            normal,
            exhausted,
        } => (
            raw.inputs.values().flatten().copied().collect(),
            vec![(&normal.target, None), (&exhausted.target, None)],
        ),
    }
}

/// 结构检查：值恰好定义一次；使用处被定义处支配；跳转实参与块参数的个数、类型相符；
/// 挂起点之后不沿用挂起前的值，跳往后继的实参都取自帧状态；位点只出现在应有之处。
fn verify(name: &str, function: &Function) {
    let blocks = &function.blocks;
    let index: BTreeMap<BlockId, usize> = blocks
        .iter()
        .enumerate()
        .map(|(position, block)| (block.id, position))
        .collect();
    assert_eq!(index.len(), blocks.len(), "{name}：块号重复");
    let mut defined: BTreeMap<ValueId, (usize, usize, &Type)> = BTreeMap::new();
    for (position, block) in blocks.iter().enumerate() {
        let results = block.params.iter().map(|param| (0, param)).chain(
            block
                .body
                .iter()
                .enumerate()
                .flat_map(|(at, inst)| inst.results.iter().map(move |result| (at + 1, result))),
        );
        for (at, (value, ty)) in results {
            assert!(
                defined.insert(*value, (position, at, ty)).is_none(),
                "{name}：{value} 定义了两次"
            );
        }
    }
    let mut predecessors = vec![vec![]; blocks.len()];
    let mut landings = BTreeSet::new();
    for (position, block) in blocks.iter().enumerate() {
        let (_, targets) = term_uses(&block.end.term);
        for (target, outputs) in targets {
            let to = index[&target.block];
            predecessors[to].push(position);
            let params = &blocks[to].params;
            let leading = outputs.unwrap_or_else(|| params.len() - target.args.len());
            assert_eq!(
                params.len(),
                leading + target.args.len(),
                "{name}：{} 跳往 {} 的实参个数不符",
                block.id,
                target.block
            );
            for (arg, (_, ty)) in target.args.iter().zip(&params[leading..]) {
                assert_eq!(
                    defined[arg].2, ty,
                    "{name}：{} 的实参 {arg} 类型不符",
                    block.id
                );
            }
        }
        let suspended = match &block.end.term {
            Term::Yield { state, next }
            | Term::Call {
                state: Some(state),
                next,
                ..
            }
            | Term::Next {
                state: Some(state),
                next,
                ..
            } => Some((state, next)),
            _ => None,
        };
        if let Some((state, next)) = suspended {
            let saved = state_values(state);
            assert!(
                next.args.iter().all(|arg| saved.contains(arg)),
                "{name}：{} 挂起后的实参不全取自帧状态",
                block.id
            );
            landings.insert(index[&next.block]);
        }
        for inst in &block.body {
            let sited = matches!(inst.op, Op::Check(..) | Op::Charge(_) | Op::RawOp { .. });
            assert_eq!(inst.at.is_some(), sited, "{name}：{} 的位点", block.id);
        }
    }
    for landing in &landings {
        assert_eq!(
            predecessors[*landing].len(),
            1,
            "{name}：挂起后继有多条入边"
        );
    }
    // 支配者：逐块迭代求交。
    let all: BTreeSet<usize> = (0..blocks.len()).collect();
    let mut dominators = vec![all; blocks.len()];
    dominators[0] = BTreeSet::from([0]);
    let mut changed = true;
    while changed {
        changed = false;
        for position in 1..blocks.len() {
            let mut set = predecessors[position]
                .iter()
                .map(|pred| dominators[*pred].clone())
                .reduce(|left, right| left.intersection(&right).copied().collect())
                .unwrap_or_else(|| panic!("{name}：{} 不可达", blocks[position].id));
            set.insert(position);
            if set != dominators[position] {
                dominators[position] = set;
                changed = true;
            }
        }
    }
    for (position, block) in blocks.iter().enumerate() {
        let mut used: Vec<(usize, ValueId)> = block
            .body
            .iter()
            .enumerate()
            .flat_map(|(at, inst)| {
                op_uses(&inst.op)
                    .into_iter()
                    .map(move |value| (at + 1, value))
            })
            .collect();
        let end = block.body.len() + 1;
        let (values, targets) = term_uses(&block.end.term);
        used.extend(values.into_iter().map(|value| (end, value)));
        used.extend(
            targets
                .iter()
                .flat_map(|(target, _)| target.args.iter().map(|value| (end, *value))),
        );
        for (at, value) in used {
            let &(home, defined_at, _) = defined
                .get(&value)
                .unwrap_or_else(|| panic!("{name}：{value} 没有定义"));
            assert!(
                dominators[position].contains(&home) && (home != position || defined_at < at),
                "{name}：{} 用到的 {value} 不被定义处支配",
                block.id
            );
            // 从使用处沿支配树上溯到定义处，途中（不含定义处）不得经过挂起后继。
            let mut walk = position;
            while walk != home {
                assert!(
                    !landings.contains(&walk),
                    "{name}：{} 越过挂起点用到 {value}",
                    block.id
                );
                walk = *dominators[walk]
                    .iter()
                    .filter(|other| **other != walk)
                    .max_by_key(|other| dominators[**other].len())
                    .unwrap();
            }
        }
    }
}

#[test]
fn every_region_builds() {
    // 按来源统计：区域数、执行形操作数、原样包装的操作数。
    let mut counts: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for (name, program) in programs() {
        let module = build::module(&program).unwrap_or_else(|err| panic!("{name}：{err}"));
        assert_eq!(module.functions.len(), program.regions.len());
        if let Err(errors) = faux_mid::verify::verify(&module) {
            panic!("{name}：校验器拒绝构形结果：{errors:#?}");
        }
        let group = name.split('/').next().unwrap().to_owned();
        let (regions, steps, raw) = counts.entry(group).or_default();
        for (id, function) in &module.functions {
            verify(&format!("{name} {id}"), function);
            assert_eq!(*function, build::function(&program, id));
            *regions += 1;
            *steps += program.regions[id].steps.len();
            for block in &function.blocks {
                *raw += block
                    .body
                    .iter()
                    .filter(|inst| matches!(inst.op, Op::RawOp { .. }))
                    .count();
                *raw += matches!(block.end.term, Term::RawTerm { .. }) as usize;
            }
        }
        let printed = module.to_string();
        let again: Module = printed
            .parse()
            .unwrap_or_else(|err| panic!("{name}：{err}"));
        assert_eq!(again, module, "{name}：打印再解析不相等");
        assert_eq!(again.to_string(), printed, "{name}：打印不稳定");
    }
    for (group, (regions, steps, raw)) in counts {
        eprintln!("{group}：{regions} 个区域，{steps} 条执行形操作，其中 {raw} 条原样包装");
    }
}

/// 去掉注释和空行。
fn content(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('#')
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// 逐字比较：期望文本是逐条对着执行形语义核对过的构形结果，不含会话头。
#[test]
fn expected_text() {
    let programs: BTreeMap<String, Program> = programs().into_iter().collect();
    for (name, expected) in [
        ("scalar", include_str!("expected/scalar.mid")),
        ("shapes", include_str!("expected/shapes.mid")),
        ("loads/math", include_str!("expected/math.mid")),
        ("exec/default", include_str!("expected/default.mid")),
    ] {
        let printed = build::module(&programs[name]).unwrap().to_string();
        let (_, functions) = printed.split_once('\n').unwrap();
        assert_eq!(functions, content(expected), "{name}");
    }
}
