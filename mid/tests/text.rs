use faux_mid::ir::*;
use std::collections::BTreeSet;

macro_rules! samples {
    ($($name:ident),* $(,)?) => {
        const SAMPLES: &[(&str, &str)] = &[$(
            (stringify!($name), include_str!(concat!("../samples/", stringify!($name), ".mid"))),
        )*];
    };
}
samples!(
    scalar, integers, loop, fix, float, sum, index, grid, record, case, map, array, entity, outbox,
    extern, meter, balance, debit, raw, cursor, query, rows, inline, yield, call, layer,
);

fn parse(name: &str, text: &str) -> Module {
    text.parse().unwrap_or_else(|err| panic!("{name}: {err}"))
}

/// 去掉注释和空行后的样例；样例按规范打印的样子书写。
fn canonical(source: &str) -> String {
    source
        .lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('#')
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

#[test]
fn samples_round_trip() {
    assert!(SAMPLES.len() >= 20);
    for (name, source) in SAMPLES {
        let module = parse(name, source);
        let printed = module.to_string();
        let again = parse(name, &printed);
        assert_eq!(again, module, "{name}：打印再解析不相等");
        assert_eq!(again.to_string(), printed, "{name}：打印不稳定");
        assert_eq!(printed, canonical(source), "{name}：样例不是规范打印");
    }
}

fn op_name(op: &Op) -> &'static str {
    match op {
        Op::Const(..) => "Const",
        Op::Literal(..) => "Literal",
        Op::Icmp(..) => "Icmp",
        Op::Arith(..) => "Arith",
        Op::OvArith(..) => "OvArith",
        Op::FitI32(..) => "FitI32",
        Op::NarrowI32(..) => "NarrowI32",
        Op::IndexInBounds(..) => "IndexInBounds",
        Op::Select(..) => "Select",
        Op::BorrowRead(..) => "BorrowRead",
        Op::PackOptional(..) => "PackOptional",
        Op::IsCase(..) => "IsCase",
        Op::Payload(..) => "Payload",
        Op::Min(..) => "Min",
        Op::Max(..) => "Max",
        Op::Clamp(..) => "Clamp",
        Op::Floor(..) => "Floor",
        Op::SinTurns(..) => "SinTurns",
        Op::Disjoint(..) => "Disjoint",
        Op::EqBits(..) => "EqBits",
        Op::Fcmp(..) => "Fcmp",
        Op::TotalCmp(..) => "TotalCmp",
        Op::Farith(..) => "Farith",
        Op::Fconvert(..) => "Fconvert",
        Op::Check(..) => "Check",
        Op::Assume(..) => "Assume",
        Op::Charge(..) => "Charge",
        Op::MeterGuard(..) => "MeterGuard",
        Op::ReadLedger => "ReadLedger",
        Op::WriteLedger(..) => "WriteLedger",
        Op::ChargeLocal(..) => "ChargeLocal",
        Op::MeterGuardLocal(..) => "MeterGuardLocal",
        Op::DebitLocal(..) => "DebitLocal",
        Op::Resource(..) => "Resource",
        Op::Component(..) => "Component",
        Op::Local(..) => "Local",
        Op::Valid(..) => "Valid",
        Op::CanTakeLocal(..) => "CanTakeLocal",
        Op::Len(..) => "Len",
        Op::Tag(..) => "Tag",
        Op::Installed(..) => "Installed",
        Op::Alive(..) => "Alive",
        Op::HasKey(..) => "HasKey",
        Op::ArrayContains(..) => "ArrayContains",
        Op::Load(..) => "Load",
        Op::ProjField(..) => "ProjField",
        Op::ProjCase(..) => "ProjCase",
        Op::ProjIndex(..) => "ProjIndex",
        Op::ProjKey(..) => "ProjKey",
        Op::Store(..) => "Store",
        Op::Push(..) => "Push",
        Op::Pop(..) => "Pop",
        Op::Insert(..) => "Insert",
        Op::Erase(..) => "Erase",
        Op::Sort(..) => "Sort",
        Op::Clear(..) => "Clear",
        Op::Put(..) => "Put",
        Op::Remove(..) => "Remove",
        Op::TakeLocal(..) => "TakeLocal",
        Op::Destroy(..) => "Destroy",
        Op::Attach(..) => "Attach",
        Op::Detach(..) => "Detach",
        Op::Spawn => "Spawn",
        Op::Schedule { .. } => "Schedule",
        Op::Emit(..) => "Emit",
        Op::Start { .. } => "Start",
        Op::Print(..) => "Print",
        Op::FillCell(..) => "FillCell",
        Op::PanelText(..) => "PanelText",
        Op::HostRequest(..) => "HostRequest",
        Op::ExternCall(..) => "ExternCall",
        Op::Snapshot => "Snapshot",
        Op::EnterInline(_) => "EnterInline",
        Op::LeaveInline(_) => "LeaveInline",
        Op::RawOp { .. } => "RawOp",
    }
}
#[rustfmt::skip]
const OPS: &[&str] = &[
    "Const", "Icmp", "Arith", "OvArith", "FitI32", "Select", "IsCase", "Payload", "Min", "Max",
    "Clamp", "Floor", "SinTurns", "Disjoint", "EqBits", "Fcmp", "TotalCmp", "Farith", "Fconvert",
    "Check", "Assume", "Charge", "MeterGuard", "ReadLedger", "WriteLedger", "ChargeLocal",
    "MeterGuardLocal", "DebitLocal", "Resource", "Component", "Local", "Valid", "Len",
    "Tag", "Installed", "Load", "ProjField", "ProjCase", "ProjIndex", "ProjKey", "Store", "Push",
    "Pop", "Insert", "Erase", "Sort", "Clear", "Put", "Remove", "TakeLocal", "Destroy", "Attach",
    "Detach", "Spawn", "Schedule", "Emit", "Start", "Print", "FillCell", "PanelText",
    "HostRequest", "ExternCall", "Snapshot", "RawOp", "NarrowI32", "IndexInBounds", "BorrowRead",
    "PackOptional", "CanTakeLocal", "Alive", "HasKey", "ArrayContains",
];

