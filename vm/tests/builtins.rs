use faux_exec::ir::Program;
use faux_vm::{compile, verify};

const SOURCE: &str = r#"
{"session":"builtins","entry":"main","layouts":{"bool":"Bool","i32":"I32","array":{"Array":"i32"},"unit":{"Record":{}},"maybe":{"Sum":{"some":"i32","none":"unit"}}},"resources":{"items":["array",[]]},"components":{},"installed":[],"before_resume":null,"budget":12,"fuel":12}
region main {"signature":{"params":[],"result":"i32"},"slots":{"items":{"Inout":"array"},"num":{"Value":"i32"},"result":{"Value":"i32"},"unit":{"Value":"unit"},"option":{"Value":"maybe"}},"owner":null,"lower":null}
body:0 - Resource ["items","items"]
body:1 - Int ["num",-6]
body:2 ! Builtin ["num","Abs",["num"],true]
body:5 ! Builtin ["unit","ArrayPush",["items","num"],true]
body:8 ! Builtin ["option","ArrayFirst",["items"],true]
body:11 ! Builtin ["result","ArrayLength",["items"],true]
body:14 ! Builtin ["option","ArrayPop",["items"],false]
body:15 - Return "result"
"#;

#[test]
fn collection_builtins_and_charge_sites() {
    for budget in 0..=5 {
        let source: Program = SOURCE
            .replace("\"budget\":12", &format!("\"budget\":{budget}"))
            .parse()
            .unwrap();
        let code = compile(&source).unwrap();
        verify(&source, &code.bytes()).unwrap();
        let expected = source.run().unwrap();
        let fast = code.run_fast();
        let safe = code.run_safe();
        assert_eq!((fast.trace, fast.status), expected);
        assert_eq!((safe.trace, safe.status), expected);
        assert_eq!(fast.failure, safe.failure);
    }
}
