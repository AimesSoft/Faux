use faux_exec::ir::Program;
use faux_native::program::{lower_all_native, lower_shared, lower_static};

#[test]
fn sealed_resource_roots_use_dense_slots() {
    let program: Program = r#"{"session":"roots","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"unused":["i32",0],"used":["i32",7]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"base":{"Inout":"i32"},"result":{"Value":"i32"}},"lower":null,"owner":null}
root:0 - Resource ["base","used"]
read:0 ! Read ["result","base"]
end:0 - Return "result"
"#.parse().unwrap();
    let roots = ["main".into()];
    let bridges = |image: faux_native::program::Image| image.ll.lines()
        .filter(|line| line.contains("call i32 %a3("))
        .count();
    assert_eq!(bridges(lower_shared(&program, &roots, false).unwrap()),
        bridges(lower_all_native(&program, &roots).unwrap()) + 1);
}

fn calls(middle: &str) -> usize {
    let source = format!(
        r#"{{"session":"hot","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{"count":["i32",0]}},"components":{{}},"installed":[],"before_resume":null,"budget":8,"fuel":8}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"base":{{"Inout":"i32"}},"first":{{"Value":"i32"}},"second":{{"Value":"i32"}}}},"lower":null,"owner":null}}
root:0 - Resource ["base","count"]
first:0 ! Read ["first","base"]
{middle}
second:0 ! Read ["second","base"]
end:0 - Return "second"
"#
    );
    let program: Program = source.parse().unwrap();
    let image = lower_static(&program, &["main".into()], false).unwrap();
    image
        .ll
        .lines()
        .filter(|line| line.contains("call i32 @n6_hot(") && line.contains("ptr %a0, i64 0,"))
        .count()
}

#[test]
fn repeated_read_requires_unchanged_world() {
    assert_eq!(calls("pure:0 - Int [\"second\",2]"), 1);
    assert_eq!(calls("edit:0 ! Write [\"base\",\"first\"]"), 2);
}

#[test]
fn repeated_projection_retains_witness_only_on_pure_path() {
    let prefix = r#"{"session":"fields","entry":"main","layouts":{"i32":"I32","bool":"Bool","record":{"Record":{"x":"i32"}}},"resources":{"position":["record",{"x":7}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"base":{"Inout":"record"},"p":{"Inout":"i32"},"q":{"Inout":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"}},"lower":null,"owner":null}
root:0 - Resource ["base","position"]
first:0 ! Field ["p","base","x"]
read:0 ! Read ["a","p"]"#;
    let suffix =
        "again:0 ! Field [\"q\",\"base\",\"x\"]\nload:0 ! Read [\"b\",\"q\"]\nend:0 - Return \"b\"";
    for (middle, expected) in [
        ("step:0 ! Add [\"a\",\"a\",\"a\"]", 1),
        ("bind:0 - Resource [\"base\",\"position\"]", 2),
    ] {
        let program = format!("{prefix}\n{middle}\n{suffix}\n").parse().unwrap();
        let image = lower_static(&program, &["main".into()], false).unwrap();
        assert_eq!(
            image
                .ll
                .lines()
                .filter(|line| line.contains("call i32 @n6_hot(ptr %a0, i64 2,"))
                .count(),
            expected
        );
    }
}
