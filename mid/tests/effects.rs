//! 效果表对照设计的条文：会失败的指令、账本观察者、提交点、出箱与世界结构的读写、原样指令按包着的操作取效果。

use faux_exec::ir::{Builtin, Op as ExecOp, Site};
use faux_mid::{
    effects::*,
    ir::*,
    kill::{Edit, Position, Step},
};

macro_rules! samples {
    ($($name:ident),* $(,)?) => {
        const SAMPLES: &[&str] = &[$(include_str!(concat!("../samples/", stringify!($name), ".mid"))),*];
    };
}
samples!(
    scalar, integers, loop, fix, float, sum, index, grid, record, case, map, array, entity, outbox,
    extern, meter, balance, debit, raw, cursor, query, rows, inline, yield, call, layer,
);

fn name(value: impl serde::Serialize) -> String {
    match serde_json::to_value(value).unwrap() {
        serde_json::Value::Object(map) => map.keys().next().unwrap().clone(),
        serde_json::Value::String(name) => name,
        _ => unreachable!(),
    }
}

fn instructions() -> (Vec<Op>, Vec<Term>) {
    let mut ops = vec![];
    let mut terms = vec![];
    for source in SAMPLES {
        let module: Module = source.parse().unwrap();
        for function in module.functions.values() {
            for block in &function.blocks {
                ops.extend(block.body.iter().map(|inst| inst.op.clone()));
                terms.push(block.end.term.clone());
            }
        }
    }
    (ops, terms)
}

const OUTBOXES: Parts = Parts::EVENTS
    .with(Parts::STARTED)
    .with(Parts::TIMERS)
    .with(Parts::OUTPUT)
    .with(Parts::SAVES)
    .with(Parts::OVERLAY)
    .with(Parts::HOST_REQUESTS);

#[test]
fn instruction_effects_follow_the_design() {
    let (ops, terms) = instructions();
    for op in &ops {
        let kind = name(op);
        let effect = effect(op);
        let raw = match op {
            Op::RawOp { raw, .. } => Some(&raw.op),
            _ => None,
        };
        // 可失败指令：check、charge（含局部）、spawn、schedule、snapshot、extern_call，原样指令按原操作。
        let fails = match raw {
            Some(inner) => inner.can_fail(),
            None => matches!(
                kind.as_str(),
                "Check" | "Charge" | "ChargeLocal" | "Spawn" | "Schedule" | "Snapshot"
                | "ExternCall"
            ),
        };
        assert_eq!(effect.fails, fails, "{kind} 会不会失败");
        match effect.family {
            Family::Pure | Family::Float => {
                assert!(
                    effect.reads.is_empty() && effect.writes.is_empty(),
                    "{kind}"
                );
                assert_eq!(effect.kills, Kills::None, "{kind}");
                assert!(
                    !effect.fresh && !effect.barrier && !effect.callback,
                    "{kind}"
                );
            }
            Family::Outbox => {
                assert!(
                    OUTBOXES.contains(effect.writes) && !effect.writes.is_empty(),
                    "{kind}"
                );
                assert_eq!(effect.kills, Kills::None, "{kind}");
            }
            Family::WorldWrite => {
                assert!(effect.writes.contains(Parts::WORLD), "{kind}");
                assert_ne!(effect.kills, Kills::None, "{kind}");
            }
            Family::WorldRead => {
                assert!(effect.writes.is_empty(), "{kind}");
                // 键是否存在不是五种事实之一，按键投影不推测。
                assert_eq!(
                    effect.pre == Pre::Pinned,
                    kind == "ProjKey",
                    "{kind} 能否推测"
                );
            }
            _ => {}
        }
        if effect.kills != Kills::None {
            assert!(
                effect
                    .writes
                    .intersects(Parts::WORLD.with(Parts::STRUCTURE)),
                "{kind} 杀事实却不写世界"
            );
        }
        // 账本观察者：未内联的 call/next、yield、ret、Format、extern_call，以及动账本的原样指令。
        let observer =
            kind == "ExternCall" || raw.is_some_and(|_| effect.reads.contains(Parts::LEDGER));
        assert_eq!(effect.observes_ledger, observer, "{kind} 是不是账本观察者");
        assert_eq!(effect.barrier, kind == "ExternCall", "{kind} 是不是提交点");
    }
    for kind in ["Spawn", "Destroy", "Attach", "Detach"] {
        let op = ops.iter().find(|op| name(op) == kind).unwrap();
        assert!(
            effect(op).writes.contains(Parts::STRUCTURE),
            "{kind} 写世界结构"
        );
    }
    let snapshot = effect(&Op::Snapshot);
    assert!(
        snapshot
            .reads
            .contains(Parts::WORLD.with(Parts::STRUCTURE).with(Parts::TIMERS))
    );
    assert!(snapshot.fresh && snapshot.fails);
    let schedule = ops.iter().find(|op| name(op) == "Schedule").unwrap();
    assert!(effect(schedule).writes.contains(Parts::TIMERS));
    let external = effect(&Op::ExternCall("f".into(), vec![], "i32".into()));
    assert_eq!(external.writes, Parts::OVERLAY.with(Parts::HOST_REQUESTS));
    assert_eq!(external.kills, Kills::None);
    assert!(effect(&Op::Local(vec![])).fresh && effect(&Op::Spawn).fresh);
    assert!(effect(&Op::EnterInline(FrameId(1))).fresh);
    assert!(
        effect(&Op::LeaveInline(FrameId(1)))
            .writes
            .contains(Parts::WORLD)
    );

    for term in &terms {
        let kind = name(term);
        let effect = term_effect(term);
        match term {
            Term::Br(..) | Term::Jump(..) => assert_eq!(effect.kills, Kills::None, "{kind}"),
            Term::Ret(..) => assert!(effect.observes_ledger && effect.barrier),
            Term::Yield { .. } | Term::Call { .. } | Term::Next { .. } => {
                assert_eq!(effect.kills, Kills::All, "{kind}");
                assert!(
                    effect.observes_ledger && effect.barrier && effect.callback,
                    "{kind}"
                );
                assert_eq!(effect.fails, kind != "Yield", "{kind}");
            }
            Term::RawTerm { raw, .. } => {
                assert_eq!(effect, exec_effect(&raw.op));
                assert_eq!(effect.fails, raw.op.can_fail(), "{kind}");
            }
        }
    }
}

