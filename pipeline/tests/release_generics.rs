#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

fn source(path: &str, text: &str) -> SourceFile {
    SourceFile {
        path: path.into(),
        text: text.into(),
        is_mod: false,
    }
}

#[test]
fn interface_generic_archive_executes_and_can_be_revised() {
    let inputs = faux::library::complete(vec![
        source("std/core.fox", include_str!("../../std/core.fox")),
        source("std/shell.fox", &support::fixture("std/shell.fox")),
        support::runner(),
        source(
            "host.fox",
            &support::fixture("conformance/functions/interface-generic/host.fox"),
        ),
    ]);
    let original = Release::compile(&inputs).unwrap();
    let restored = Release::decode(&original.encode().unwrap()).unwrap();
    let revised = restored
        .edit(&json!([{"revise":"t::score","body":"{ value.score()+1 }"}]))
        .unwrap();
    for (version, expected) in [(restored, 19), (revised, 20)] {
        let decoded = Release::decode(&version.encode().unwrap()).unwrap();
        assert_eq!(decoded.version(), version.version());
        let script = serde_json::from_value(json!({"frames":2})).unwrap();
        let mut instance = decoded.load(&script).unwrap();
        let mut frames = vec![];
        instance
            .run(&script, |snapshot| frames.push(snapshot))
            .unwrap();
        let last = frames.last().unwrap();
        assert_eq!(last["frame"], 2, "{last}");
        assert_eq!(last["resources"]["out"]["value"], expected, "{last}");
    }
}

const METHODS: &str = "module span : sim
interface Width { fn width(self: ref Self)->i32; fn start(self: ref Self)->i32 }
impl<const N:i32> Width for [i32; N] as fixed {
    fn width(self: ref Self)->i32 { N }
    fn start(self: ref Self)->i32 { self[0] }
}
fn size()->i32 { let data:[i32;2]=[4,5]; data.width()+data.start() }";

#[test]
fn ordinary_generic_revisions_run_without_a_schedule() {
    let text = format!(
        "{METHODS}
fn score<T: Width>(value: ref T) -> i32 {{ value.width()+value.start() }}
fn measure() -> i32 {{ let data:[i32;2]=[4,5]; score(&data) }}"
    );
    let initial = Release::compile(&[source("span.fox", &text)]).unwrap();
    let opened = Release::decode(&initial.encode().unwrap()).unwrap();
    let revised = opened
        .edit(&json!([{"revise":"span::score","body":"{ value.width()+value.start()+1 }"}]))
        .unwrap();
    for (version, expected) in [(opened, 6), (revised, 7)] {
        let decoded = Release::decode(&version.encode().unwrap()).unwrap();
        assert_eq!(decoded.version(), version.version());
        assert_eq!(
            decoded
                .instantiate()
                .unwrap()
                .invoke("span::measure", &[])
                .unwrap(),
            expected
        );
    }
}

#[test]
fn methods_only_share_the_declared_const_parameter_type() {
    let source = source("span.fox", METHODS);
    let original = Release::compile(std::slice::from_ref(&source)).unwrap();
    assert_eq!(
        original
            .instantiate()
            .unwrap()
            .invoke("span::size", &[])
            .unwrap(),
        6
    );
    let (_, file) = faux::parse_sources(&[source]).unwrap().pop().unwrap();
    let check = |file| {
        Release::from_syntax(
            vec![("span.fox".into(), serde_json::from_value(file).unwrap())],
            1,
        )
    };
    let data = json!(file);
    let ty = data["decls"][1]["kind"]["Impl"]["generics"][0][1].clone();
    for method in [2, 3] {
        assert_eq!(
            data["decls"][method]["kind"]["Routine"]["const_generics"][0][1],
            ty
        );
        let mut bad = data.clone();
        bad["decls"][method]["kind"]["Routine"]["const_generics"][0][1]["Named"]["path"] =
            json!(["bool"]);
        assert!(check(bad).err().unwrap().contains("常量形参"));
    }
    let mut duplicate = data.clone();
    duplicate["decls"][2]["kind"]["Routine"]["body"]["id"] = ty["Named"]["id"].clone();
    assert!(check(duplicate).err().unwrap().contains("节点号重复或越界"));
    let mut wrong_owner = data.clone();
    wrong_owner["decls"][3]["kind"]["Routine"]["implementation"] = json!("other");
    assert!(check(wrong_owner).err().unwrap().contains("实现方法"));
    let mut out_of_range = data;
    out_of_range["nodes"] = json!(1);
    assert!(
        check(out_of_range)
            .err()
            .unwrap()
            .contains("节点号重复或越界")
    );
}
