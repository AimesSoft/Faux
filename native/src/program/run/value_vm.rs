use super::*;
use faux_exec::{
    abi::{Binding, SessionPlan},
    ir::{Builtin as ValueBuiltin, Header, Step},
    reference::FrameMeter,
};
use faux_vm::{MixedArgument, MixedEntry, MixedOutcome, MixedSession};

/// 不接触游戏世界的解释闭包。VM 的事务在这里仅用于回收局部格。
pub struct ValueVmCode {
    code: faux_vm::Code,
    plan: SessionPlan,
    names: BTreeSet<String>,
    owner: String,
}

impl ValueVmCode {
    pub fn prepare(loaded: &faux_pipeline::Loaded) -> Result<Self, String> {
        let (plan, _) = loaded.published_backend().ok_or("会话没有已发布入口计划")?;
        Self::compile(&loaded.program, plan)
    }

    fn compile(program: &Program, plan: &SessionPlan) -> Result<Self, String> {
        let layers: BTreeSet<_> = program
            .regions
            .values()
            .filter_map(|region| region.header.lower.as_ref())
            .collect();
        let mut names: BTreeSet<_> = plan.entries.iter()
            .filter(|(key, binding)| matches!(binding, Binding::CheckedCode(name) if *name == key.region))
            .map(|(key, _)| key.region.clone()).collect();
        for (key, binding) in &plan.entries {
            if !matches!(binding, Binding::CheckedCode(name) if *name == key.region) {
                names.remove(&key.region);
            }
        }
        names.retain(|name| {
            let region = &program.regions[name];
            region.header.lower.is_none()
                && !layers.contains(name)
                && region
                    .header
                    .signature
                    .params
                    .iter()
                    .all(|(_, ty)| matches!(ty, Ty::Value(_)))
                && value_region(program, region)
        });
        loop {
            let blocked: Vec<_> = names
                .iter()
                .filter(|name| {
                    program.regions[*name].steps.iter().any(|step|
                matches!(&step.op, Op::Call(_, target, _) if !names.contains(target))
            )
                })
                .cloned()
                .collect();
            if blocked.is_empty() {
                break;
            }
            for name in blocked {
                names.remove(&name);
            }
        }
        let mut regions: Names<_> = names
            .iter()
            .map(|name| (name.clone(), program.regions[name].clone()))
            .collect();
        let mut owner = "$native.value_vm".to_owned();
        while program.regions.contains_key(&owner)
            || regions
                .values()
                .flat_map(|r| &r.steps)
                .any(|s| s.site.node == owner)
        {
            owner.push('$');
        }
        // 只传递继承计费标记；此入口从不执行。
        regions.insert(
            owner.clone(),
            Region {
                header: Header {
                    signature: faux_exec::abi::Signature {
                        params: vec![],
                        result: "i32".into(),
                    },
                    slots: Names::from([("zero".into(), Ty::Value("i32".into()))]),
                    owner: Some(owner.clone()),
                    lower: None,
                },
                steps: vec![
                    Step {
                        site: Site {
                            node: owner.clone(),
                            ordinal: 0,
                        },
                        failure: false,
                        op: Op::Int("zero".into(), 0),
                    },
                    Step {
                        site: Site {
                            node: owner.clone(),
                            ordinal: 1,
                        },
                        failure: false,
                        op: Op::Return("zero".into()),
                    },
                ],
            },
        );
        let mut config = program.config.clone();
        config.entry = owner.clone();
        config.before_resume = None;
        config.resources = regions
            .values()
            .flat_map(|region| &region.steps)
            .filter_map(|step| {
                if let Op::Resource(_, key) = &step.op {
                    Some((key.clone(), program.config.resources[key].clone()))
                } else {
                    None
                }
            })
            .collect();
        config.components.clear();
        config.installed.clear();
        let code = faux_vm::compile(&Program { config, regions })?;
        let mut plan = plan.clone();
        plan.entries.retain(|(key, _)| names.contains(&key.region));
        Ok(Self {
            code,
            plan,
            names,
            owner,
        })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub(super) fn link(&self) -> Result<ValueVm<'_>, String> {
        let session = self.code.mixed_session_with_backend(&self.plan, |_| None)?;
        let entries = self
            .names
            .iter()
            .map(|name| Ok((name.as_str(), session.link(name)?)))
            .collect::<Result<_, String>>()?;
        let owner = session.link(&self.owner)?;
        Ok(ValueVm {
            session,
            entries,
            owner,
            calls: BTreeMap::new(),
        })
    }
}