#[test]
fn division_needs_its_checks() {
    let a = ValueId(0);
    let b = ValueId(1);
    for op in [
        Op::Arith(ArithOp::Div, OnOverflow::Wrap, a, b),
        Op::OvArith(ArithOp::Rem, a, b),
    ] {
        assert_eq!(effect(&op).pre, Pre::Needs(&[Need::Divisor(1)]));
    }
    assert_eq!(effect(&Op::OvArith(ArithOp::Add, a, b)).pre, Pre::Free);
    assert_eq!(effect(&Op::Farith(FloatOp::Div, a, b)).pre, Pre::Free);
}

fn id(name: &str) -> String {
    name.into()
}

#[test]
fn raw_effects_follow_the_wrapped_operation() {
    let site = Site {
        node: "n".into(),
        ordinal: 0,
    };
    let pure = [
        ExecOp::Int(id("d"), 1),
        ExecOp::Add(id("d"), id("a"), id("b")),
        ExecOp::PackSum(id("d"), id("some"), id("a")),
        ExecOp::GuardInout(vec![id("p"), id("q")], false),
        ExecOp::Builtin(id("d"), Builtin::TextConcat, vec![id("a"), id("b")], false),
        ExecOp::Todo,
    ];
    for op in &pure {
        let effect = exec_effect(op);
        assert!(
            effect.reads.is_empty() && effect.writes.is_empty(),
            "{op:?}"
        );
        assert_eq!(effect.kills, Kills::None, "{op:?}");
    }
    let world_writes = [
        ExecOp::Write(id("p"), id("v")),
        ExecOp::Put(id("m"), id("k"), id("v")),
        ExecOp::Remove(id("m"), id("k")),
        ExecOp::Insert(id("a"), id("i"), id("v")),
        ExecOp::Erase(id("a"), id("i")),
        ExecOp::Sort(id("a")),
        ExecOp::Clear(id("a")),
        ExecOp::TakeLocal(id("d"), id("p")),
        ExecOp::Builtin(id("d"), Builtin::ArrayPush, vec![id("a"), id("v")], false),
        ExecOp::Builtin(id("d"), Builtin::MapRemove, vec![id("m"), id("k")], false),
        ExecOp::Destroy(id("e")),
        ExecOp::Attach(id("e"), id("C"), id("v")),
        ExecOp::Install(1, id("C"), id("v")),
        ExecOp::Detach(1, id("C")),
    ];
    for op in &world_writes {
        let effect = exec_effect(op);
        assert_eq!(effect.kills, Kills::All, "{op:?}");
        assert!(effect.writes.contains(Parts::WORLD), "{op:?}");
    }
    for op in [
        ExecOp::Read(id("d"), id("p")),
        ExecOp::AdvanceArray(id("c"), id("e"), id("n:1")),
    ] {
        let effect = exec_effect(&op);
        assert!(effect.reads.contains(Parts::WORLD) && effect.writes.is_empty());
        assert_eq!(effect.kills, Kills::None);
    }
    for op in [
        ExecOp::AdvanceQuery(id("q"), vec![Some(id("e"))], id("n:1")),
        ExecOp::Row(id("d"), id("c"), id("n:1")),
    ] {
        assert!(exec_effect(&op).reads.contains(Parts::STRUCTURE), "{op:?}");
    }
    let format = exec_effect(&ExecOp::Builtin(
        id("d"),
        Builtin::Format,
        vec![id("v"), id("n")],
        false,
    ));
    assert!(format.reads.contains(Parts::LEDGER) && format.observes_ledger);
    for op in [
        ExecOp::Builtin(id("d"), Builtin::Abs, vec![id("a")], true),
        ExecOp::ExternCall(id("d"), id("f"), vec![], true),
        ExecOp::Charge(site.clone()),
        ExecOp::ChargeNext,
        ExecOp::Spawn(id("e")),
    ] {
        let effect = exec_effect(&op);
        assert!(
            effect.writes.contains(Parts::LEDGER) && effect.observes_ledger,
            "{op:?}"
        );
    }
    let external = exec_effect(&ExecOp::ExternCall(id("d"), id("f"), vec![], false));
    assert!(external.barrier && external.writes.contains(Parts::HOST_REQUESTS));
    assert!(
        exec_effect(&ExecOp::Events(id("d"), id("T")))
            .reads
            .contains(Parts::INPUTS)
    );
    let snapshot = exec_effect(&ExecOp::Snapshot(id("d")));
    assert!(snapshot.fails && snapshot.fresh);
    for op in [
        ExecOp::Call(id("d"), id("f"), Default::default()),
        ExecOp::Yield,
        ExecOp::Back(id("n:0")),
    ] {
        let effect = exec_effect(&op);
        assert_eq!(
            (effect.reads, effect.writes),
            (Parts::ALL, Parts::ALL),
            "{op:?}"
        );
        assert_eq!(effect.kills, Kills::All, "{op:?}");
    }
    for op in pure.iter().chain(&world_writes) {
        let effect = exec_effect(op);
        assert_eq!(effect.family, Family::Raw);
        assert!(effect.callback && effect.pre == Pre::Pinned, "{op:?}");
        assert_eq!(effect.fails, op.can_fail(), "{op:?}");
    }
}

