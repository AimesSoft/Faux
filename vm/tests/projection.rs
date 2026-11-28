use faux_exec::ir::Program;
use faux_vm::{compile, verify};

#[test]
fn linked_field_call_and_reinstall() {
    let source = r#"
{"session":"field-call","entry":"main","layouts":{"i32":"I32","bool":"Bool","pair":{"Record":{"a":"i32","b":"i32"}}},"resources":{},"components":{"Pair":"pair"},"installed":[[7,"Pair",{"a":10,"b":31}]],"before_resume":null,"budget":50,"fuel":50}
region main {"signature":{"params":[],"result":"i32"},"slots":{"row":{"Inout":"pair"},"first":{"Inout":"i32"},"second":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 ! Component ["row",7,"Pair"]
main:1 ! Field ["first","row","a"]
main:2 ! Field ["second","row","b"]
main:3 ! Call ["result","add",{"left":"first","right":"second"}]
main:6 - Return "result"
region add {"signature":{"params":[["left",{"Inout":"i32"}],["right",{"Inout":"i32"}]],"result":"i32"},"slots":{"lhs":{"Value":"i32"},"rhs":{"Value":"i32"},"row":{"Inout":"pair"},"old":{"Value":"pair"}},"owner":null,"lower":null}
add:0 ! Read ["lhs","left"]
add:1 ! Read ["rhs","right"]
add:2 ! Add ["lhs","lhs","rhs"]
add:3 ! Write ["left","lhs"]
add:4 ! Read ["rhs","left"]
add:5 - Return "rhs"
"#;
    let code = faux_vm::compile_text(source).unwrap();
    assert_eq!(code.batch::<true>(1).unwrap().1, 41);
    for (input, site) in [
        (source.replace("\"second\",\"row\",\"b\"", "\"second\",\"row\",\"a\""), "main:3"),
        (source.replace("add:3 ! Write", "swap:0 ! Component [\"row\",7,\"Pair\"]\nswap:1 ! Read [\"old\",\"row\"]\nswap:2 ! Detach [7,\"Pair\"]\nswap:3 ! Install [7,\"Pair\",\"old\"]\nadd:3 ! Write"), "add:3"),
    ] {
        let code = faux_vm::compile_text(&input).unwrap();
        let fault = code.batch::<true>(1).unwrap_err();
        assert_eq!(fault, code.batch::<false>(1).unwrap_err());
        assert_eq!(fault.site.to_string(), site);
    }
}

const SOURCE: &str = r#"
{"session":"projection","entry":"main","layouts":{"i32":"I32","i64":"I64","bool":"Bool","a":{"FixedArray":["i32",2]},"id":{"RegistryId":["chosen"]},"table":{"RegistryMap":["id","i32"]}},"resources":{"array":["a",[17,19]],"map":["table",{}],"key":["id","chosen"],"index":["i64",1]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"a"},"map":{"Inout":"table"},"key":{"Inout":"id"},"index":{"Inout":"i64"},"name":{"Value":"id"},"wide":{"Value":"i64"},"cell":{"ReadOnly":"i32"},"entry":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
start:0 - Resource ["array","array"]
start:1 - Resource ["index","index"]
start:2 ! Read ["wide","index"]
start:3 - ProbePlace ["cell","array",{"Index":"wide"},"missing:0"]
start:4 ! Read ["result","cell"]
start:5 - Resource ["map","map"]
start:6 - Resource ["key","key"]
start:7 ! Read ["name","key"]
start:8 ! Put ["map","name","result"]
start:9 ! Key ["entry","map","name"]
start:10 ! Read ["result","entry"]
start:11 ! Remove ["map","name"]
start:12 - Return "result"
missing:0 - Int ["result",23]
missing:1 - Return "result"
"#;

#[test]
fn fixed_array_and_registry_map() {
    for text in [
        SOURCE.to_owned(),
        SOURCE.replace("[\"i64\",1]", "[\"i64\",2147483648]"),
        SOURCE.replace(r#""RegistryId":["chosen"]"#, r#""RegistryId":["other","chosen"]"#)
            .replace(r#"["table",{}]"#, r#"["table",{"chosen":8,"other":31}]"#)
            .replace(r#"start:8 ! Put ["map","name","result"]"#, "start:8 - Mark"),
    ] {
        let source: Program = text.parse().unwrap();
        let code = compile(&source).unwrap();
        verify(&source, &code.bytes()).unwrap();
        let run = code.run_fast();
        assert_eq!((run.trace, run.status), source.run().unwrap());
    }
}

#[test]
fn narrow_pair_frame_fields_keep_sign_and_order() {
    let text = r#"
{"session":"pair","entry":"main","layouts":{"i32":"I32","bool":"Bool","i16":{"Number":{"Integer":{"bits":16,"signed":true,"overflow":"Check"}}},"pair":{"Record":{"left":"i16","right":"i16"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"lhs":{"Value":"i32"},"rhs":{"Value":"i32"},"low":{"Value":"i16"},"high":{"Value":"i16"},"value":{"Value":"pair"},"local":{"Inout":"pair"},"part":{"Inout":"i16"}},"owner":null,"lower":null}
start:0 - Int ["lhs",-32768]
start:1 - Int ["rhs",32767]
start:2 ! Convert ["low","lhs"]
start:3 ! Convert ["high","rhs"]
start:4 - PackRecord ["value",{"right":"high","left":"low"}]
start:5 - Local ["local","value"]
start:6 ! Field ["part","local","left"]
start:7 ! Read ["low","part"]
start:8 ! Convert ["lhs","low"]
start:9 - Return "lhs"
"#;
    for (field, expected) in [("left", -32768), ("right", 32767)] {
        let code = faux_vm::compile_text(&text.replace("\"local\",\"left\"", &format!("\"local\",\"{field}\""))).unwrap();
        assert_eq!(code.batch::<true>(1).unwrap().1, expected);
        assert_eq!(code.batch::<false>(1).unwrap().1, expected);
    }
}

#[test]
fn frame_case_reader() {
    let text = r#"
{"session":"case","entry":"main","layouts":{"i32":"I32","bool":"Bool","sum":{"Sum":{"left":"i32","right":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"v":{"Value":"sum"},"p":{"Inout":"sum"},"q":{"Inout":"i32"}},"owner":null,"lower":null}
start:0 - Int ["n",7]
start:1 - PackSum ["v","left","n"]
start:2 - Local ["p","v"]
start:3 ! Case ["q","p","left"]
start:4 ! Read ["n","q"]
start:5 - Return "n"
"#;
    let code = faux_vm::compile_text(text).unwrap();
    let (_, result, counts) = code.batch::<true>(1).unwrap();
    assert_eq!((result, counts[1]), (7, 0));
    let invalid = faux_vm::compile_text(&text.replace("\"p\",\"left\"", "\"p\",\"right\"")).unwrap();
    let fault = invalid.batch::<true>(1).unwrap_err();
    assert_eq!(fault.site.ordinal, 3);
    assert_eq!(fault, invalid.batch::<false>(1).unwrap_err());
}

#[test]
fn mutable_resource_is_not_constant() {
    let text = r#"
{"session":"fold","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"counter":["i32",3]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":20}
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"source":{"Inout":"i32"}},"owner":null,"lower":null}
invoke:0 ! Call ["value","update",{}]
main:1 - Resource ["source","counter"]
main:2 ! Read ["value","source"]
main:3 - Return "value"
region update {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"target":{"Inout":"i32"}},"owner":null,"lower":null}
update:0 - Resource ["target","counter"]
update:1 - Int ["value",9]
update:2 ! Write ["target","value"]
update:3 - Return "value"
"#;
    let code = faux_vm::compile_text(text).unwrap();
    assert_eq!(code.batch::<true>(1).unwrap().1, 9);
}