fn value_region(program: &Program, region: &Region) -> bool {
    let has_literals = region
        .steps
        .iter()
        .any(|step| matches!(step.op, Op::Resource(..)));
    region.steps.iter().all(|step| match &step.op {
        Op::Resource(_, key) => program.config.resources.get(key).is_some_and(|literal| {
            key.strip_prefix("$literal:")
                .is_some_and(|encoded| serde_json::to_string(literal).unwrap() == encoded)
        }),
        op => value_op(op, has_literals),
    })
}

fn value_op(op: &Op, has_literals: bool) -> bool {
    use Op::*;
    match op {
        Int(..)
        | Adjust { .. }
        | Add(..)
        | Add64(..)
        | Arithmetic32(..)
        | Numeric(..)
        | Convert(..)
        | Equal(..)
        | Mark
        | Charge(_)
        | GuardInout(..)
        | Less(..)
        | Copy(..)
        | PackRecord(..)
        | PackSum(..)
        | IsCase(..)
        | Local(..)
        | ReadOnlyLocal(..)
        | BorrowRead(..)
        | IntegerRepr(..)
        | Field(..)
        | Case(..)
        | Index(..)
        | Key(..)
        | Read(..)
        | TryRead(..)
        | ProbePlace(..)
        | ProbeIndex(..)
        | OpenArray(..)
        | AdvanceArray(..)
        | RegistryLookup(..)
        | OpenFrozen(..)
        | AdvanceFrozen(..)
        | Call(..)
        | Return(..)
        | Jump(..)
        | Back(..)
        | Branch(..)
        | Todo => true,
        TakeLocal(..) | Write(..) | Put(..) | Remove(..) | Insert(..) | Erase(..) | Sort(..)
        | Clear(..) => !has_literals,
        Builtin(
            _,
            ValueBuiltin::ArrayPush
            | ValueBuiltin::ArrayPop
            | ValueBuiltin::ArrayClear
            | ValueBuiltin::MapRemove,
            ..,
        ) => !has_literals,
        Builtin(_, builtin, ..) => matches!(
            builtin,
            ValueBuiltin::Abs
                | ValueBuiltin::Floor
                | ValueBuiltin::Min
                | ValueBuiltin::Max
                | ValueBuiltin::Clamp
                | ValueBuiltin::SinTurns
                | ValueBuiltin::CosTurns
                | ValueBuiltin::Format
                | ValueBuiltin::TextLength
                | ValueBuiltin::TextTake
                | ValueBuiltin::TextDrop
                | ValueBuiltin::TextContains
                | ValueBuiltin::TextConcat
                | ValueBuiltin::ArrayLength
                | ValueBuiltin::MapLength
                | ValueBuiltin::ArrayFirst
                | ValueBuiltin::ArrayContains
                | ValueBuiltin::ColorRgb
                | ValueBuiltin::ColorMix
                | ValueBuiltin::EntryName
        ),
        _ => false,
    }
}

pub(super) struct ValueVm<'a> {
    session: MixedSession<'a>,
    entries: BTreeMap<&'a str, MixedEntry>,
    owner: MixedEntry,
    pub(super) calls: BTreeMap<String, u64>,
}

