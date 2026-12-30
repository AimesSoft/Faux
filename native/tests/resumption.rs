#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux_exec::{
    ir::Program,
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::program::{
    lower, lower_all_native,
    run::{Library, Session},
};
use std::{fs, process::Command};

fn compile(image: &faux_native::program::Image, name: &str) -> Library {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("generated/test-resume")
        .join(name);
    fs::create_dir_all(&directory).unwrap();
    let ir = directory.join("program.ll");
    let object = directory.join(format!("program.{}", std::env::consts::DLL_EXTENSION));
    fs::write(&ir, &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.args([
        "-O3",
        if cfg!(target_vendor = "apple") { "-dynamiclib" } else { "-shared" },
        "-Wno-override-module",
    ]);
    if cfg!(windows) {
        if cfg!(target_env = "msvc") {
            clang.arg("-rtlib=compiler-rt");
        }
        for index in image.symbols.values() {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
    } else {
        clang.arg("-fPIC");
    }
    assert!(
        clang
            .arg(ir)
            .arg("-o")
            .arg(&object)
            .status()
            .unwrap()
            .success()
    );
    unsafe { Library::open(&object).unwrap() }
}

#[test]
fn sealed_stack_places_keep_case_and_index_fault_sites() {
    for (name, tag, index) in [("valid", "a", 1), ("tag", "b", 1), ("index", "a", -1)] {
        let program: Program = format!(r#"
{{"session":"stack","entry":"main","layouts":{{"bool":"Bool","i32":"I32","record":{{"Record":{{"x":"i32"}}}},"choice":{{"Sum":{{"a":"i32","b":"i32"}}}},"array":{{"FixedArray":["i32",2]}}}},"resources":{{"input":["array",[8,13]],"output":["i32",0]}},"components":{{}},"installed":[],"before_resume":null,"budget":8,"fuel":8}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"result":{{"Value":"i32"}},"index":{{"Value":"i32"}},"record":{{"Value":"record"}},"record_place":{{"Inout":"record"}},"field":{{"Inout":"i32"}},"choice":{{"Value":"choice"}},"choice_place":{{"Inout":"choice"}},"payload":{{"Inout":"i32"}},"array_source":{{"Inout":"array"}},"array":{{"Value":"array"}},"array_place":{{"Inout":"array"}},"element":{{"Inout":"i32"}},"out":{{"Inout":"i32"}}}},"owner":null,"lower":null}}
literal:0 - Int ["result",7]
record:0 - PackRecord ["record",{{"x":"result"}}]
record_local:0 - Local ["record_place","record"]
field:0 ! Field ["field","record_place","x"]
read_field:0 ! Read ["result","field"]
choice:0 - PackSum ["choice","{tag}","result"]
choice_local:0 - Local ["choice_place","choice"]
case:0 ! Case ["payload","choice_place","a"]
read_case:0 ! Read ["result","payload"]
array_source:0 - Resource ["array_source","input"]
array_value:0 ! Read ["array","array_source"]
array_local:0 - Local ["array_place","array"]
index_value:0 - Int ["index",{index}]
index:0 ! Index ["element","array_place","index"]
before_change:0 ! Read ["index","element"]
sum:0 ! Add ["result","result","index"]
change:0 ! Write ["element","result"]
read_index:0 ! Read ["result","element"]
out:0 - Resource ["out","output"]
store:0 ! Write ["out","result"]
return:0 - Return "result"
"#).trim().parse().unwrap();
        let image = lower_all_native(&program, &["main".into()]).unwrap();
        assert_eq!(image.ll.matches("call i32 %a3(").count(), 2);
        let lib = compile(&image, &format!("stack-{name}"));
        let mut native = unsafe { Session::new(&program, &image, &lib).unwrap() };
        let mut oracle = Oracle::new(&program).unwrap();
        let expected = oracle.root("main", 0, false, FrameMeter { budget: 8, fuel: 8 }).unwrap();
        assert_eq!(native.root("main", 8, 8), expected);
        if name == "valid" {
            assert_eq!(native.resource("output"), 20);
        } else {
            assert!(expected.is_err());
        }
    }
}

