mod support;
use faux_runtime::*;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::{collections::BTreeMap, fs, path::Path};
use support::TestWorld;

type Slots = BTreeMap<String, Operand>;
#[derive(Clone, Serialize, Deserialize)]
enum Operand {
    Data(Value),
    Place(Place),
    Cursor(Cursor),
}
#[derive(Clone, Serialize, Deserialize)]
struct Frame {
    name: String,
    pc: usize,
    slots: Slots,
    window: Slots,
    dest: String,
    owner: String,
}
impl Frame {
    fn new(name: &str, slots: Slots, dest: &str, owner: &str) -> Self {
        Self {
            name: name.into(),
            pc: 0,
            window: slots.clone(),
            slots,
            dest: dest.into(),
            owner: owner.into(),
        }
    }
}
struct Region {
    header: Json,
    code: Vec<(String, String, Json)>,
}
fn layout(name: &str, types: &Json) -> Layout {
    let ty = &types[name];
    if ty.is_string() {
        return Layout::Word;
    }
    if let Some(elem) = ty.get("Array") {
        return Layout::Array(Box::new(layout(elem.as_str().unwrap(), types)));
    }
    if let Some(elem) = ty.get("Map") {
        return Layout::Map(Box::new(layout(elem.as_str().unwrap(), types)));
    }
    Layout::Record(
        ty["Record"]
            .as_object()
            .unwrap()
            .values()
            .enumerate()
            .map(|(index, ty)| (index as Id, layout(ty.as_str().unwrap(), types)))
            .collect(),
    )
}
fn value(ty: &Layout, data: &Json) -> Value {
    match ty {
        Layout::Word => Value::Word(data.as_u64().unwrap()),
        Layout::Record(fields) => Value::Record(
            fields
                .iter()
                .zip(data.as_object().unwrap().values())
                .map(|((id, ty), data)| (*id, value(ty, data)))
                .collect(),
        ),
        Layout::Map(ty) => Value::Map(
            data.as_object()
                .unwrap()
                .iter()
                .map(|(key, data)| (key.parse::<i32>().unwrap().into(), value(ty, data)))
                .collect(),
        ),
        Layout::Array(ty) => Value::Array(
            data.as_array()
                .unwrap()
                .iter()
                .map(|v| value(ty, v))
                .collect(),
        ),
        _ => unreachable!(),
    }
}
fn display(value: &Value, fields: &[String]) -> Json {
    match value {
        Value::Word(word) => (*word).into(),
        Value::Record(items) => Json::Object(
            items
                .iter()
                .map(|(id, v)| (fields[*id as usize].clone(), display(v, fields)))
                .collect(),
        ),
        Value::Array(items) => Json::Array(items.iter().map(|v| display(v, fields)).collect()),
        _ => unreachable!(),
    }
}
fn run<W: TestWorld>(source: &str) -> Vec<String> {
    let mut lines = source.lines();
    let cfg: Json = serde_json::from_str(lines.next().unwrap()).unwrap();
    let mut regions = BTreeMap::<String, Region>::new();
    let mut current = String::new();
    for line in lines {
        if let Some(decl) = line.strip_prefix("region ") {
            let (name, header) = decl.split_once(' ').unwrap();
            current = name.into();
            regions.insert(
                current.clone(),
                Region {
                    header: serde_json::from_str(header).unwrap(),
                    code: vec![],
                },
            );
        } else {
            let mut parts = line.splitn(4, ' ');
            let site = parts.next().unwrap();
            parts.next();
            let op = parts.next().unwrap();
            let args = parts
                .next()
                .map(|s| serde_json::from_str(s).unwrap())
                .unwrap_or(Json::Null);
            regions
                .get_mut(&current)
                .unwrap()
                .code
                .push((site.into(), op.into(), args));
        }
    }
    let mut world = W::default();
    let types = &cfg["layouts"];
    let fields: Vec<_> = types
        .as_object()
        .unwrap()
        .values()
        .filter_map(|ty| ty.get("Record"))
        .flat_map(|ty| ty.as_object().unwrap().keys().cloned())
        .collect();
    let mut resources = BTreeMap::new();
    let mut components = BTreeMap::new();
    for (index, (name, data)) in cfg["resources"].as_object().unwrap().iter().enumerate() {
        let ty = layout(data[0].as_str().unwrap(), types);
        let decl = Declaration {
            base: ty,
            extensions: vec![],
        };
        world.declare(Kind::Resource(index as Id), &decl);
        world.declare(Kind::Local(index as Id), &decl);
        resources.insert(
            name.clone(),
            world.resource(index as Id, &value(&decl.base, &data[1])),
        );
    }
    for (index, (name, ty)) in cfg["components"].as_object().unwrap().iter().enumerate() {
        let decl = Declaration {
            base: layout(ty.as_str().unwrap(), types),
            extensions: vec![],
        };
        world.declare(Kind::Component(index as Id), &decl);
        components.insert(name.clone(), index as Id);
    }
    let installed = cfg["installed"].as_array().unwrap();
    for _ in 0..installed
        .iter()
        .filter_map(|row| row[0].as_u64())
        .max()
        .unwrap_or(0)
    {
        world.spawn();
    }
    for row in installed {
        world
            .install(
                row[0].as_u64().unwrap(),
                components[row[1].as_str().unwrap()],
                &Value::Word(row[2].as_u64().unwrap()),
            )
            .unwrap();
    }
    let entry = cfg["entry"].as_str().unwrap();
    let session = cfg["session"].as_str().unwrap();
    let mut stack = vec![Frame::new(entry, Slots::new(), "", "base")];
    let mut suspended: Option<(Serial, Vec<ResumeKey>)> = None;
    let mut trace = vec![];
    loop {
        world.begin();
        let frame = world.frame();
        let mut segment = 0;
        let mut budget = cfg["budget"].as_i64().unwrap();
        let mut fuel = cfg["fuel"].as_i64().unwrap();
        if let Some((ticket, schemas)) = suspended.take() {
            let saved = world.resume(ticket, session, &schemas).unwrap();
            stack = serde_json::from_slice(&saved.payload).unwrap();
            if let Some(name) = cfg["before_resume"].as_str() {
                stack.push(Frame::new(name, Slots::new(), "", "base"));
            }
        }
        loop {
            let top = stack.last_mut().unwrap();
            let region = &regions[&top.name];
            let (site, op, args) = &region.code[top.pc];
            top.pc += 1;
            let arg = |i: usize| args[i].as_str().unwrap();
            let data = |key: &str| match &top.slots[key] {
                Operand::Data(v) => v.clone(),
                _ => unreachable!(),
            };
            let word = |key: &str| match data(key) {
                Value::Word(v) => v,
                _ => unreachable!(),
            };
            let place = |key: &str| match &top.slots[key] {
                Operand::Place(p) => p.clone(),
                _ => unreachable!(),
            };
            let jump = |site: &str| region.code.iter().position(|step| step.0 == site).unwrap();
            let mut label = op.clone();
            let (node, num) = site.rsplit_once(':').unwrap();
            let mut ordinal: u32 = num.parse().unwrap();
            let mut store = None;
            let mut call = None;
            let mut returned = None;
            match op.as_str() {
                "Resource" => store = Some(Operand::Place(resources[arg(1)].clone())),
                "Local" => store = Some(Operand::Place(world.local(1, 0, &data(arg(1))))),
                "Component" => {
                    store = Some(Operand::Place(
                        world
                            .place(
                                world
                                    .component(args[1].as_u64().unwrap(), components[arg(2)])
                                    .unwrap(),
                            )
                            .unwrap(),
                    ))
                }
                "Detach" => world
                    .detach(args[0].as_u64().unwrap(), components[arg(1)])
                    .unwrap(),
                "Install" => {
                    world
                        .install(args[0].as_u64().unwrap(), components[arg(1)], &data(arg(2)))
                        .unwrap();
                }
                "Int" => store = Some(Operand::Data(Value::Word(args[1].as_u64().unwrap()))),
                "Add" => store = Some(Operand::Data(Value::Word(word(arg(1)) + word(arg(2))))),
                "Less" => {
                    let less = word(arg(1)) < word(arg(2));
                    label += &format!(" {less}");
                    top.slots
                        .insert(arg(0).into(), Operand::Data(Value::Word(less as u64)));
                }
                "Index" | "Field" | "Key" => {
                    let step = match op.as_str() {
                        "Key" => Step::Key((word(arg(2)) as i32).into()),
                        "Index" => Step::Index(word(arg(2)) as i32),
                        _ => Step::Field(fields.iter().position(|f| f == arg(2)).unwrap() as Id),
                    };
                    store = Some(Operand::Place(world.project(&place(arg(1)), step).unwrap()));
                }
                "Read" => match world.read(&place(arg(1))) {
                    Ok(v) => store = Some(Operand::Data(v)),
                    Err(kind) => {
                        let fault = kind.at(
                            frame,
                            segment,
                            Site {
                                source: node.into(),
                                ordinal,
                                path: vec![],
                            },
                        );
                        trace.push(format!(
                            "{}.{} {}:{} Read ! {:?}",
                            fault.frame,
                            fault.segment,
                            fault.site.source,
                            fault.site.ordinal,
                            fault.kind
                        ));
                        world.finish(true);
                        trace.push(format!("rollback {frame}"));
                        return trace;
                    }
                },
                "Write" => {
                    let v = data(arg(1));
                    world.edit(&place(arg(0)), &Edit::Write(v.clone())).unwrap();
                    label += &format!(" {}", display(&v, &fields));
                }
                "Remove" | "Put" => {
                    let key = (word(arg(1)) as i32).into();
                    let edit = if op == "Put" {
                        Edit::Put(key, data(arg(2)))
                    } else {
                        Edit::Remove(key)
                    };
                    world.edit(&place(arg(0)), &edit).unwrap();
                }
                "Open" => {
                    store = Some(Operand::Cursor(world.open(&Query {
                        required: vec![components[arg(1)]],
                        ..Default::default()
                    })))
                }
                "Row" => {
                    let Operand::Cursor(cursor) = top.slots.get_mut(arg(1)).unwrap() else {
                        unreachable!()
                    };
                    if let Some(row) = world.row(cursor) {
                        store = Some(Operand::Place(row.required[0].clone()));
                    } else {
                        label += " end";
                        top.pc = jump(arg(2));
                    }
                }
                "Branch" => {
                    let target = arg(if word(arg(0)) != 0 { 1 } else { 2 });
                    label += &format!(" {target}");
                    top.pc = jump(target);
                }
                "Call" | "Next" | "Back" => {
                    if op != "Back" {
                        let layer = op == "Next";
                        let target = if layer {
                            region.header["lower"].as_str().unwrap()
                        } else {
                            arg(1)
                        };
                        let mut window = if layer {
                            top.window.clone()
                        } else {
                            Slots::new()
                        };
                        for (name, slot) in args[if layer { 1 } else { 2 }].as_object().unwrap() {
                            window.insert(name.clone(), top.slots[slot.as_str().unwrap()].clone());
                        }
                        let writable: Vec<_> = regions[target].header["signature"]["params"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|param| param[1].get("Inout").is_some())
                            .map(|param| match &window[param[0].as_str().unwrap()] {
                                Operand::Place(p) => p,
                                _ => unreachable!(),
                            })
                            .collect();
                        for (index, p) in writable.iter().enumerate() {
                            assert!(writable[..index].iter().all(|q| !p.overlaps(q)));
                        }
                        trace.push(format!("{frame}.{segment} {node}:{ordinal} Disjoint"));
                        ordinal += 1;
                        let owner = regions[target].header["owner"]
                            .as_str()
                            .unwrap_or(&top.owner);
                        call = Some(Frame::new(target, window, arg(0), owner));
                        label += &format!(" {target}");
                    } else {
                        top.pc = jump(args.as_str().unwrap());
                    }
                    budget -= 1;
                    if top.owner != "base" {
                        fuel -= 1;
                    }
                    assert!(budget >= 0 && fuel >= 0);
                    trace.push(format!(
                        "{frame}.{segment} {node}:{ordinal} Charge {} {budget}/{fuel}",
                        top.owner
                    ));
                    ordinal += 1;
                }
                "Yield" => {}
                "Return" => {
                    let result = data(args.as_str().unwrap());
                    label += &format!(" {}", display(&result, &fields));
                    returned = Some(result);
                }
                _ => panic!("未知样例指令：{op}"),
            }
            if let Some(operand) = store {
                if let Operand::Data(v) = &operand {
                    label += &format!(" {}", display(v, &fields));
                }
                top.slots.insert(arg(0).into(), operand);
            }
            trace.push(format!("{frame}.{segment} {node}:{ordinal} {label}"));
            if let Some(child) = call {
                stack.push(child);
            }
            if let Some(result) = returned {
                let done = stack.pop().unwrap();
                if stack.is_empty() {
                    world.finish(false);
                    trace.push(format!("commit {frame}"));
                    return trace;
                }
                if done.dest.is_empty() {
                    segment += 1;
                } else {
                    stack
                        .last_mut()
                        .unwrap()
                        .slots
                        .insert(done.dest, Operand::Data(result));
                }
            }
            if op == "Yield" {
                let schemas: Vec<_> = stack
                    .iter()
                    .map(|f| ResumeKey {
                        region: f.name.clone(),
                        point: regions[&f.name].code[f.pc].0.clone(),
                        execution: source.into(),
                        lowering: "样例重放.1".into(),
                    })
                    .collect();
                let ticket = world.enqueue(
                    segment,
                    Packet::Task(Continuation {
                        session: session.into(),
                        schemas: schemas.clone(),
                        payload: serde_json::to_vec(&stack).unwrap(),
                        places: vec![],
                        cursors: vec![],
                    }),
                );
                world.publish(segment);
                suspended = Some((ticket, schemas));
                stack.clear();
                world.finish(false);
                trace.push(format!("commit {frame}"));
                break;
            }
        }
    }
}
#[test]
fn sample_traces() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../exec/samples");
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "exec") {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        let expected = fs::read_to_string(path.with_extension("trace")).unwrap();
        let expected: Vec<_> = expected
            .lines()
            .map(|line| line.split(" owner=").next().unwrap())
            .collect();
        assert_eq!(run::<Fast>(&source), expected, "{}", path.display());
        assert_eq!(run::<Oracle>(&source), expected, "{}", path.display());
        count += 1;
    }
    assert!(count >= 7);
}