impl ValueVm<'_> {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub(super) fn invoke(
        &mut self,
        name: &str,
        region: &Region,
        codec: &Codec<'_>,
        values: &mut Vec<rt::Value>,
        args: &[u64],
        frame: u64,
        segment: u64,
        meter: &mut [u64; 2],
        inherited: bool,
    ) -> Result<u64, ExecutionFault> {
        let signature = &region.header.signature;
        assert_eq!(signature.params.len(), args.len(), "纯值入口不能接续体");
        let arguments = signature
            .params
            .iter()
            .zip(args)
            .map(|((_, ty), &word)| {
                let id = layout_id(ty);
                let value = if scalar(&codec.layouts[id]) {
                    &rt::Value::Word(word)
                } else {
                    &values[word as usize]
                };
                MixedArgument::Value(codec.decode(id, value))
            })
            .collect();
        let mut balance = FrameMeter {
            budget: meter[0],
            fuel: meter[1],
        };
        *self.calls.entry(name.to_owned()).or_default() += 1;
        let mut scratch = self
            .session
            .begin(frame, vec![], &mut balance)
            .expect("纯值区域帧号不符");
        let result = scratch
            .enter(
                &self.entries[name],
                arguments,
                inherited.then_some(&self.owner),
            )
            .expect("纯值区域参数不合入口签名");
        scratch.rollback();
        *meter = [balance.budget, balance.fuel];
        match result {
            Ok(MixedOutcome::Returned(value)) => match codec.to_value(&signature.result, &value) {
                rt::Value::Word(word) => Ok(word),
                value => {
                    let word = values.len() as u64;
                    values.push(value);
                    Ok(word)
                }
            },
            Ok(MixedOutcome::Suspended(_)) => unreachable!("纯值闭包不能让出"),
            Err(fault) => Err(ExecutionFault {
                kind: fault.kind,
                frame: fault.frame,
                segment,
                site: fault.site,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux_exec::abi::{Domain, EntryKey, EntryKind, Meter};

    #[test]
    fn literal_pool_is_not_a_game_resource() {
        let mut program: Program = r#"{"session":"literal.vm.test","entry":"root","layouts":{"i32":"I32","bool":"Bool"},"resources":{"$literal:[\"i32\",7]":["i32",7]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region root {"signature":{"params":[],"result":"i32"},"slots":{"pos":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
root.pos:0 - Resource ["pos","$literal:[\"i32\",7]"]
root.read:0 ! Read ["out","pos"]
root.end:0 - Return "out""#.parse().unwrap();
        assert!(value_region(&program, &program.regions["root"]));
        program.config.resources.values_mut().next().unwrap().1 = json!(8);
        assert!(!value_region(&program, &program.regions["root"]));
        program.config.resources.values_mut().next().unwrap().1 = json!(7);
        let mut write = program.regions["root"].clone();
        write.steps.insert(
            2,
            Step {
                site: "root.write:0".parse().unwrap(),
                failure: true,
                op: Op::Write("pos".into(), "out".into()),
            },
        );
        assert!(!value_region(&program, &write));
    }

    #[test]
    fn transfers_inherited_meter_and_inner_fault_without_world_or_resume() {
        let program: Program = r#"{"session":"value.vm.test","entry":"outer","layouts":{"i32":"I32","bool":"Bool"},"resources":{"state":["i32",7]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region outer {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
outer.call:0 ! Call ["out","inner",{}]
outer.end:0 - Return "out"
region inner {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
inner.fail:0 ! Todo null
region world {"signature":{"params":[],"result":"i32"},"slots":{"pos":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
world.pos:0 - Resource ["pos","state"]
world.read:0 ! Read ["out","pos"]
world.end:0 - Return "out"
region waiter {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
waiter.zero:0 - Int ["out",0]
waiter.yield:0 - Yield null
waiter.end:0 - Return "out""#.parse().unwrap();
        let mut plan = SessionPlan {
            session: program.config.session.clone(),
            entries: program
                .regions
                .keys()
                .map(|name| {
                    (
                        EntryKey {
                            region: name.clone(),
                            instance: vec![],
                            domain: Domain::Sim,
                            meter: Meter::Base,
                            kind: EntryKind::Call,
                        },
                        Binding::CheckedCode(name.clone()),
                    )
                })
                .collect(),
        };
        let code = ValueVmCode::compile(&program, &plan).unwrap();
        assert!(code.contains("outer"));
        assert!(!code.contains("world"));
        assert!(!code.contains("waiter"));
        let mut lane = code.link().unwrap();
        let codec = Codec {
            layouts: &program.config.layouts,
            ids: runtime_ids(&program),
        };
        let mut meter = [8, 1];
        let failure = lane
            .invoke(
                "outer",
                &program.regions["outer"],
                &codec,
                &mut vec![],
                &[],
                9,
                3,
                &mut meter,
                true,
            )
            .unwrap_err();
        assert_eq!(
            failure,
            ExecutionFault {
                kind: Fault::Todo,
                frame: 9,
                segment: 3,
                site: "inner.fail:0".parse().unwrap()
            }
        );
        assert_eq!(meter, [7, 0]);
        plan.entries
            .iter_mut()
            .find(|(key, _)| key.region == "inner")
            .unwrap()
            .1 = Binding::Signed("region0".into());
        assert!(
            !ValueVmCode::compile(&program, &plan)
                .unwrap()
                .contains("outer")
        );
    }
}