fn compare(source: &str, name: &str, frames: usize) {
    let program: Program = source.parse().unwrap();
    let root = program.config.entry.clone();
    let image = lower(&program, std::slice::from_ref(&root)).unwrap();
    let library = compile(&image, name);
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let meter = || FrameMeter { budget: 8, fuel: 4 };
    assert_eq!(
        native.root(&root, 8, 4),
        oracle.root(&root, 0, false, meter()).unwrap()
    );
    assert_eq!(native.task_count(), oracle.task_count());
    for _ in 0..frames {
        assert_eq!(
            native.step(&[], vec![], 8, 4),
            oracle.step(&[], vec![], meter()).unwrap().map(|_| ())
        );
        assert_eq!(native.task_count(), oracle.task_count());
        assert_eq!(native.entities(), oracle.world.entity_snapshot());
    }
    assert_eq!(native.task_count(), 0);
    for key in program.config.resources.keys() {
        let place = faux_exec::model::Place {
            root: faux_exec::model::Root::Resource(key.clone()),
            path: vec![],
        };
        assert_eq!(native.resource(key), oracle.world.read(&place).unwrap());
    }
}

#[test]
fn layered_parent_after_two_yields() {
    let source=include_str!("../../exec/samples/default.exec").replace("main:0 - Return \"x\"", "main:0 - Resource [\"out\",\"count\"]\nmain:1 ! Write [\"out\",\"x\"]\nmain:2 - Return \"x\"").replacen("\"slots\":{", "\"slots\":{\"out\":{\"Inout\":\"i32\"},",1);
    compare(&source, "layer", 2);
}

#[test]
fn sparse_initial_births() {
    compare(include_str!("../../exec/samples/query.exec"), "query", 1);
}

