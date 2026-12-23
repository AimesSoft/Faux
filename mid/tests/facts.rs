//! 每个反例先过结构校验，再核对事实校验的诊断。

use faux_exec::{
    abi::Layout,
    number::{Number, Overflow},
};
use faux_mid::{
    ir::{BlockId, Module},
    verify::{Spot, verify, verify_structure},
};

const CONFIG: &str = r#"{"session":"facts","entry":"main","layouts":{"Box":{"Record":{"items":"Ints"}},"Choice":{"Sum":{"none":"unit","some":"i32"}},"Fixed":{"FixedArray":["i32",2]},"Ints":{"Array":"i32"},"Map":{"Map":"Ints"},"Pair":{"Record":{"x":"i32","y":"i32"}},"bool":"Bool","entity":"Entity","i32":"I32","i64":"I64","unit":{"Record":{}},"u64":{"Number":{"Integer":{"bits":64,"signed":false,"overflow":"Check"}}}},"resources":{"choice":["Choice",{"some":1}],"fixed":["Fixed",[1,2]],"items":["Ints",[1,2]],"other":["Ints",[3,4]],"pairs":["Pair",{"x":1,"y":2}],"table":["Map",{"1":[1,2]}]},"components":{"First":"i32","Second":"i32"},"installed":[],"before_resume":null,"budget":8,"fuel":4}"#;

const OTHER: &str = r#"
func other {"header":{"signature":{"params":[],"result":"unit"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"other","caller":null,"layer":false,"owner":null}]}
b0():
  Ret []
"#;