fn term_name(term: &Term) -> &'static str {
    match term {
        Term::Br(..) => "Br",
        Term::Jump(..) => "Jump",
        Term::Ret(..) => "Ret",
        Term::Yield { .. } => "Yield",
        Term::Call { .. } => "Call",
        Term::Next { .. } => "Next",
        Term::RawTerm { .. } => "RawTerm",
    }
}
const TERMS: &[&str] = &["Br", "Jump", "Ret", "Yield", "Call", "Next", "RawTerm"];

/// 序列化后的构造名，即文本里的指令名。
fn serde_name(value: serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => map.keys().next().unwrap().clone(),
        serde_json::Value::String(name) => name,
        _ => unreachable!(),
    }
}

fn type_name(ty: &Type) -> String {
    match ty {
        Type::Word(Scalar::Number(number)) => format!("{number:?}")
            .split_once(' ')
            .map_or_else(|| format!("{number:?}"), |(kind, _)| kind.to_owned()),
        Type::Word(scalar) => format!("{scalar:?}").split('(').next().unwrap().to_owned(),
        Type::Bits => "Bits".into(),
        Type::Place(Access::Inout, _) => "Inout".into(),
        Type::Place(Access::ReadOnly, _) => "ReadOnly".into(),
        Type::Opaque(_) => "Opaque".into(),
    }
}