#[test]
fn sealed_entity_query_option_stays_on_stack() {
    for (name, installed, comparison, tag) in [
        ("zero", r#"[[0,"HP",4]]"#, r#"{"some":0}"#, "some"),
        ("empty", "[]", r#"{"none":{}}"#, "none"),
        ("different", r#"[[8,"HP",4]]"#, r#"{"some":0}"#, "some"),
        ("bad-tag", r#"[[0,"HP",4]]"#, r#"{"some":0}"#, "none"),
    ] {
        let payload_ty = if tag == "some" { "entity" } else { "unit" };
        let program: Program = format!(r#"
{{"session":"query-stack","entry":"main","layouts":{{"i32":"I32","bool":"Bool","entity":"Entity","unit":{{"Record":{{}}}},"optional<entity>":{{"Sum":{{"none":"unit","some":"entity"}}}}}},"resources":{{"wanted":["optional<entity>",{comparison}]}},"components":{{"HP":"i32"}},"installed":{installed},"before_resume":null,"budget":8,"fuel":8}}
region main {{"signature":{{"params":[],"result":"bool"}},"slots":{{"cursor":{{"EntityCursor":["HP"]}},"row":{{"Value":"optional<entity>"}},"local":{{"Inout":"optional<entity>"}},"copy":{{"Value":"optional<entity>"}},"wanted_place":{{"Inout":"optional<entity>"}},"wanted_value":{{"Value":"optional<entity>"}},"equal":{{"Value":"bool"}},"payload":{{"Inout":"{payload_ty}"}}}},"owner":null,"lower":null}}
open:0 - OpenEntities ["cursor",["HP"]]
advance:0 - AdvanceEntity ["row","cursor"]
save:0 - Local ["local","row"]
copy:0 ! Read ["copy","local"]
wanted:0 - Resource ["wanted_place","wanted"]
wanted:1 ! Read ["wanted_value","wanted_place"]
equal:0 - Equal ["equal","copy","wanted_value",false]
branch:0 - Branch ["equal","project:7","done:0"]
project:7 ! Case ["payload","local","{tag}"]
done:0 - Return "equal"
"#).trim().parse().unwrap();
        let image = lower_all_native(&program, &["main".into()]).unwrap();
        assert_eq!(image.ll.matches("call i32 %a3(").count(), 3);
        let library = compile(&image, &format!("stack-query-{name}"));
        let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
        let mut oracle = Oracle::new(&program).unwrap();
        let expected = oracle.root("main", 0, false, FrameMeter { budget: 8, fuel: 8 }).unwrap();
        assert_eq!(native.root("main", 8, 8), expected);
    }
}

#[test]
fn array_builtins_preserve_values_and_edit_order() {
    let source = r#"
{"session":"array","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"item":{"Record":{"n":"i32"}},"items":{"Array":"item"},"maybe":{"Sum":{"none":"unit","some":"item"}}},"resources":{"xs":["items",[{"n":3}]],"first":["maybe",{"none":{}}],"last":["maybe",{"none":{}}],"empty":["maybe",{"some":{"n":9}}],"found":["bool",false],"len":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"xs":{"Inout":"items"},"first":{"Inout":"maybe"},"last":{"Inout":"maybe"},"empty":{"Inout":"maybe"},"found":{"Inout":"bool"},"len":{"Inout":"i32"},"value":{"Value":"item"},"number":{"Value":"i32"},"optional":{"Value":"maybe"},"boolean":{"Value":"bool"},"unit":{"Value":"unit"}},"owner":null,"lower":null}
work:0 - Resource ["xs","xs"]
work:1 - Resource ["first","first"]
work:2 - Resource ["last","last"]
work:3 - Resource ["found","found"]
work:4 - Resource ["len","len"]
work:5 - Resource ["empty","empty"]
first:0 ! Builtin ["optional","ArrayFirst",["xs"],true]
work:7 ! Write ["first","optional"]
work:8 - Int ["number",5]
work:9 - PackRecord ["value",{"n":"number"}]
push:0 ! Builtin ["unit","ArrayPush",["xs","value"],true]
contains:0 ! Builtin ["boolean","ArrayContains",["xs","value"],true]
work:12 ! Write ["found","boolean"]
len:0 ! Builtin ["number","ArrayLength",["xs"],true]
work:14 ! Write ["len","number"]
pop:0 ! Builtin ["optional","ArrayPop",["xs"],true]
work:16 ! Write ["last","optional"]
clear:0 ! Builtin ["unit","ArrayClear",["xs"],true]
empty:0 ! Builtin ["optional","ArrayPop",["xs"],true]
work:19 ! Write ["empty","optional"]
work:20 - Return "number"
"#;
    compare(source, "typed-array-builtins", 1);
}

#[test]
fn registry_words_and_map_keys_use_the_entry_domain() {
    let source = r#"
{"session":"registry","entry":"main","layouts":{"i32":"I32","bool":"Bool","id":{"RegistryId":["alpha","same"]},"record":{"Record":{"same":"id"}},"table":{"RegistryMap":["id","i32"]}},"resources":{"same":["record",{"same":"same"}],"map":["table",{"alpha":8,"same":9}]},"components":{"same":"record"},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"base":{"Inout":"record"},"field":{"Inout":"id"},"key":{"Value":"id"},"map":{"Inout":"table"},"cell":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
start:0 - Resource ["base","same"]
start:1 ! Field ["field","base","same"]
start:2 ! Read ["key","field"]
start:3 - Resource ["map","map"]
start:4 ! Key ["cell","map","key"]
start:5 ! Read ["result","cell"]
start:6 ! Remove ["map","key"]
start:7 - Return "result"
"#;
    compare(source, "registry-domains", 1);
}

#[test]
fn merged_adds_fault_at_second_notification() {
    use faux_exec::{ir::Op, model::{Fault, Place, Root}};
    use serde_json::json;

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("generated/test-resume/merged-adds/artifacts");
    let sources = [
        ("host", "module host : sim; use std.game.*\nphase p\nstruct OutState { n: i32 }; var out: OutState = default\nfn amount() -> i32 { 2 }\nsystem s in p { out.n = 9; out.n = amount() }"),
        ("first", "module first : sim\nuse host.*\npatch extra on amount { add 3 }"),
        ("second", "module second : sim\nuse host.*\npatch extra on amount { add 5 }"),
    ];
    let mut inputs = vec![support::runner()];
    inputs.extend(sources.iter().enumerate().map(|(index, (name, text))| faux::SourceFile {
        path: format!("{name}.fox"), text: (*text).into(), is_mod: index != 0,
    }));
    faux::emit::write(&inputs, &dir).unwrap();
    let artifacts = sources.iter().map(|(name, _)| {
        faux::core::decode(&fs::read_to_string(dir.join(format!("{name}.json"))).unwrap()).unwrap()
    }).collect();
    let script = serde_json::from_value(json!({"frames": 1})).unwrap();
    let program = faux_pipeline::load_modules(artifacts, 1, &script).unwrap().program;
    let charges = program.regions["host::amount"].steps.iter().filter_map(|step| {
        if let Op::Charge(site) = &step.op {
            assert_eq!(site, &step.site);
            Some(site.clone())
        } else {
            None
        }
    }).collect::<Vec<_>>();
    assert_eq!(charges.len(), 2);
    assert!(charges[0].node.contains("first::extra"));
    assert!(charges[1].node.contains("second::extra"));
    let systems = ["host::s".into()];
    let image = lower(&program, &systems).unwrap();
    assert!(image.symbols.contains_key("host::amount"));
    let library = compile(&image, "merged-adds");
    for (budget, fuel, kind) in [(8, 1, Fault::FuelExhausted), (2, 1, Fault::Abandoned)] {
        let mut oracle = Oracle::new(&program).unwrap();
        let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
        let expected = oracle.step(&systems, vec![], FrameMeter { budget, fuel }).unwrap().unwrap_err();
        let actual = native.step(&systems, vec![], budget, fuel).unwrap_err();
        assert_eq!(actual, expected);
        assert_eq!(actual.kind, kind);
        assert_eq!(actual.site, charges[1]);
        let place = Place { root: Root::Resource("host::out".into()), path: vec![] };
        assert_eq!(native.resource("host::out"), oracle.world.read(&place).unwrap());
        assert_eq!(native.resource("host::out")["n"], 0);
    }
}

#[test]
fn private_local_requires_no_borrowers() {
    let config = include_str!("../probe/shared.exec").lines().next().unwrap();
    for borrowed in [false, true] {
        let get = if borrowed {
            r#"call:0 ! Call ["value","load",{"arg":"place"}]"#
        } else {
            r#"read:0 ! Read ["value","place"]"#
        };
        let source = format!(
            r#"{config}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"place":{{"Inout":"i32"}},"value":{{"Value":"i32"}}}},"owner":null,"lower":null}}
one:0 - Int ["value",1]
bind:0 - Local ["place","value"]
{get}
end:0 - Return "value"
region load {{"signature":{{"params":[["arg",{{"Inout":"i32"}}]],"result":"i32"}},"slots":{{"value":{{"Value":"i32"}}}},"owner":null,"lower":null}}
get:0 ! Read ["value","arg"]
return:0 - Return "value"
"#
        );
        let program: Program = source.parse().unwrap();
        let image = faux_native::program::lower_static(&program, &["main".into()], false).unwrap();
        let symbol = format!("@region{}(", image.symbols["main"]);
        let body = image
            .ll
            .split_once(&symbol)
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        assert_eq!(body.contains("call i32 @n6_world"), borrowed);
    }
}

#[test]
fn queued_location_contract() {
    for kind in ["Inout", "ReadOnly"] {
        for queue in [
            r#"Start ["queued",{"arg":"place"}]"#,
            r#"Schedule ["queued",{"arg":"place"},"delay"]"#,
        ] {
            let source = format!(
                r#"{{"session":"queue","entry":"main","layouts":{{"i32":"I32","bool":"Bool"}},"resources":{{"cell":["i32",0]}},"components":{{}},"installed":[],"budget":8,"fuel":4}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"place":{{"Inout":"i32"}},"delay":{{"Value":"i32"}}}},"owner":null,"lower":null}}
cell:0 - Resource ["place","cell"]
delay:0 - Int ["delay",1]
send:0 ! {queue}
end:0 - Return "delay"
region queued {{"signature":{{"params":[["arg",{{"{kind}":"i32"}}]],"result":"i32"}},"slots":{{"value":{{"Value":"i32"}}}},"owner":null,"lower":null}}
read:0 ! Read ["value","arg"]
return:0 - Return "value"
"#
            );
            let program: Program = source.parse().unwrap();
            assert_eq!(
                program.check().unwrap_err(),
                "区域 main：排队只能保存值参数"
            );
            assert_eq!(
                lower(&program, &["main".into()]).err().unwrap(),
                "区域 main：排队只能保存值参数"
            );
        }
    }
}

#[test]
fn private_field_preserves_alias_on_write() {
    for (case, change, expected) in [
        ("private-record", "", 3),
        ("replace-record", "write:0 ! Write [\"p\",\"other\"]", 9),
        ("write-field", "write:0 ! Write [\"field\",\"nine\"]", 9),
    ] {
        let source = format!(
            r#"{{"session":"field","entry":"main","layouts":{{"bool":"Bool","i32":"I32","rec":{{"Record":{{"x":"i32"}}}}}},"resources":{{"output":["i32",0]}},"components":{{}},"installed":[],"before_resume":null,"budget":8,"fuel":8}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"three":{{"Value":"i32"}},"nine":{{"Value":"i32"}},"record":{{"Value":"rec"}},"other":{{"Value":"rec"}},"p":{{"Inout":"rec"}},"field":{{"Inout":"i32"}},"output_slot":{{"Inout":"i32"}},"result":{{"Value":"i32"}}}},"owner":null,"lower":null}}
three:0 - Int ["three",3]
nine:0 - Int ["nine",9]
first:0 - PackRecord ["record",{{"x":"three"}}]
second:0 - PackRecord ["other",{{"x":"nine"}}]
local:0 - Local ["p","record"]
project:0 ! Field ["field","p","x"]
{change}
read:0 ! Read ["result","field"]
output:0 - Resource ["output_slot","output"]
store:0 ! Write ["output_slot","result"]
end:0 - Return "result"
"#
        );
        let program: Program = source.parse().unwrap();
        let image = lower(&program, &["main".into()]).unwrap();
        let lib = compile(&image, case);
        let mut native = unsafe { Session::new(&program, &image, &lib).unwrap() };
        let mut oracle = Oracle::new(&program).unwrap();
        let reference = oracle
            .root("main", 0, false, FrameMeter { budget: 8, fuel: 8 })
            .unwrap();
        assert!(reference.is_ok());
        assert_eq!(native.root("main", 8, 8), reference);
        assert_eq!(native.resource("output"), serde_json::json!(expected));
    }
}

#[test]
fn stale_immediate_field_faults_at_projection() {
    let source = r#"{"session":"stale-field","entry":"main","layouts":{"i32":"I32","bool":"Bool","record":{"Record":{"x":"i32"}}},"resources":{},"components":{"pos":"record"},"installed":[[7,"pos",{"x":10}]],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"base":{"Inout":"record"},"field":{"Inout":"i32"},"result":{"Value":"i32"}},"lower":null,"owner":null}
get:0 ! Component ["base",7,"pos"]
drop:0 ! Detach [7,"pos"]
field:2 ! Field ["field","base","x"]
read:5 ! Read ["result","field"]
done:0 - Return "result"
"#;
    let program: Program = source.parse().unwrap();
    let image = lower(&program, &["main".into()]).unwrap();
    let lib = compile(&image, "stale-immediate");
    let mut native = unsafe { Session::new(&program, &image, &lib).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let expected = oracle
        .root("main", 0, false, FrameMeter { budget: 8, fuel: 8 })
        .unwrap()
        .unwrap_err();
    assert_eq!(expected.site.ordinal, 2);
    assert_eq!(native.root("main", 8, 8), Err(expected));
}

#[test]
fn interpreted_task_shares_transaction() {
    let program: Program = include_str!("../probe/shared.exec").parse().unwrap();
    let image = lower(&program, &["main".into(), "system".into()]).unwrap();
    assert!(!image.symbols.contains_key("worker"));
    let library = compile(&image, "shared");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let meter = |budget, fuel| FrameMeter { budget, fuel };
    native.root("main", 8, 8).unwrap();
    oracle.root("main", 0, false, meter(8, 8)).unwrap().unwrap();
    for (budget, fuel, expected) in [
        (0, 8, Some(faux_exec::model::Fault::Abandoned)),
        (8, 0, Some(faux_exec::model::Fault::FuelExhausted)),
        (8, 8, None),
    ] {
        let roots = ["system".into()];
        let actual = native.step(&roots, vec![], budget, fuel);
        assert_eq!(
            actual,
            oracle
                .step(&roots, vec![], meter(budget, fuel))
                .unwrap()
                .map(|_| ())
        );
        assert_eq!(
            actual.as_ref().err().map(|fault| fault.kind.clone()),
            expected
        );
        assert_eq!(native.frame(), oracle.frame);
        assert_eq!(native.task_count(), oracle.task_count());
        assert_eq!(
            native.resource("counter"),
            serde_json::json!(if expected.is_some() { 0 } else { 21 })
        );
    }
    assert_eq!(
        native.step(&[], vec![], 8, 8),
        oracle.step(&[], vec![], meter(8, 8)).unwrap().map(|_| ())
    );
    assert_eq!(native.task_count(), 0);
    assert_eq!(native.interpreted_segments, 4);
}

#[test]
fn install_without_entity_contract_gap() {
    let source = include_str!("../../exec/samples/query.exec");
    let (config, _) = source.split_once('\n').unwrap();
    let program: Program = format!("{config}\nregion main {{\"signature\":{{\"params\":[],\"result\":\"i32\"}},\"slots\":{{\"v\":{{\"Value\":\"i32\"}}}},\"owner\":null,\"lower\":null}}\nseed:0 - Int [\"v\",1]\nmissing:0 ! Install [99,\"HP\",\"v\"]\nend:0 - Return \"v\"\n").parse().unwrap();
    program.check().unwrap();
    let mut oracle = Oracle::new(&program).unwrap();
    oracle
        .root("main", 0, false, FrameMeter { budget: 8, fuel: 4 })
        .unwrap()
        .unwrap();
    assert!(oracle.world.component(99, "HP").is_ok());
    assert!(!oracle.world.entity_snapshot().contains_key(&99));
    let mut world = faux_runtime::Fast::default();
    assert_eq!(
        world.install(99, 1, &faux_runtime::Value::Word(1)),
        Err(faux_runtime::Fault::InvalidLocation)
    );
}
