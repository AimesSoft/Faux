use super::*;

/// 两个各含两个有符号 16 位分量的记录，分量扩宽后做差、取绝对值、求和。
/// 按数据流及布局识别，不依赖参数、局部变量、字段、函数或模块的拼写。
pub(super) fn distance_shape<'a>(program: &Program, region: &'a Region) -> Option<&'a str> {
    let header = &region.header;
    let [(a, Ty::Value(pair)), (b, Ty::Value(other))] = header.signature.params.as_slice() else {
        return None;
    };
    let layouts = &program.config.layouts;
    let Layout::Record(fields) = layouts.get(pair)? else {
        return None;
    };
    let wide = &header.signature.result;
    if pair != other
        || fields.len() != 2
        || layouts.get(wide) != Some(&Layout::I32)
        || header.owner.is_some()
        || header.lower.is_some()
        || region.steps.len() != 20
    {
        return None;
    }
    let mut names = BTreeSet::new();
    let mut output =
        |slot: &String, ty: Ty| header.slots.get(slot) == Some(&ty) && names.insert(slot.clone());
    let op = |index: usize| &region.steps[index].op;
    let (Op::Local(left, first), Op::Local(right, second)) = (op(0), op(1)) else {
        return None;
    };
    if first != a
        || second != b
        || !output(left, Ty::Inout(pair.clone()))
        || !output(right, Ty::Inout(pair.clone()))
    {
        return None;
    }
    let mut axis = |pc: usize| {
        let (
            Op::Field(p, l, x),
            Op::Read(v, read_p),
            Op::Convert(u, src_v),
            Op::Field(q, r, y),
            Op::Read(w, read_q),
            Op::Convert(z, src_w),
            Op::Numeric(d, NumericOp::Sub, sub_u, sub_z),
            Op::Builtin(abs, Builtin::Abs, args, true),
        ) = (
            op(pc),
            op(pc + 1),
            op(pc + 2),
            op(pc + 3),
            op(pc + 4),
            op(pc + 5),
            op(pc + 6),
            op(pc + 7),
        )
        else {
            return None;
        };
        let narrow = fields.get(x)?;
        if layouts.get(narrow).and_then(numeric) != Some(Num::Int(16, true, number::Mode::Check))
            || l != left
            || r != right
            || x != y
            || read_p != p
            || read_q != q
            || src_v != v
            || src_w != w
            || sub_u != u
            || sub_z != z
            || args != std::slice::from_ref(d)
            || ![p, q]
                .into_iter()
                .all(|id| output(id, Ty::Inout(narrow.clone())))
            || ![v, w]
                .into_iter()
                .all(|id| output(id, Ty::Value(narrow.clone())))
            || ![u, z, d, abs]
                .into_iter()
                .all(|id| output(id, Ty::Value(wide.clone())))
        {
            return None;
        }
        Some((x, abs))
    };
    let (x, dx) = axis(2)?;
    let (y, dy) = axis(10)?;
    let (Op::Numeric(sum, NumericOp::Add, first, second), Op::Return(ret)) = (op(18), op(19))
    else {
        return None;
    };
    (x != y && first == dx && second == dy && ret == sum && output(sum, Ty::Value(wide.clone())))
        .then_some(pair)
}

/// 调用参数须恰好是两次投影的结果。被调函数的实现会在每次会话链接时重新核对。
pub(super) fn distance_call<'a>(
    program: &Program,
    region: &'a Region,
    pc: usize,
    outputs: [&str; 2],
) -> Option<&'a str> {
    let Op::Call(dst, target, args) = &region.steps.get(pc)?.op else {
        return None;
    };
    let callee = program.regions.get(target)?;
    distance_shape(program, callee)?;
    let [(a, _), (b, _)] = callee.header.signature.params.as_slice() else {
        return None;
    };
    (args.len() == 2 && args.get(a)? == outputs[0] && args.get(b)? == outputs[1]).then_some(dst)
}

pub(super) fn has_distance_pair(program: &Program, region: &Region) -> bool {
    region.steps.windows(5).enumerate().any(|(pc, steps)| {
        let (Op::Field(p, _, x), Op::Read(a, first), Op::Field(q, _, y), Op::Read(b, second)) =
            (&steps[0].op, &steps[1].op, &steps[2].op, &steps[3].op)
        else {
            return false;
        };
        p == first
            && q == second
            && x == y
            && distance_call(program, region, pc + 4, [a, b]).is_some()
    })
}

#[cfg(test)]
#[path = "../../../compiler/tests/support/mod.rs"]
mod support;

#[test]
fn pair_fusion_checks_the_actual_body_and_each_coordinate() {
    use crate::delivery::{Executable, Profile};
    use serde_json::json;

    let source = r#"module metric : sim
use std.game.*
struct Point { size: i16, weight: i16 }
struct Sample { reading: Point }
impl Component for Sample {}

fn gap(previous: Point, current: Point) -> i32 {
    abs(i32(previous.size) - i32(current.size)) +
        abs(i32(previous.weight) - i32(current.weight))
}

fn setup() {
    spawn(Sample { reading: Point { size: -32768, weight: 4 } })
    spawn(Sample { reading: Point { size: 32767, weight: -2 } })
}

fn sum() -> i32 {
    var value = 0
    for (_, previous) in query1::<&Sample>() {
        for (_, current) in query1::<&Sample>() {
            value += gap(previous.reading, current.reading)
        }
    }
    value
}"#;
    let release = faux_pipeline::release::Release::compile(&faux::library::complete(vec![
        support::runner(),
        faux::SourceFile {
            text: source.into(),
            path: "metric.fx".into(),
            is_mod: false,
        },
    ]))
    .unwrap();
    let script = serde_json::from_value(json!({"frames":0})).unwrap();
    let program = release.load(&script).unwrap().program;
    let callee = &program.regions["metric::gap"];
    assert!(
        distance_shape(&program, callee).is_some(),
        "{:?}",
        callee.steps
    );
    assert!(has_distance_pair(&program, &program.regions["metric::sum"]));
    let mut changed = callee.clone();
    for i in [10, 13] {
        let Op::Field(_, _, key) = &mut changed.steps[i].op else {
            unreachable!()
        };
        *key = "size".to_string();
    }
    assert!(distance_shape(&program, &changed).is_none());
    let mut changed = callee.clone();
    let Op::Numeric(_, op, ..) = &mut changed.steps[18].op else {
        unreachable!()
    };
    *op = NumericOp::Sub;
    assert!(distance_shape(&program, &changed).is_none());

    let dir = std::env::temp_dir().join(format!("faux-pair-{}", std::process::id()));
    let base = Executable::build(release, script, &dir, Profile::Interpreter).unwrap();
    let edit = "module variation : sim
patch change on metric.gap { around(previous, current) { 7 } }";
    let updated = base
        .derive(&base.release().change(&json!([{"add":edit}])).unwrap())
        .unwrap();
    for (exe, expected) in [(&base, 2 * (65535 + 6)), (&updated, 28)] {
        let mut session = exe.session(None).unwrap();
        let meter = || faux_exec::reference::FrameMeter {
            budget: 10000,
            fuel: 10000,
        };
        session
            .invoke("metric::setup", &[], meter())
            .unwrap()
            .unwrap();
        assert_eq!(
            session
                .invoke("metric::sum", &[], meter())
                .unwrap()
                .unwrap(),
            Some(json!(expected))
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