#[test]
fn edits_follow_the_kill_rule_of_the_table() {
    let v = ValueId;
    let position = |value: ValueId| Position {
        root: value,
        path: vec![Step::Field(format!("f{}", value.0))],
    };
    let layout = |value: ValueId| format!("L{}", value.0);
    let edit = |op: Op| Edit::of(&op, position, layout);
    assert_eq!(
        edit(Op::Store(v(1), vec![v(2)])),
        Edit::Store {
            at: position(v(1)),
            layout: "L1".into()
        }
    );
    assert_eq!(
        edit(Op::Insert(v(1), v(2), vec![v(3)])),
        Edit::Shift(position(v(1)), v(2))
    );
    assert_eq!(
        edit(Op::Put(v(1), v(2), vec![v(3)])),
        Edit::Put {
            at: position(v(1)),
            key: v(2),
            layout: "L1".into()
        }
    );
    assert_eq!(
        edit(Op::Remove(v(1), v(2))),
        Edit::Remove(position(v(1)), v(2))
    );
    assert_eq!(edit(Op::TakeLocal(v(1))), Edit::TakeLocal(position(v(1))));
    assert_eq!(
        edit(Op::Detach(v(1), "C".into())),
        Edit::Install(v(1), "C".into())
    );
    assert_eq!(edit(Op::Destroy(v(1))), Edit::Destroy(v(1)));
    assert_eq!(edit(Op::Spawn), Edit::Spawn);
    assert_eq!(
        edit(Op::ExternCall("f".into(), vec![], "i32".into())),
        Edit::Nothing
    );
    let raw = |op| Op::RawOp {
        raw: Raw {
            op,
            inputs: Default::default(),
        },
        outputs: vec![],
    };
    assert_eq!(edit(raw(ExecOp::Write(id("p"), id("v")))), Edit::Everything);
    assert_eq!(edit(raw(ExecOp::Events(id("d"), id("T")))), Edit::Nothing);
    let (_, terms) = instructions();
    for term in &terms {
        let expected = match term {
            Term::Yield { .. } | Term::Call { .. } | Term::Next { .. } => Edit::Everything,
            _ => Edit::Nothing,
        };
        assert_eq!(Edit::<ValueId, ValueId, ValueId>::of_term(term), expected);
    }
}