#[test]
fn samples_cover_every_kind() {
    let mut ops = BTreeSet::new();
    let mut terms = BTreeSet::new();
    let mut types = BTreeSet::new();
    let mut evidence = BTreeSet::new();
    let mut classes = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for (name, source) in SAMPLES {
        let module = parse(name, source);
        for function in module.functions.values() {
            for block in &function.blocks {
                if !block.params.is_empty() {
                    seen.insert("块参数");
                }
                let defined = block
                    .params
                    .iter()
                    .chain(block.body.iter().flat_map(|inst| &inst.results));
                types.extend(defined.map(|(_, ty)| type_name(ty)));
                let sites = block
                    .body
                    .iter()
                    .map(|inst| &inst.at)
                    .chain([&block.end.at]);
                if sites.flatten().any(|at| at.frame != FrameId(0)) {
                    seen.insert("内联帧位点");
                }
                for inst in &block.body {
                    let op = op_name(&inst.op);
                    assert_eq!(serde_name(serde_json::to_value(&inst.op).unwrap()), op);
                    ops.insert(op);
                    match &inst.op {
                        Op::Assume(_, _, kind) => {
                            evidence.insert(serde_name(serde_json::to_value(kind).unwrap()));
                        }
                        Op::Charge(class) => {
                            classes.insert(format!("{class:?}"));
                        }
                        _ => (),
                    }
                }
                let term = term_name(&block.end.term);
                assert_eq!(
                    serde_name(serde_json::to_value(&block.end.term).unwrap()),
                    term
                );
                terms.insert(term);
                match &block.end.term {
                    Term::Yield { .. } => {
                        seen.insert("挂起的帧状态");
                    }
                    Term::Call { state: Some(_), .. } => {
                        seen.insert("调用的帧状态");
                    }
                    Term::Next { state: Some(_), .. } => {
                        seen.insert("进入下层的帧状态");
                    }
                    Term::RawTerm {
                        normal, exhausted, ..
                    } => {
                        if !normal.outputs.is_empty() {
                            seen.insert("原样终结正常出口的输出");
                        }
                        if !exhausted.outputs.is_empty() {
                            seen.insert("原样终结耗尽出口的输出");
                        }
                    }
                    _ => (),
                }
            }
        }
    }
    assert_eq!(ops, OPS.iter().copied().collect(), "普通指令");
    assert_eq!(terms, TERMS.iter().copied().collect(), "终结指令");
    let all_types = [
        "Integer", "Fix", "F32", "F64", "Bool", "Entity", "Registry", "Text", "Snapshot", "Tag",
        "Bits", "Inout", "ReadOnly", "Opaque",
    ];
    assert_eq!(
        types,
        all_types.iter().map(|name| name.to_string()).collect(),
        "类型"
    );
    let all_evidence = ["Range", "Dominated", "Structural", "Guard", "Premise"];
    assert_eq!(
        evidence,
        all_evidence.iter().map(|name| name.to_string()).collect(),
        "凭据"
    );
    let all_classes = ["Forced", "Owned", "Inherited"];
    assert_eq!(
        classes,
        all_classes.iter().map(|name| name.to_string()).collect(),
        "计费类别"
    );
    let all_seen = [
        "块参数",
        "内联帧位点",
        "挂起的帧状态",
        "调用的帧状态",
        "进入下层的帧状态",
        "原样终结正常出口的输出",
        "原样终结耗尽出口的输出",
    ];
    assert_eq!(seen, all_seen.into_iter().collect(), "结构");
}

#[test]
fn types_round_trip() {
    for text in [
        "i8",
        "u16.wrap",
        "i64.sat",
        "u64",
        "fix",
        "f32",
        "f64",
        "bool",
        "entity",
        "text",
        "snapshot",
        "bits",
        r#"registry "Kind""#,
        r#"tag "a<b, c>""#,
        r#"inout "Ints""#,
        r#"readonly "Ints""#,
        r#"opaque {"ArrayCursor":["Ints",false]}"#,
    ] {
        let ty: Type = text.parse().unwrap_or_else(|err| panic!("{text}: {err}"));
        assert_eq!(ty.to_string(), text);
    }
    for text in ["i7", "u32.check", "i032", "int", "inout Ints", "bits bits"] {
        assert!(text.parse::<Type>().is_err(), "{text} 应被拒绝");
    }
}

const HEAD: &str = r#"{"session":"bad","entry":"main","layouts":{},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":1}
func main {"header":{"signature":{"params":[],"result":"unit"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"main","caller":null,"layer":false,"owner":null}]}
"#;

#[test]
fn malformed_text_is_rejected() {
    for (body, expected) in [
        ("b0():\n  v0: i32 = Const 1\n", "缺终结指令"),
        ("b0():\n  Ret []\n  Ret []\n", "指令不在块内"),
        ("  Ret []\n", "指令不在块内"),
        ("b0():\n  v0: i32 = Jump [\"b0\",[]]\n", "终结指令不定义值"),
        ("b0():\n  v0: i32 = Bogus 1\n  Ret []\n", "指令错误"),
        (
            "b0():\n  Check [\"Overflow\",\"v0\"] @\"main\" f0\n  Ret []\n",
            "节点内序号",
        ),
        (
            "b0():\n  Check [\"Overflow\",\"v0\"] @\"main:0\" g0\n  Ret []\n",
            "编号缺前缀",
        ),
        ("b0():\n  v0: i32 = Const [1,\n  Ret []\n", "操作数错误"),
        ("b0():\n  v0: i32 = Const 1 extra\n  Ret []\n", "多余的内容"),
        ("b0(v0 i32):\n  Ret []\n", "缺 `:`"),
        ("b0():\n  Ret [] @\"main:0\" f0 more\n", "多余的内容"),
    ] {
        let text = format!("{HEAD}{body}");
        let err = text.parse::<Module>().expect_err(body);
        assert!(err.contains(expected), "{body}：{err}");
    }
    let duplicate = format!("{HEAD}b0():\n  Ret []\n{}", HEAD.lines().nth(1).unwrap());
    assert!(
        duplicate
            .parse::<Module>()
            .unwrap_err()
            .contains("函数重复")
    );
}