fn shape(params: &str, body: &str) -> Module {
    format!(
        r#"{CONFIG}
func main {{"header":{{"signature":{{"params":[{params}],"result":"unit"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}}]}}
{body}"#
    )
    .parse()
    .unwrap()
}

fn accepts(params: &str, body: &str) {
    let module = shape(params, body);
    assert_eq!(verify(&module), Ok(()), "{body}");
}

fn rejects(module: &Module, block: u32, words: &str) {
    assert_eq!(verify_structure(module), Ok(()));
    let errors = verify(module).expect_err("错误优化形通过了事实校验");
    assert_eq!(errors[0].function, "main");
    assert!(
        matches!(errors[0].spot, Spot::Inst(BlockId(id), _) if id == block),
        "{errors:#?}"
    );
    assert!(
        errors[0].message.contains(words),
        "期望 {words}，实报 {errors:#?}"
    );
}

const PLACE: &str = r#"["p",{"Inout":"i32"}]"#;
const INDEX: &str = r#"
b0():
  v0: inout "Ints" = Resource "items"
  v1: i32 = Const 1
  v2: u64 = Len "v0"
  v3: bool = IndexInBounds ["v1","v2",false]
  Check ["OutOfBounds","v3"] @"index:0" f0
  v4: inout "i32" = ProjIndex ["v0","v1"]
  v5: bool = Valid "v4"
  Check ["InvalidLocation","v5"] @"read:0" f0
"#;

#[test]
fn location_reads_and_split_writes_require_validity() {
    for (layout, op) in [
        ("i32", r#"v1: i32 = Load "v0""#),
        ("Pair", r#"v1: inout "i32" = ProjField ["v0","x"]"#),
        ("Choice", r#"v1: inout "i32" = ProjCase ["v0","some"]"#),
        ("Ints", r#"v1: inout "i32" = ProjIndex ["v0","v9"]"#),
        ("Map", r#"v1: inout "Ints" = ProjKey ["v0","v9"]"#),
        ("Ints", r#"v1: u64 = Len "v0""#),
        ("Choice", r#"v1: tag "Choice" = Tag "v0""#),
        ("Ints", r#"v1: bool = ArrayContains ["v0",["v9"]]"#),
        ("Map", r#"v1: bool = HasKey ["v0","v9"]"#),
        ("i32", r#"Store ["v0",["v9"]] @"store:0" f0"#),
        ("Ints", r#"Push ["v0",["v9"]] @"push:0" f0"#),
        ("Ints", r#"Pop "v0" @"pop:0" f0"#),
        ("Ints", r#"Sort "v0" @"sort:0" f0"#),
        ("Ints", r#"Clear "v0" @"clear:0" f0"#),
        (
            "Map",
            r#"v8: inout "Ints" = Resource "items"
  v7: opaque {"Value":"Ints"} = Load "v8"
  Put ["v0","v9",["v7"]] @"put:0" f0"#,
        ),
        ("Map", r#"Remove ["v0","v9"] @"remove:0" f0"#),
        ("Ints", r#"Insert ["v0","v9",["v9"]] @"insert:0" f0"#),
        ("Ints", r#"Erase ["v0","v9"] @"erase:0" f0"#),
    ] {
        let params = format!(r#"["p",{{"Inout":"{layout}"}}]"#);
        let body = format!("b0(v0: inout \"{layout}\"):\n  v9: i32 = Const 0\n  {op}\n  Ret []");
        rejects(&shape(&params, &body), 0, "有效性事实");
    }
}

#[test]
fn projection_checks_must_match_base_index_branch_and_key() {
    for (body, message) in [
        (
            r#"
  v0: inout "Choice" = Resource "choice"
  v1: tag "Choice" = Tag "v0"
  v2: bool = IsCase ["v1","none"]
  Check ["InvalidLocation","v2"] @"case:0" f0
  v3: inout "i32" = ProjCase ["v0","some"]
"#,
            "当前分支事实",
        ),
        (
            r#"
  v0: inout "Ints" = Resource "items"
  v1: inout "Ints" = Resource "other"
  v2: u64 = Len "v1"
  v3: i64 = Const 0
  v4: bool = IndexInBounds ["v3","v2",false]
  Check ["OutOfBounds","v4"] @"index:0" f0
  v5: inout "i32" = ProjIndex ["v0","v3"]
"#,
            "当前下标范围事实",
        ),
        (
            r#"
  v0: inout "Ints" = Resource "items"
  v1: u64 = Len "v0"
  v2: i32 = Const 0
  v3: bool = IndexInBounds ["v2","v1",true]
  Check ["OutOfBounds","v3"] @"index:0" f0
  v4: inout "i32" = ProjIndex ["v0","v2"]
"#,
            "当前下标范围事实",
        ),
        (
            r#"
  v0: inout "Map" = Resource "table"
  v1: i32 = Const 1
  v2: i32 = Const 2
  v3: bool = HasKey ["v0","v1"]
  Check ["MissingKey","v3"] @"key:0" f0
  v4: inout "Ints" = ProjKey ["v0","v2"]
"#,
            "存在性检查",
        ),
        (
            r#"
  v0: entity = Spawn @"spawn:0" f0
  v1: inout "i32" = Component ["v0","First"]
"#,
            "组件安装事实",
        ),
        (
            r#"
  v1: i32 = Const 0
  v0: inout "i32" = Local ["v1"] @"local:0" f0
  v2: i32 = TakeLocal "v0" @"take:0" f0
  v3: i32 = TakeLocal "v0" @"take:1" f0
"#,
            "有效整局部",
        ),
    ] {
        rejects(&shape("", &format!("b0():\n{body}  Ret []")), 0, message);
    }
}

#[test]
fn index_and_narrowing_require_i32_range() {
    let params = r#"["i",{"Value":"i64"}]"#;
    rejects(
        &shape(
            params,
            r#"
b0(v0: i64):
  v1: inout "Ints" = Resource "items"
  v2: u64 = Len "v1"
  v3: bool = IndexInBounds ["v0","v2",false]
  Check ["OutOfBounds","v3"] @"index:0" f0
  v4: inout "i32" = ProjIndex ["v1","v0"]
  Ret []
"#,
        ),
        0,
        "i32 范围事实",
    );
    rejects(
        &shape(
            params,
            r#"
b0(v0: i64):
  v1: i32 = NarrowI32 "v0"
  Ret []
"#,
        ),
        0,
        "i32 范围事实",
    );
}

#[test]
fn divide_uses_the_actual_divisor_and_checks_the_signed_pair() {
    let params = r#"["a",{"Value":"i32"}],["b",{"Value":"i32"}]"#;
    let start = r#"
b0(v0: i32, v1: i32):
  v2: i32 = Const 0
  v3: bool = Icmp ["Ne","v1","v2"]
  Check ["DivideZero","v3"] @"div:0" f0
"#;
    for op in ["Div", "Rem"] {
        let wrong =
            format!("{start}  v4: i32, v5: bool = OvArith [\"{op}\",\"v1\",\"v0\"]\n  Ret []");
        rejects(&shape(params, &wrong), 0, "非零事实");
        let pure = format!("{start}  v4: i32 = Arith [\"{op}\",\"Wrap\",\"v0\",\"v1\"]\n  Ret []");
        rejects(&shape(params, &pure), 0, "排除 MIN/-1");
        let check = r#"  v6: i32, v7: bool = OvArith ["Div","v0","v1"]
  Check ["Overflow","v7"] @"div:1" f0
"#;
        accepts(
            params,
            &pure.replacen("  v4: i32", &format!("{check}  v4: i32"), 1),
        );
    }
    let params = params.replace("i32", "wrapped");
    let body = format!(
        r#"{start}  v4: i32, v5: bool = OvArith ["Div","v0","v1"]
  Check ["Overflow","v5"] @"div:1" f0
  v6: i32 = Arith ["Div","Wrap","v0","v1"]
  Ret []
"#
    )
    .replace(": i32", ": i32.wrap");
    let mut module = shape(&params, &body);
    module.config.layouts.insert(
        "wrapped".into(),
        Layout::Number(Number::integer(32, true, Overflow::Wrap)),
    );
    rejects(&module, 0, "排除 MIN/-1");
}

#[test]
fn overwrites_and_array_edits_expire_old_member_witnesses() {
    for edit in [
        r#"v6: opaque {"Value":"Ints"} = Load "v0"
  Store ["v0",["v6"]] @"store:0" f0"#,
        r#"Pop "v0" @"pop:0" f0"#,
        r#"Insert ["v0","v1",["v1"]] @"insert:0" f0"#,
        r#"Erase ["v0","v1"] @"erase:0" f0"#,
        r#"Sort "v0" @"sort:0" f0"#,
        r#"Clear "v0" @"clear:0" f0"#,
    ] {
        let body = format!("{INDEX}  {edit}\n  v7: i32 = Load \"v4\"\n  Ret []");
        rejects(&shape("", &body), 0, "有效性事实");
    }
    let fixed = format!(
        r#"{INDEX}
  v6: opaque {{"Value":"Fixed"}} = Load "v0"
  Store ["v0",["v6"]] @"store:0" f0
  v7: i32 = Load "v4"
  Ret []
"#
    )
    .replace(
        r#""Ints" = Resource "items""#,
        r#""Fixed" = Resource "fixed""#,
    );
    rejects(&shape("", &fixed), 0, "有效性事实");
}

#[test]
fn push_preserves_members_but_expires_length_and_value_reads() {
    let push = r#"  Push ["v0",["v1"]] @"push:0" f0"#;
    accepts(
        "",
        &format!(
            r#"{INDEX}{push}
  v6: i32 = Load "v4"
  Assume ["InvalidLocation","v5","Dominated"] @"read:1" f0
  Ret []
"#
        ),
    );
    rejects(
        &shape(
            "",
            &format!(
                r#"{INDEX}{push}
  Check ["OutOfBounds","v3"] @"index:1" f0
  v6: inout "i32" = ProjIndex ["v0","v1"]
  Ret []
"#
            ),
        ),
        0,
        "当前下标范围事实",
    );
    rejects(
        &shape(
            "",
            &format!(
                r#"{INDEX}
  v6: bool = ArrayContains ["v0",["v1"]]
  Check ["InvalidLocation","v6"] @"contains:0" f0
{push}
  Assume ["InvalidLocation","v6","Dominated"] @"contains:1" f0
  Ret []
"#
            ),
        ),
        0,
        "Dominated",
    );
}

#[test]
fn map_edits_expire_nested_members_and_removed_keys() {
    let start = r#"
b0():
  v0: inout "Map" = Resource "table"
  v1: i32 = Const 1
  v2: bool = HasKey ["v0","v1"]
  Check ["MissingKey","v2"] @"key:0" f0
  v3: inout "Ints" = ProjKey ["v0","v1"]
  v4: u64 = Len "v3"
  v5: bool = IndexInBounds ["v1","v4",false]
  Check ["OutOfBounds","v5"] @"index:0" f0
  v6: inout "i32" = ProjIndex ["v3","v1"]
  v7: opaque {"Value":"Ints"} = Load "v3"
"#;
    for edit in [
        r#"Put ["v0","v1",["v7"]] @"put:0" f0"#,
        r#"Remove ["v0","v1"] @"remove:0" f0"#,
    ] {
        rejects(
            &shape(
                "",
                &format!(
                    r#"{start}  {edit}
  v8: i32 = Load "v6"
  Ret []
"#
                ),
            ),
            0,
            "有效性事实",
        );
    }
    accepts(
        "",
        &format!(
            r#"{start}
  v9: i32 = Const 2
  Remove ["v0","v9"] @"remove:0" f0
  v8: i32 = Load "v6"
  Ret []
"#
        ),
    );
    rejects(
        &shape(
            "",
            &format!(
                r#"{start}
  Remove ["v0","v1"] @"remove:0" f0
  Check ["MissingKey","v2"] @"key:1" f0
  v8: inout "Ints" = ProjKey ["v0","v1"]
  Ret []
"#
            ),
        ),
        0,
        "存在性检查",
    );
}

#[test]
fn assigning_a_sum_expires_the_tag_and_the_old_payload_place() {
    let start = r#"
b0():
  v0: inout "Choice" = Resource "choice"
  v1: tag "Choice" = Tag "v0"
  v2: bool = IsCase ["v1","some"]
  Check ["InvalidLocation","v2"] @"case:0" f0
  v3: inout "i32" = ProjCase ["v0","some"]
  v4: tag "Choice" = Const "none"
  v5: bits = Const 0
  Store ["v0",["v4","v5"]] @"store:0" f0
"#;
    for (op, words) in [
        (r#"v6: i32 = Load "v3""#, "有效性事实"),
        (
            r#"Check ["InvalidLocation","v2"] @"case:1" f0
  v6: inout "i32" = ProjCase ["v0","some"]"#,
            "当前分支事实",
        ),
    ] {
        rejects(&shape("", &format!("{start}  {op}\n  Ret []")), 0, words);
    }
}

#[test]
fn writes_expire_value_checks_in_both_prefix_directions() {
    let start = r#"
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: inout "i32" = ProjField ["v0","y"]
  v5: i32 = Const 0
"#;
    let end = r#"  v6: bool = Icmp ["Ne","v3","v5"]
  Check ["InvalidLocation","v6"] @"read:0" f0
{store}
  Assume ["InvalidLocation","v6","Dominated"] @"read:1" f0
  v7: i32 = Load "v1"
  Ret []
"#;
    for (read, store) in [
        (
            r#"v3: i32, v4: i32 = Load "v0""#,
            r#"Store ["v1",["v5"]] @"store:0" f0"#,
        ),
        (
            r#"v3: i32 = Load "v1""#,
            r#"Store ["v0",["v5","v5"]] @"store:0" f0"#,
        ),
    ] {
        let body = format!("{start}  {read}\n{}", end.replace("{store}", store));
        rejects(&shape("", &body), 0, "Dominated");
    }
    let body = format!(
        r#"{start}  v3: i32 = Load "v1"
{}"#,
        end.replace("{store}", r#"Store ["v2",["v5"]] @"store:0" f0"#)
    );
    accepts("", &body);
}

#[test]
fn opaque_bases_can_overlap_at_different_depths() {
    let params = r#"["a",{"Inout":"Ints"}],["b",{"Inout":"Box"}]"#;
    rejects(
        &shape(
            params,
            r#"
b0(v0: inout "Ints", v1: inout "Box"):
  v2: bool = Valid "v0"
  Check ["InvalidLocation","v2"] @"array:0" f0
  v3: i32 = Const 0
  v4: u64 = Len "v0"
  v5: bool = IndexInBounds ["v3","v4",false]
  Check ["OutOfBounds","v5"] @"index:0" f0
  v6: inout "i32" = ProjIndex ["v0","v3"]
  v7: bool = Valid "v1"
  Check ["InvalidLocation","v7"] @"box:0" f0
  v8: opaque {"Value":"Box"} = Load "v1"
  Store ["v1",["v8"]] @"store:0" f0
  v9: i32 = Load "v6"
  Ret []
"#,
        ),
        0,
        "有效性事实",
    );
}

#[test]
fn component_replacement_detachment_and_destruction_expire_witnesses() {
    let start = r#"
b0():
  v0: entity = Spawn @"spawn:0" f0
  v1: i32 = Const 1
  Attach ["v0","First",["v1"]] @"attach:0" f0
  Attach ["v0","Second",["v1"]] @"attach:1" f0
  v2: inout "i32" = Component ["v0","Second"]
"#;
    for edit in [
        r#"Attach ["v0","Second",["v1"]] @"replace:0" f0"#,
        r#"Detach ["v0","Second"] @"detach:0" f0"#,
        r#"Destroy "v0" @"destroy:0" f0"#,
    ] {
        rejects(
            &shape(
                "",
                &format!(
                    r#"{start}  {edit}
  v3: i32 = Load "v2"
  Ret []
"#
                ),
            ),
            0,
            "有效性事实",
        );
    }
    accepts(
        "",
        &format!(
            r#"{start}  Detach ["v0","First"] @"detach:0" f0
  v3: i32 = Load "v2"
  Ret []
"#
        ),
    );
    rejects(
        &shape(
            "",
            &format!(
                r#"{start}  Destroy "v0" @"destroy:0" f0
  v3: inout "i32" = Component ["v0","Second"]
  Ret []
"#
            ),
        ),
        0,
        "组件安装事实",
    );
}

#[test]
fn spawn_expires_negative_alive_but_preserves_positive_alive() {
    let params = r#"["e",{"Value":"entity"}]"#;
    let start = r#"
b0(v0: entity):
  v1: bool = Alive "v0"
  v2: bool = Const false
  v3: bool = Const true
  v4: bool = Select ["v1","v2","v3"]
  Check ["InvalidLocation","v4"] @"alive:0" f0
  v5: entity = Spawn @"spawn:0" f0
  Assume ["InvalidLocation","v4","Dominated"] @"alive:1" f0
  Ret []
"#;
    rejects(&shape(params, start), 0, "Dominated");
    accepts(
        params,
        &start.replace(r#""InvalidLocation","v4""#, r#""InvalidLocation","v1""#),
    );
    rejects(
        &shape(
            params,
            &start
                .replace(r#""InvalidLocation","v4""#, r#""InvalidLocation","v1""#)
                .replace(
                    r#"v5: entity = Spawn @"spawn:0" f0"#,
                    r#"Destroy "v0" @"destroy:0" f0"#,
                ),
        ),
        0,
        "Dominated",
    );
}

#[test]
fn world_effects_reset_facts_only_when_needed() {
    let start = r#"
b0(v0: inout "i32", v1: i32):
  v2: bool = Valid "v0"
  Check ["InvalidLocation","v2"] @"valid:0" f0
"#;
    let params = format!(r#"{PLACE},["x",{{"Value":"i32"}}]"#);
    let valid = r#"  v3: i32 = Load "v0"
  Ret []
"#;
    accepts(
        &params,
        &format!(
            r#"{start}  RawOp {{"raw":{{"op":"Mark","inputs":{{}}}},"outputs":[]}} @"raw:0" f0
{valid}"#
        ),
    );
    rejects(
        &shape(
            &params,
            &format!(
                r#"{start}  RawOp {{"raw":{{"op":{{"Write":["p","x"]}},"inputs":{{"p":["v0"],"x":["v1"]}}}},"outputs":[]}} @"raw:0" f0
{valid}"#
            ),
        ),
        0,
        "有效性事实",
    );

    for end in [
        r#"Call {"callee":"other","args":{},"state":null,"next":["b1",["v0"]]} @"call:0" f0"#,
        r#"Next {"lower":"other","window":{},"state":null,"next":["b1",["v0"]]} @"next:0" f0"#,
        r#"Yield {"state":{"resume":{"node":"resume","ordinal":0},"slots":{},"window":{"p":["v0"],"x":["v1"]},"result":null,"owner":null},"next":["b1",["v0"]]} @"yield:0" f0"#,
    ] {
        let body = format!(
            r#"{start}  {end}
b1(v4: inout "i32"):
  v5: i32 = Load "v4"
  Ret []
{OTHER}"#
        );
        let mut module = shape(&params, &body);
        if end.starts_with("Next") {
            module.functions.get_mut("main").unwrap().header.lower = Some("other".into());
        }
        rejects(&module, 1, "有效性事实");
    }
}

#[test]
fn loop_arguments_keep_their_own_witnesses() {
    let params = r#"["again",{"Value":"bool"}]"#;
    let body = r#"
b0(v0: bool):
  v1: i32 = Const 0
  v2: inout "i32" = Local ["v1"] @"first:0" f0
  Jump ["b1",["v2"]]
b1(v3: inout "i32"):
  v4: inout "i32" = Local ["v1"] @"local:0" f0
  v5: i32 = TakeLocal "v4" @"take:0" f0
  v6: i32 = Load "v3"
  Br ["v0",["b1",["v4"]],["b2",[]]]
b2():
  Ret []
"#;
    rejects(&shape(params, body), 1, "有效性事实");
    accepts(
        params,
        &body.replace(
            "b1(v3: inout \"i32\"):\n",
            r#"b1(v3: inout "i32"):
  v7: bool = Valid "v3"
  Check ["InvalidLocation","v7"] @"old:0" f0
"#,
        ),
    );
}

#[test]
fn dominated_and_guarded_proofs_must_cover_every_path() {
    let params = r#"["guard",{"Value":"bool"}],["test",{"Value":"bool"}]"#;
    let body = r#"
b0(v0: bool, v1: bool):
  Br ["v0",["b1",[]],["b2",[]]]
b1():
  Check ["Overflow","v1"] @"first:0" f0
  Jump ["b3",[]]
b2():
  Jump ["b3",[]]
b3():
  Assume ["Overflow","v1","Dominated"] @"second:0" f0
  Ret []
"#;
    rejects(&shape(params, body), 3, "Dominated");
    let guarded = |test, assume_block| {
        let assume = format!(r#"  Assume ["Overflow","{test}",{{"Guard":"v0"}}] @"guard:0" f0"#);
        format!(
            r#"
b0(v0: bool, v1: bool):
  Br ["v0",["b1",[]],["b2",[]]]
b1():
{}
  Ret []
b2():
{}
  Ret []
"#,
            if assume_block == 1 {
                assume.as_str()
            } else {
                ""
            },
            if assume_block == 2 {
                assume.as_str()
            } else {
                ""
            }
        )
    };
    accepts(params, &guarded("v0", 1));
    rejects(&shape(params, &guarded("v0", 2)), 2, "Guard");
    rejects(&shape(params, &guarded("v1", 1)), 1, "Guard");
}

#[test]
fn range_proofs_are_recomputed_from_incoming_values() {
    let params = r#"["which",{"Value":"bool"}]"#;
    let body = r#"
b0(v0: bool):
  v1: i32 = Const 7
  v2: i32 = Const 9
  Br ["v0",["b1",["v1"]],["b1",["v2"]]]
b1(v3: i32):
  v4: i32 = Const 4
  v5: i32, v6: bool = OvArith ["Mul","v3","v4"]
  Assume ["Overflow","v6","Range"] @"mul:0" f0
  Ret []
"#;
    accepts(params, body);
    rejects(
        &shape(params, &body.replace("Const 9", "Const 2147483647")),
        1,
        "Range",
    );
}

#[test]
fn structural_and_frozen_proofs_cannot_supply_unknown_facts() {
    let body = r#"
b0(v0: inout "i32"):
  v1: bool = Valid "v0"
  Assume ["InvalidLocation","v1","Structural"] @"read:0" f0
  Ret []
"#;
    rejects(&shape(PLACE, body), 0, "Structural");
    accepts(
        "",
        r#"
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: readonly "Pair" = BorrowRead "v0"
  v2: readonly "i32" = ProjField ["v1","x"]
  v3: bool = Valid "v2"
  Assume ["InvalidLocation","v3","Structural"] @"read:0" f0
  Ret []
"#,
    );
    let frozen = body.replace(r#""Structural""#, r#"{"Premise":{"Constant":"limit"}}"#);
    rejects(&shape(PLACE, &frozen), 0, "Premise");
    accepts(PLACE, &frozen.replace(r#"Valid "v0""#, "Const true"));
}

#[test]
fn array_edits_and_negative_index_require_exact_bounds() {
    let params = r#"["i",{"Value":"i32"}]"#;
    rejects(
        &shape(
            params,
            r#"
b0(v0: i32):
  v1: inout "Ints" = Resource "items"
  v2: i32 = Len "v1"
  v3: bool = Icmp ["Lt","v0","v2"]
  Check ["OutOfBounds","v3"] @"index:0" f0
  v4: inout "i32" = ProjIndex ["v1","v0"]
  Ret []
"#,
        ),
        0,
        "当前下标范围事实",
    );
    let insert_setup = r#"
b0():
  v0: inout "Ints" = Resource "items"
  v1: i32 = Const 0
  v2: u64 = Len "v0"
  v3: bool = IndexInBounds ["v1","v2",true]
  Check ["OutOfBounds","v3"] @"bounds:0" f0
"#;
    accepts(
        "",
        &format!("{insert_setup}  Insert [\"v0\",\"v1\",[\"v1\"]] @\"insert:0\" f0\n  Ret []"),
    );
    rejects(
        &shape(
            "",
            &format!("{insert_setup}  Erase [\"v0\",\"v1\"] @\"erase:0\" f0\n  Ret []"),
        ),
        0,
        "当前下标范围事实",
    );
    rejects(
        &shape(
            "",
            r#"
b0():
  v0: inout "Ints" = Resource "items"
  v1: i32 = Const 0
  Insert ["v0","v1",["v1"]] @"insert:0" f0
  Ret []
"#,
        ),
        0,
        "当前下标范围事实",
    );
}

#[test]
fn rem_overflow_check_and_saturated_div_do_not_exclude_signed_min_pair() {
    let params = r#"["a",{"Value":"i32"}],["b",{"Value":"i32"}]"#;
    rejects(
        &shape(
            params,
            r#"
b0(v0: i32, v1: i32):
  v2: i32 = Const 0
  v3: bool = Icmp ["Ne","v1","v2"]
  Check ["DivideZero","v3"] @"div:0" f0
  v4: i32, v5: bool = OvArith ["Rem","v0","v1"]
  Check ["Overflow","v5"] @"div:1" f0
  v6: i32 = Arith ["Rem","Wrap","v0","v1"]
  Ret []
"#,
        ),
        0,
        "排除 MIN/-1",
    );
    rejects(
        &shape(
            params,
            r#"
b0(v0: i32, v1: i32):
  v2: i32 = Const 0
  v3: bool = Icmp ["Ne","v1","v2"]
  Check ["DivideZero","v3"] @"div:0" f0
  v4: i32 = Arith ["Div","Saturate","v0","v1"]
  Ret []
"#,
        ),
        0,
        "排除 MIN/-1",
    );
}

#[test]
fn detach_invalidates_installation_and_local_fields_cannot_be_taken() {
    rejects(
        &shape(
            "",
            r#"
b0():
  v0: entity = Spawn @"spawn:0" f0
  v1: i32 = Const 1
  Attach ["v0","First",["v1"]] @"attach:0" f0
  v2: bool = Installed ["v0","First"]
  Check ["InvalidLocation","v2"] @"check:0" f0
  Detach ["v0","First"] @"detach:0" f0
  v3: inout "i32" = Component ["v0","First"]
  Ret []
"#,
        ),
        0,
        "组件安装事实",
    );
    rejects(
        &shape(
            "",
            r#"
b0():
  v0: i32 = Const 1
  v1: inout "Pair" = Local ["v0","v0"] @"local:0" f0
  v2: inout "i32" = ProjField ["v1","x"]
  v3: i32 = TakeLocal "v2" @"take:0" f0
  Ret []
"#,
        ),
        0,
        "有效整局部",
    );
}

#[test]
fn local_activations_follow_inline_and_layer_frames() {
    let module_with_frames = |body: &str| -> Module {
        format!(
            r#"{CONFIG}
func helper {{"header":{{"signature":{{"params":[],"result":"unit"}},"slots":{{}},"owner":null,"lower":"base"}},"frames":[{{"region":"helper","caller":null,"layer":false,"owner":null}}]}}
b0():
  Ret []
func base {{"header":{{"signature":{{"params":[],"result":"unit"}},"slots":{{}},"owner":null,"lower":null}},"frames":[{{"region":"base","caller":null,"layer":false,"owner":null}}]}}
b0():
  Ret []
func main {{"header":{{"signature":{{"params":[],"result":"unit"}},"slots":{{}},"owner":null,"lower":"base"}},"frames":[{{"region":"main","caller":null,"layer":false,"owner":null}},{{"region":"helper","caller":{{"frame":"f0","site":{{"node":"call","ordinal":0}}}},"layer":false,"owner":null}},{{"region":"base","caller":{{"frame":"f0","site":{{"node":"next","ordinal":0}}}},"layer":true,"owner":null}}]}}
{body}"#
        )
        .parse()
        .unwrap()
    };
    for good_frame in ["f0", "f2"] {
        let module = module_with_frames(&format!(
            r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  v2: i32 = TakeLocal "v1" @"take:0" {good_frame}
  Ret []
"#
        ));
        assert_eq!(verify(&module), Ok(()));
    }
    let cross_take = module_with_frames(
        r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  v2: i32 = TakeLocal "v1" @"take:0" f1
  Ret []
"#,
    );
    rejects(&cross_take, 0, "有效整局部");
    let reverse_cross = module_with_frames(
        r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f1
  v2: i32 = TakeLocal "v1" @"take:0" f0
  Ret []
"#,
    );
    rejects(&reverse_cross, 0, "有效整局部");
    let unframed_can_take = module_with_frames(
        r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  v2: bool = CanTakeLocal "v1"
  Assume ["InvalidLocation","v2","Structural"] @"take:0" f0
  Ret []
"#,
    );
    rejects(&unframed_can_take, 0, "Structural");
}

#[test]
fn distinct_locals_across_blocks_do_not_alias() {
    accepts(
        "",
        r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  Jump ["b1",[]]
b1():
  v2: inout "i32" = Local ["v0"] @"local:1" f0
  Jump ["b2",[]]
b2():
  v3: bool = Disjoint ["v1","v2"]
  Assume ["OverlappingInout","v3","Structural"] @"disjoint:0" f0
  v4: i32 = TakeLocal "v2" @"take:0" f0
  v5: i32 = Load "v1"
  Ret []
"#,
    );
}

#[test]
fn pure_checks_after_store_and_multi_edge_copies_keep_facts() {
    accepts(
        "",
        r#"
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: inout "i32" = ProjField ["v0","x"]
  v2: i32 = Load "v1"
  v3: i32 = Const 0
  Store ["v1",["v3"]] @"store:0" f0
  v4: bool = Icmp ["Ne","v2","v3"]
  Check ["DivideZero","v4"] @"check:0" f0
  Assume ["DivideZero","v4","Dominated"] @"assume:0" f0
  Br ["v4",["b1",[]],["b2",[]]]
b1():
  Assume ["DivideZero","v4",{"Guard":"v4"}] @"guard:0" f0
  Ret []
b2():
  Ret []
"#,
    );
    rejects(
        &shape(
            "",
            r#"
b0():
  v0: inout "Ints" = Resource "items"
  v1: u64 = Len "v0"
  v2: i32 = Const 0
  Push ["v0",["v2"]] @"push:0" f0
  v3: bool = IndexInBounds ["v2","v1",false]
  Check ["OutOfBounds","v3"] @"bounds:0" f0
  v4: inout "i32" = ProjIndex ["v0","v2"]
  Ret []
"#,
        ),
        0,
        "当前下标范围事实",
    );
    accepts(
        "",
        r#"
b0():
  v0: i32 = Const 1
  v1: inout "i32" = Local ["v0"] @"local:0" f0
  v2: readonly "i32" = BorrowRead "v1"
  Jump ["b1",["v2","v1"]]
b1(v3: readonly "i32", v4: inout "i32"):
  v5: i32 = Load "v3"
  v6: i32 = TakeLocal "v4" @"take:0" f0
  Ret []
"#,
    );
}

#[test]
fn evidence_kinds_and_loop_widening_are_enforced() {
    rejects(
        &shape(
            "",
            r#"
b0():
  v0: inout "Pair" = Resource "pairs"
  v1: bool = Valid "v0"
  Assume ["InvalidLocation","v1","Range"] @"read:0" f0
  Ret []
"#,
        ),
        0,
        "Range",
    );
    rejects(
        &shape(
            "",
            r#"
b0():
  v0: inout "Ints" = Resource "items"
  v1: i32 = Const 0
  v2: i32 = Const 1
  v3: u64 = Len "v0"
  v4: bool = IndexInBounds ["v1","v3",false]
  Check ["OutOfBounds","v4"] @"bounds:0" f0
  v5: bool = IndexInBounds ["v2","v3",false]
  Check ["OutOfBounds","v5"] @"bounds:1" f0
  v6: inout "i32" = ProjIndex ["v0","v1"]
  v7: inout "i32" = ProjIndex ["v0","v2"]
  v8: bool = Disjoint ["v6","v7"]
  Assume ["OverlappingInout","v8","Structural"] @"disjoint:0" f0
  Ret []
"#,
        ),
        0,
        "Structural",
    );
    rejects(
        &shape(
            r#"["go",{"Value":"bool"}]"#,
            r#"
b0(v0: bool):
  v1: i32 = Const 0
  v2: i32 = Const 1
  Jump ["b1",["v1"]]
b1(v3: i32):
  v4: i32, v5: bool = OvArith ["Add","v3","v2"]
  Assume ["Overflow","v5","Range"] @"add:0" f0
  Br ["v0",["b1",["v4"]],["b2",[]]]
b2():
  Ret []
"#,
        ),
        1,
        "Range",
    );
    accepts(
        r#"["n",{"Value":"u64"}],["flag",{"Value":"bool"}]"#,
        r#"
b0(v0: u64, v1: bool):
  v2: u64 = Const 1000
  v3: bool = Icmp ["Le","v0","v2"]
  v4: u64 = Const 0
  v5: u64 = Const 1
  Br ["v3",["b1",["v4"]],["b6",[]]]
b1(v6: u64):
  v7: bool = Icmp ["Lt","v6","v0"]
  Br ["v7",["b2",[]],["b6",[]]]
b2():
  Br ["v1",["b3",[]],["b4",[]]]
b3():
  Jump ["b5",[]]
b4():
  Jump ["b5",[]]
b5():
  v8: u64, v9: bool = OvArith ["Add","v6","v5"]
  Assume ["Overflow","v9",{"Guard":"v3"}] @"add:0" f0
  Jump ["b1",["v8"]]
b6():
  Ret []
"#,
    );
}

#[test]
fn recursive_record_store_does_not_overflow_and_expires_members() {
    let module: Module = r#"{"session":"rec","entry":"main","layouts":{"Node":{"Record":{"next":"Node","val":"i32"}},"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"node":["Node",{}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
func main {"header":{"signature":{"params":[],"result":"unit"},"slots":{},"owner":null,"lower":null},"frames":[{"region":"main","caller":null,"layer":false,"owner":null}]}
b0():
  v0: inout "Node" = Resource "node"
  v1: inout "Node" = ProjField ["v0","next"]
  v2: inout "i32" = ProjField ["v1","val"]
  v3: i32 = Load "v2"
  v4: i32 = Const 0
  v5: bool = Icmp ["Ne","v3","v4"]
  Check ["InvalidLocation","v5"] @"read:0" f0
  v6: opaque {"Value":"Node"} = Load "v0"
  Store ["v0",["v6"]] @"store:0" f0
  Assume ["InvalidLocation","v5","Dominated"] @"read:1" f0
  Ret []
"#
    .parse()
    .unwrap();
    rejects(&module, 0, "Dominated");
}

#[test]
fn non_structural_only_samples_pass_fact_verification() {
    for (name, source) in [
        ("scalar", include_str!("../samples/scalar.mid")),
        ("integers", include_str!("../samples/integers.mid")),
        ("loop", include_str!("../samples/loop.mid")),
        ("fix", include_str!("../samples/fix.mid")),
        ("float", include_str!("../samples/float.mid")),
        ("sum", include_str!("../samples/sum.mid")),
        ("index", include_str!("../samples/index.mid")),
        ("grid", include_str!("../samples/grid.mid")),
        ("record", include_str!("../samples/record.mid")),
        ("case", include_str!("../samples/case.mid")),
        ("map", include_str!("../samples/map.mid")),
        ("entity", include_str!("../samples/entity.mid")),
        ("outbox", include_str!("../samples/outbox.mid")),
        ("extern", include_str!("../samples/extern.mid")),
        ("meter", include_str!("../samples/meter.mid")),
        ("raw", include_str!("../samples/raw.mid")),
        ("cursor", include_str!("../samples/cursor.mid")),
        ("inline", include_str!("../samples/inline.mid")),
        ("yield", include_str!("../samples/yield.mid")),
        ("call", include_str!("../samples/call.mid")),
        ("layer", include_str!("../samples/layer.mid")),
    ] {
        let module: Module = source.parse().unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(verify(&module), Ok(()), "{name}");
    }
}

#[test]
fn loop_heads_reach_a_fixed_point_when_only_one_path_kills_the_carried_value() {
    // 累加值在一圈里读一个只在循环里能命名的位置，回到循环头时这个读变成不透明的读；
    // 只有较长的一条路径写这个位置。汇合块先只见短路径的入边，入口状态曾因此来回摆动、
    // 校验不终止。
    accepts(
        r#"["c",{"Value":"bool"}]"#,
        r#"
b0(v0: bool):
  v1: i32 = Const 0
  v2: inout "Pair" = Resource "pairs"
  Jump ["b1",["v1"]]
b1(v3: i32):
  v4: inout "i32" = ProjField ["v2","y"]
  v5: i32 = Load "v4"
  Br ["v0",["b2",[]],["b5",[]]]
b2():
  Store ["v4",["v1"]] @"store:0" f0
  Jump ["b3",[]]
b3():
  Jump ["b4",[]]
b4():
  Jump ["b6",[]]
b5():
  Jump ["b6",[]]
b6():
  Br ["v0",["b7",[]],["b8",[]]]
b7():
  v6: i32 = Arith ["Add","Wrap","v3","v5"]
  Jump ["b9",["v6"]]
b8():
  Jump ["b9",["v3"]]
b9(v7: i32):
  Br ["v0",["b1",["v7"]],["b10",[]]]
b10():
  Ret []
"#,
    );
}

#[test]
fn an_unreachable_branch_needs_no_proof() {
    // 值已知不小于 0，分支又要求它小于 0：这一侧走不到，不需要凭据；知道得多不该证得少。
    let body = r#"
b0(v0: i32):
  v1: i32 = Const 0
  v2: i32 = Const 1
  v3: bool = Icmp ["Lt","v0","v1"]
  Br ["v3",["b3",[]],["b1",[]]]
b1():
  v4: bool = Icmp ["Lt","v0","v1"]
  Br ["v4",["b2",[]],["b3",[]]]
b2():
  v5: i32, v6: bool = OvArith ["Add","v0","v2"]
  Assume ["Overflow","v6","Range"] @"add:0" f0
  Jump ["b3",[]]
b3():
  Ret []
"#;
    accepts(r#"["n",{"Value":"i32"}]"#, body);
    rejects(
        &shape(r#"["n",{"Value":"i32"}]"#, &body.replace(r#"v4: bool = Icmp ["Lt","v0","v1"]"#, r#"v4: bool = Icmp ["Ge","v0","v1"]"#)),
        2,
        "Range",
    );
}
