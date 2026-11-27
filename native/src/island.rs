use crate::{ir::*, number::*};
use faux_exec::abi::{BuildWitness, Domain, EntryKey, EntryKind, Fact, Meter, Premise, Version};
use serde_json::{Value, json};
use std::collections::BTreeMap;
const INTEGER: Num = Num::Int(32, true, Mode::Check);
const RULES: &str = "n6.scalar.1";
pub const ROOTS: [&str; 3] = ["math", "calls", "fields"];
const BODIES: [(&str, &str); 5] = [
    ("math", include_str!("../regions/math.exec")),
    ("calls", include_str!("../regions/calls.exec")),
    ("fields", include_str!("../regions/fields.exec")),
    ("mix", include_str!("../regions/mix.exec")),
    ("pair", include_str!("../regions/pair.exec")),
];
pub fn world(factor: i32) -> BTreeMap<Fact, Value> {
    let mut facts = BTreeMap::from([
        (Fact::Constant("factor".into()), json!(factor)),
        (Fact::Constant("initial_right".into()), json!(1)),
        (
            Fact::Field("Point".into(), "left".into()),
            json!(["i32", 0]),
        ),
        (
            Fact::Field("Point".into(), "right".into()),
            json!(["i32", 4]),
        ),
    ]);
    for (name, body) in BODIES {
        facts.insert(Fact::Body(name.into()), json!(body));
    }
    facts
}
struct Lower<'a> {
    fun: Fun,
    module: &'a mut Module,
    world: &'a BTreeMap<Fact, Value>,
    facts: BTreeMap<Fact, Value>,
    imports: Vec<String>,
    slots: BTreeMap<String, Cell>,
    loop_edge: Option<(usize, usize, Val)>,
    open: bool,
}
impl Lower<'_> {
    fn ask(&mut self, key: Fact) -> Value {
        let value = self.world[&key].clone();
        self.facts.insert(key, value.clone());
        value
    }
    fn key(&mut self, name: &str) -> String {
        if let Some((record, field)) = name.split_once('.') {
            let access = self.ask(Fact::Field(record.into(), field.into()));
            assert_eq!(access[0], "i32", "字段类型不符");
            format!("{record}@{}", access[1])
        } else {
            name.into()
        }
    }
    fn val(&mut self, name: &str, bits: u16) -> Val {
        if let Some(key) = name.strip_prefix('$') {
            return if self.open {
                self.fun.arg(1)
            } else {
                int(
                    bits,
                    self.ask(Fact::Constant(key.into()))
                        .as_i64()
                        .unwrap()
                        .into(),
                )
            };
        }
        if let Ok(value) = name.parse() {
            return int(bits, value);
        }
        let key = self.key(name);
        self.fun.read(&self.slots[&key])
    }
    fn put(&mut self, name: &str, val: Val) {
        let key = self.key(name);
        let slot = self
            .slots
            .entry(key)
            .or_insert_with(|| self.fun.slot(val.ty));
        self.fun.store(slot, &val);
    }
    fn region(&mut self, name: &str) {
        let body = self.ask(Fact::Body(name.into()));
        for line in body.as_str().unwrap().lines() {
            let args: Vec<_> = line.split_whitespace().collect();
            match args.as_slice() {
                ["seed", dst] => self.put(dst, self.fun.arg(0)),
                ["int" | "fix", dst, value] => {
                    let value = self.val(value, if args[0] == "fix" { 64 } else { 32 });
                    self.put(dst, value);
                }
                ["inline", target] => {
                    self.imports.push(target.to_string());
                    self.region(target);
                }
                ["loop", bound] => {
                    let head = self.fun.block();
                    let body = self.fun.block();
                    let end = self.fun.block();
                    self.put("index", int(32, 0));
                    self.fun.jump(head);
                    self.fun.enter(head);
                    let index = self.val("index", 32);
                    let bound = int(32, bound.parse().unwrap());
                    let more = self.fun.cmp("slt", &index, &bound);
                    self.fun.branch(&more, body, end);
                    self.fun.enter(body);
                    self.loop_edge = Some((head, end, index));
                }
                ["back"] => {
                    let (head, end, index) = self.loop_edge.take().unwrap();
                    let next = self.fun.bin("add", &index, &int(32, 1));
                    self.put("index", next);
                    self.fun.jump(head);
                    self.fun.enter(end);
                }
                ["tofix" | "toi32", dst, src] => {
                    let (from, to, bits) = if args[0] == "tofix" {
                        (INTEGER, Num::Fix, 32)
                    } else {
                        (Num::Fix, INTEGER, 64)
                    };
                    let value = self.val(src, bits);
                    let result = convert(&mut self.fun, self.module, from, to, &value);
                    self.put(dst, result);
                }
                [opcode, dst, left, right] => {
                    let (num, op, bits) = if let Some(op) = opcode.strip_prefix("fix") {
                        (Num::Fix, op, 64)
                    } else {
                        (INTEGER, *opcode, 32)
                    };
                    let left = self.val(left, bits);
                    let right = self.val(right, bits);
                    let result = binary(&mut self.fun, num, op, &left, &right);
                    self.put(dst, result);
                }
                ["return", src] => {
                    let result = self.val(src, 32);
                    self.fun.ret(&result);
                }
                _ => panic!("未知执行形指令：{line}"),
            }
        }
    }
}
pub fn build(patch: bool, target: &str, factor: i32) -> (String, Value) {
    assert!((1..=32).contains(&factor), "乘数超出本岛的证明范围");
    let facts = world(factor);
    let mut module = Module::default();
    let mut certs = vec![];
    for open in [false, true] {
        if open && !patch {
            break;
        }
        for root in ROOTS {
            let name = if open {
                format!("{root}_alternate")
            } else {
                root.into()
            };
            let mut args = vec![Ty::I(32)];
            if open {
                args.push(Ty::I(32));
            }
            let mut lower = Lower {
                fun: Fun::new(&name, Sig(Ty::I(32), args)),
                module: &mut module,
                world: &facts,
                facts: BTreeMap::new(),
                imports: vec![],
                slots: BTreeMap::new(),
                loop_edge: None,
                open,
            };
            lower.region(root);
            lower.imports.sort();
            lower.imports.dedup();
            let requires: Vec<_> = lower
                .facts
                .iter()
                .map(|(key, value)| Premise {
                    key: key.clone(),
                    expected: value.to_string(),
                })
                .collect();
            let entry = EntryKey {
                region: root.into(),
                instance: vec![],
                domain: Domain::Sim,
                meter: Meter::Base,
                kind: EntryKind::Root,
            };
            let version = Version {
                symbol: name.clone(),
                entry,
                requires: requires.clone(),
                direct_edges: vec![],
            };
            let witness = BuildWitness {
                version: name,
                target: target.into(),
                lowering: RULES.into(),
                grants: requires,
                imports: lower.imports,
            };
            certs.push(json!({"version":version,"build":witness,"contract":{"seed":[1,17],"session_argument":if open{Some(if root=="fields"{"initial_right"}else{"factor"})}else{None},"argument_range":[1,32],"meter":"base/sufficient frame budget"}}));
            let fun = lower.fun;
            module.add(fun);
        }
    }
    (module.finish(), json!(certs))
}
pub fn usable(cert: &Value, current: &BTreeMap<Fact, Value>, target: &str) -> bool {
    let witness: BuildWitness = serde_json::from_value(cert["build"].clone()).unwrap();
    witness.lowering == RULES
        && witness.target == target
        && witness.grants.iter().all(|grant| {
            current
                .get(&grant.key)
                .is_some_and(|value| value.to_string() == grant.expected)
        })
}
