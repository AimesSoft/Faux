use faux_exec::ir::Program;
use faux_mid::{
    build,
    eval::Differ,
    ir::{Module, Op},
    memory, narrow, promote, verify,
};

const HEAD: &str = r#"{"session":"narrow","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"Pair":{"Record":{"x":"i32","y":"i32"}},"Mode":{"Sum":{"off":"unit","on":"Pair"}},"Body":{"Record":{"at":"Pair","count":"i32","mode":"Mode"}}},"resources":{"body":["Body",{"at":{"x":3,"y":4},"count":5,"mode":{"on":{"x":6,"y":7}}}]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}"#;

/// `let b = body`，随后改掉资源，再按 `read` 从副本里取值返回；返回收窄前后各次读的叶数。
fn check(read: &str, slots: &str) -> (Vec<usize>, Vec<usize>) {
    let text = format!(
        r#"{HEAD}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"p":{{"Inout":"Body"}},"v":{{"Value":"Body"}},"b":{{"Inout":"Body"}},"n":{{"Value":"i32"}},"at":{{"Inout":"Pair"}},"to":{{"Inout":"i32"}},{slots}"r":{{"Value":"i32"}}}},"owner":null,"lower":null}}
main:0 - Resource ["p","body"]
main:1 ! Read ["v","p"]
main:2 - Local ["b","v"]
main:3 - Int ["n",9]
main:4 ! Field ["at","p","at"]
main:5 ! Field ["to","at","y"]
main:6 ! Write ["to","n"]
{read}
"#
    );
    let program: Program = text.parse().unwrap();
    let mut module = promote::run(&build::module(&program).unwrap()).unwrap().module;
    let before = loads(&module);
    narrow::run(&mut module);
    verify::verify(&module).unwrap_or_else(|errors| panic!("收窄后未通过校验：{errors:#?}"));
    let after = loads(&module);
    memory::eliminate(&mut module);
    verify::verify(&module).unwrap();
    Differ::new(&program, &module).unwrap().run_metered(64, 64).unwrap();
    (before, after)
}

fn loads(module: &Module) -> Vec<usize> {
    let body = module.functions["main"].blocks.iter().flat_map(|block| &block.body);
    body.filter(|inst| matches!(inst.op, Op::Load(_))).map(|inst| inst.results.len()).collect()
}

#[test]
fn only_the_used_fields_of_a_copied_record_are_read() {
    let (before, after) = check(
        r#"main:7 ! Field ["bat","b","at"]
main:8 ! Field ["by","bat","y"]
main:9 ! Read ["r","by"]
main:10 - Return "r""#,
        r#""bat":{"Inout":"Pair"},"by":{"Inout":"i32"},"#,
    );
    assert_eq!((before, after), (vec![6], vec![1]));
}

#[test]
fn a_sum_field_is_read_with_all_its_leaves() {
    let (before, after) = check(
        r#"main:7 ! Field ["m","b","mode"]
main:8 ! Case ["on","m","on"]
main:9 ! Field ["ox","on","x"]
main:10 ! Read ["r","ox"]
main:11 - Return "r""#,
        r#""m":{"Inout":"Mode"},"on":{"Inout":"Pair"},"ox":{"Inout":"i32"},"#,
    );
    assert_eq!((before, after), (vec![6], vec![3]));
}

#[test]
fn an_unused_copy_is_not_read() {
    let (before, after) = check(r#"main:7 - Return "n""#, "");
    assert_eq!((before, after), (vec![6], vec![]));
}
