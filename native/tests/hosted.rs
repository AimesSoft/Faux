#![recursion_limit = "256"]
#[path = "../../compiler/tests/support/mod.rs"]
mod support;

use faux_exec::{ir::Program, reference::{FrameMeter, Session as Oracle}};
use faux_native::program::{Image, lower_all_native_hosted, run::{Library, Session}};
use std::{fs, path::PathBuf, process::Command};

#[test]
fn sealed_roots_do_not_receive_or_replace_committed_frame_inputs() {
    use faux::SourceFile;
    use faux_exec::reference::Event;
    use serde_json::json;

    let sources = [
        support::runner(),
        SourceFile { path: "sensor.fox".into(), is_mod: false, text: "module sensor : sim
            use std.game.*
            phase ingest
            struct Reading { value: i32 }
            var seen: i32 = 0
            system capture in ingest {
                seen = 0
                for row in inputs::<Reading>() { seen += row.value }
            }".into() },
        SourceFile { path: "report.fox".into(), is_mod: false, text: "module report : view
            use std.game.*
            use sensor.*
            extern fn display(value: i32)
            system show in ingest {
                for row in inputs::<Reading>() { display(row.value) }
            }
            system broken in ingest { display(1 / seen) }".into() },
    ];
    let script = serde_json::from_value(json!({"frames":1})).unwrap();
    let program = faux_pipeline::load_modules(faux::emit_artifacts(&sources).unwrap(), sources.len(), &script).unwrap().program;
    let roots = ["sensor::capture", "report::show", "report::broken"].map(String::from);
    let steps = [roots[0].clone(), roots[0].clone()];
    let inputs = [Event { layout: "sensor::Reading".into(), value: json!({"value":17}) }];
    for hosted in [true, false] {
        let image = if hosted {
            lower_all_native_hosted(&program, &roots, &roots).unwrap()
        } else {
            faux_native::program::lower_all_native(&program, &roots).unwrap()
        };
        let (library, dir) = compile(&image, "input");
        let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
        let prepared = native.prepare_inputs(&inputs);
        for predecode in [true, false] {
            if predecode {
                native.step_prepared(&steps, &prepared, 2048, 2048).unwrap();
            } else {
                native.step_borrowed(&steps, &inputs, 2048, 2048).unwrap();
            }
            assert_eq!(native.resource("sensor::seen"), 17);
            native.root(&roots[0], 2048, 2048).unwrap();
            assert_eq!(native.resource("sensor::seen"), 0);
            assert!(native.root(&roots[2], 2048, 2048).is_err());
            let failures = native.views(&roots[1..], 2048, 2048);
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0].segment, 3);
            let requests = native.take_host_requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].args, [faux_runtime::Value::Word(17)]);
        }
        drop(native);
        drop(library);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn hosted_inner_fault_rolls_back_inline_write() {
    let program: Program = r#"{"session":"native.hosted","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"counter":["i32",0],"empty":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region child {"signature":{"params":[],"result":"unit"},"slots":{"place":{"Inout":"unit"},"result":{"Value":"unit"}},"owner":null,"lower":null}
inner:0 ! Charge {"node":"inner","ordinal":0}
inner:1 - Resource ["place","empty"]
inner:2 ! Read ["result","place"]
inner:3 - Return "result"
region main {"signature":{"params":[],"result":"unit"},"slots":{"counter":{"Inout":"i32"},"value":{"Value":"i32"},"result":{"Value":"unit"}},"owner":null,"lower":null}
outer:0 - Resource ["counter","counter"]
outer:1 - Int ["value",7]
outer:2 ! Write ["counter","value"]
outer:3 ! Call ["result","child",{}]
outer:6 - Return "result"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "rollback");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let expected = oracle.step(&roots, vec![], FrameMeter { budget: 8, fuel: 0 }).unwrap().unwrap_err();
    let got = native.step(&roots, vec![], 8, 0).unwrap_err();
    assert_eq!(got, expected);
    assert_eq!(got.site.to_string(), "inner:0");
    assert_eq!(native.resource("counter"), serde_json::json!(0));
    assert_eq!(native.frame(), 0);
    native.step(&roots, vec![], 8, 4).unwrap();
    assert_eq!(native.resource("counter"), serde_json::json!(7));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_scalars_are_c_scalars() {
    let program: Program = r#"{"session":"native.scalar","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"value":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"place":{"Inout":"i32"},"left":{"Value":"i32"},"right":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
s:0 - Resource ["place","value"]
s:1 - Int ["left",20]
s:2 - Int ["right",22]
s:3 ! Numeric ["sum","Add","left","right"]
s:4 ! Write ["place","sum"]
s:5 - Return "sum"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("uint64_t ssa"), "优化形标量应直接使用 C 标量");
    assert!(!source.contains("N6_HOST(21,"), "普通标量区域不应走区域内调用桥");
    let (library, dir) = compile(&image, "scalar");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 16, fuel: 16 }).unwrap().unwrap();
    native.step(&roots, vec![], 16, 16).unwrap();
    assert_eq!(native.resource("value"), serde_json::json!(42));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_float_constants_keep_their_bits() {
    let program: Program = r#"{"session":"native.float_constants","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"f32":{"Number":"F32"},"f64":{"Number":"F64"}},"resources":{"single":["f32",0],"double":["f64",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"unit"},"slots":{"single_place":{"Inout":"f32"},"single":{"Value":"f32"},"double_place":{"Inout":"f64"},"double":{"Value":"f64"},"unit_place":{"Inout":"unit"},"result":{"Value":"unit"}},"owner":null,"lower":null}
s:0 - Resource ["single_place","single"]
s:1 - Const ["single",1065353216]
s:2 ! Write ["single_place","single"]
s:3 - Resource ["double_place","double"]
s:4 - Const ["double",4611686018427387904]
s:5 ! Write ["double_place","double"]
s:6 - Resource ["unit_place","unit"]
s:7 ! Read ["result","unit_place"]
s:8 - Return "result"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("= 1065353216;"), "f32 常量应保留原始位模式");
    assert!(source.contains("= 4611686018427387904;"), "f64 常量应保留原始位模式");
    let (library, dir) = compile(&image, "float-constants");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 16, fuel: 16 }).unwrap().unwrap();
    native.step(&roots, vec![], 16, 16).unwrap();
    assert_eq!(native.resource("single"), serde_json::json!(1065353216));
    assert_eq!(native.resource("double"), serde_json::json!(4611686018427387904u64));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_checked_and_wrapping_shifts_match_exec() {
    let program: Program = r#"{"session":"native.shifts","entry":"checked","layouts":{"bool":"Bool","i32":"I32","i32_wrap":{"Number":{"Integer":{"bits":32,"signed":true,"overflow":"Wrap"}}},"fix":{"Number":"Fix"},"unit":{"Record":{}}},"resources":{"out":["i32",0],"wrapped":["i32_wrap",0],"fixed":["fix",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region checked {"signature":{"params":[],"result":"unit"},"slots":{"op":{"Inout":"i32"},"wp":{"Inout":"i32_wrap"},"up":{"Inout":"unit"},"left":{"Value":"i32"},"count":{"Value":"i32"},"value":{"Value":"i32"},"wleft":{"Value":"i32_wrap"},"wcount":{"Value":"i32_wrap"},"wvalue":{"Value":"i32_wrap"},"u":{"Value":"unit"}},"owner":null,"lower":null}
c:0 - Resource ["op","out"]
c:1 - Int ["left",1]
c:2 - Int ["count",3]
c:3 ! Numeric ["value","Shl","left","count"]
c:4 ! Write ["op","value"]
c:5 - Resource ["wp","wrapped"]
c:6 - Const ["wleft",1]
c:7 - Const ["wcount",32]
c:8 ! Numeric ["wvalue","Shl","wleft","wcount"]
c:9 ! Write ["wp","wvalue"]
c:10 - Resource ["up","unit"]
c:11 ! Read ["u","up"]
c:12 - Return "u"
region overflow {"signature":{"params":[],"result":"unit"},"slots":{"op":{"Inout":"i32"},"left":{"Value":"i32"},"count":{"Value":"i32"},"value":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
o:0 - Resource ["op","out"]
o:1 - Int ["left",1]
o:2 - Int ["count",31]
o:3 ! Numeric ["value","Shl","left","count"]
o:4 - Const ["u",{}]
o:5 - Return "u"
region fix_rem {"signature":{"params":[],"result":"unit"},"slots":{"fp":{"Inout":"fix"},"left":{"Value":"fix"},"right":{"Value":"fix"},"value":{"Value":"fix"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
f:0 - Resource ["fp","fixed"]
f:1 - Const ["left",-9223372036854775808]
f:2 - Const ["right",-1]
f:3 ! Numeric ["value","Rem","left","right"]
f:4 ! Write ["fp","value"]
f:5 - Resource ["up","unit"]
f:6 ! Read ["u","up"]
f:7 - Return "u"
"#.parse().unwrap();
    let roots = ["checked".into(), "overflow".into(), "fix_rem".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "shifts");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&["checked".into()], vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().unwrap();
    native.step(&["checked".into()], vec![], 64, 64).unwrap();
    assert_eq!(native.resource("out"), serde_json::json!(8));
    assert_eq!(native.resource("wrapped"), serde_json::json!(0));
    oracle.step(&["fix_rem".into()], vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().unwrap();
    native.step(&["fix_rem".into()], vec![], 64, 64).unwrap();
    assert_eq!(native.resource("fixed"), serde_json::json!(0));
    let expected = oracle.step(&["overflow".into()], vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().unwrap_err();
    let got = native.step(&["overflow".into()], vec![], 64, 64).unwrap_err();
    assert_eq!(got, expected);
    assert_eq!((got.kind, got.site.to_string()), (faux_exec::model::Fault::Overflow, "o:3".into()));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_float_to_integer_saturation_matches_exec() {
    let program: Program = r#"{"session":"native.float_saturation","entry":"main","layouts":{"bool":"Bool","i32":"I32","f64":{"Number":"F64"},"i32_sat":{"Number":{"Integer":{"bits":32,"signed":true,"overflow":"Saturate"}}},"i64_sat":{"Number":{"Integer":{"bits":64,"signed":true,"overflow":"Saturate"}}},"u8_sat":{"Number":{"Integer":{"bits":8,"signed":false,"overflow":"Saturate"}}},"unit":{"Record":{}}},"resources":{"positive":["f64",9218868437227405311],"negative":["f64",18442240474082181119],"i32_hi":["i32_sat",0],"i32_lo":["i32_sat",0],"i64_hi":["i64_sat",0],"i64_lo":["i64_sat",0],"u8_hi":["u8_sat",0],"u8_lo":["u8_sat",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":128,"fuel":128}
region main {"signature":{"params":[],"result":"unit"},"slots":{"pp":{"Inout":"f64"},"np":{"Inout":"f64"},"p":{"Value":"f64"},"n":{"Value":"f64"},"i32h":{"Value":"i32_sat"},"i32l":{"Value":"i32_sat"},"i64h":{"Value":"i64_sat"},"i64l":{"Value":"i64_sat"},"u8h":{"Value":"u8_sat"},"u8l":{"Value":"u8_sat"},"i32hp":{"Inout":"i32_sat"},"i32lp":{"Inout":"i32_sat"},"i64hp":{"Inout":"i64_sat"},"i64lp":{"Inout":"i64_sat"},"u8hp":{"Inout":"u8_sat"},"u8lp":{"Inout":"u8_sat"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
s:0 - Resource ["pp","positive"]
s:1 ! Read ["p","pp"]
s:2 - Resource ["np","negative"]
s:3 ! Read ["n","np"]
s:4 ! Convert ["i32h","p"]
s:5 ! Convert ["i32l","n"]
s:6 ! Convert ["i64h","p"]
s:7 ! Convert ["i64l","n"]
s:8 ! Convert ["u8h","p"]
s:9 ! Convert ["u8l","n"]
s:10 - Resource ["i32hp","i32_hi"]
s:11 ! Write ["i32hp","i32h"]
s:12 - Resource ["i32lp","i32_lo"]
s:13 ! Write ["i32lp","i32l"]
s:14 - Resource ["i64hp","i64_hi"]
s:15 ! Write ["i64hp","i64h"]
s:16 - Resource ["i64lp","i64_lo"]
s:17 ! Write ["i64lp","i64l"]
s:18 - Resource ["u8hp","u8_hi"]
s:19 ! Write ["u8hp","u8h"]
s:20 - Resource ["u8lp","u8_lo"]
s:21 ! Write ["u8lp","u8l"]
s:22 - Resource ["up","unit"]
s:23 ! Read ["u","up"]
s:24 - Return "u"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "float-saturation");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 128, fuel: 128 }).unwrap().unwrap();
    native.step(&roots, vec![], 128, 128).unwrap();
    for name in ["i32_hi", "i32_lo", "i64_hi", "i64_lo", "u8_hi", "u8_lo"] {
        let expected = oracle.world.read(&faux_exec::model::Place {
            root: faux_exec::model::Root::Resource(name.into()), path: vec![],
        }).unwrap();
        assert_eq!(native.resource(name), expected, "{name}");
    }
    assert_eq!(native.resource("i32_hi"), serde_json::json!(i32::MAX));
    assert_eq!(native.resource("i32_lo"), serde_json::json!(i32::MIN));
    assert_eq!(native.resource("i64_hi"), serde_json::json!(i64::MAX));
    assert_eq!(native.resource("i64_lo"), serde_json::json!(i64::MIN));
    assert_eq!(native.resource("u8_hi"), serde_json::json!(u8::MAX));
    assert_eq!(native.resource("u8_lo"), serde_json::json!(0));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_distinct_local_roots_survive_block_parameters() {
    let program: Program = r#"{"session":"native.local_roots","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"cond":{"Value":"bool"},"x":{"Inout":"i32"},"y":{"Inout":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Int ["a",1]
m:1 - Int ["b",2]
m:2 - Const ["cond",true]
m:3 - Branch ["cond","yes:0","no:0"]
yes:0 - Int ["a",1]
yes:1 - Local ["x","a"]
yes:2 - Int ["b",2]
yes:3 - Local ["y","b"]
yes:4 - Jump "join:0"
no:0 - Int ["a",1]
no:1 - Local ["x","a"]
no:2 - Int ["b",2]
no:3 - Local ["y","b"]
no:4 - Jump "join:0"
join:0 ! GuardInout [["x","y"],false]
join:1 - Resource ["up","unit"]
join:2 ! Read ["u","up"]
join:3 - Return "u"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "local-roots");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().unwrap();
    native.step(&roots, vec![], 64, 64).unwrap();
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_comparisons_use_new_emitter() {
    let program: Program = r#"{"session":"native.comparison","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"picked":["i32",0],"start":["i32",20]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"i32"},"slots":{"sp":{"Inout":"i32"},"left":{"Value":"i32"},"right":{"Value":"i32"},"less":{"Value":"bool"},"yes":{"Value":"i32"},"no":{"Value":"i32"},"picked_place":{"Inout":"i32"}},"owner":null,"lower":null}
c:0 - Resource ["sp","start"]
cs:0 ! Read ["left","sp"]
c:1 - Int ["right",22]
c:2 - Less ["less","left","right"]
c:3 - Branch ["less","yes:0","no:0"]
yes:0 - Int ["yes",42]
yes:1 - Resource ["picked_place","picked"]
yes:2 ! Write ["picked_place","yes"]
yes:3 - Return "yes"
no:0 - Int ["no",0]
no:1 - Resource ["picked_place","picked"]
no:2 ! Write ["picked_place","no"]
no:3 - Return "no"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("if (ssa"), "比较和分支应保留在优化形发射器中");
    let (library, dir) = compile(&image, "comparison");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 16, fuel: 16 }).unwrap().unwrap();
    native.step(&roots, vec![], 16, 16).unwrap();
    assert_eq!(native.resource("picked"), serde_json::json!(42));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_join_block_is_emitted_once() {
    let program: Program = r#"{"session":"native.join","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"out":["i32",0],"start":["i32",20],"step":["i32",2]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region main {"signature":{"params":[],"result":"unit"},"slots":{"sp":{"Inout":"i32"},"tp":{"Inout":"i32"},"left":{"Value":"i32"},"right":{"Value":"i32"},"less":{"Value":"bool"},"picked":{"Value":"i32"},"two":{"Value":"i32"},"sum":{"Value":"i32"},"outp":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
j:0 - Resource ["sp","start"]
js:0 ! Read ["left","sp"]
j:1 - Int ["right",22]
j:2 - Less ["less","left","right"]
j:3 - Branch ["less","yes:0","no:0"]
yes:0 - Int ["picked",40]
yes:1 - Jump "join:0"
no:0 - Int ["picked",2]
no:1 - Jump "join:0"
join:0 - Resource ["tp","step"]
jt:0 ! Read ["two","tp"]
join:1 ! Numeric ["sum","Add","picked","two"]
join:2 - Resource ["outp","out"]
join:3 ! Write ["outp","sum"]
join:4 - Const ["u",{}]
join:5 - Return "u"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    // 操作数来自世界，加法的溢出检查留在汇合块里；汇合块只发射一次，这条检查就只有一处。
    assert_eq!(source.matches("N6_OVERFLOW,").count(), 1, "汇合块应只发射一次");
    let (library, dir) = compile(&image, "join");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 16, fuel: 16 }).unwrap().unwrap();
    native.step(&roots, vec![], 16, 16).unwrap();
    assert_eq!(native.resource("out"), serde_json::json!(42));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_optimized_value_parameters_are_loaded_from_call() {
    let program: Program = r#"{"session":"native.parameter","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region add {"signature":{"params":[["x",{"Value":"i32"}]],"result":"i32"},"slots":{"xp":{"Inout":"i32"},"xv":{"Value":"i32"},"two":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
a:0 - Local ["xp","x"]
a:1 ! Read ["xv","xp"]
a:2 - Int ["two",2]
a:3 ! Numeric ["sum","Add","xv","two"]
a:4 - Return "sum"
region main {"signature":{"params":[],"result":"unit"},"slots":{"arg":{"Value":"i32"},"result":{"Value":"i32"},"outp":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Int ["arg",40]
m:2 ! Call ["result","add",{"x":"arg"}]
m:5 - Resource ["outp","out"]
m:6 ! Write ["outp","result"]
m:7 - Const ["u",{}]
m:9 - Return "u"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &["add".into()]).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("call->params[0]"), "入口参数应从本次调用读取");
    let (library, dir) = compile(&image, "parameter");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 16, fuel: 16 }).unwrap().unwrap();
    native.step(&roots, vec![], 16, 16).unwrap();
    assert_eq!(native.resource("out"), serde_json::json!(42));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_raw_array_term_passes_normal_outputs_and_exhausted_exit() {
    let program: Program = r#"{"session":"native.raw_array","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"array<i32>":{"Array":"i32"}},"resources":{"values":["array<i32>",[10,20,30]],"sum":["i32",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"unit"},"slots":{"values":{"Inout":"array<i32>"},"cursor":{"ArrayCursor":["i32",true]},"element":{"Inout":"i32"},"value":{"Value":"i32"},"sum_place":{"Inout":"i32"},"total":{"Value":"i32"},"next":{"Value":"i32"},"unit_place":{"Inout":"unit"},"result":{"Value":"unit"}},"owner":null,"lower":null}
r:0 - Resource ["values","values"]
r:1 ! OpenArray ["cursor","values",true]
r:2 - Mark
r:3 ! AdvanceArray ["cursor","element","r:11"]
r:4 - Resource ["sum_place","sum"]
r:5 ! Read ["value","element"]
r:6 ! Read ["total","sum_place"]
r:7 ! Numeric ["next","Add","total","value"]
r:8 ! Write ["sum_place","next"]
r:9 ! Back "r:2"
r:11 - Resource ["unit_place","unit"]
r:12 ! Read ["result","unit_place"]
r:13 - Return "result"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("_exhausted:;"), "原样双出口应保留独立耗尽边");
    assert!(source.contains("n3_region_v2_array_index(ctx, entry->arrays["), "数组推进应转入旧发射器");
    let (library, dir) = compile(&image, "raw-array");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().unwrap();
    native.step(&roots, vec![], 64, 64).unwrap();
    assert_eq!(native.resource("sum"), serde_json::json!(60));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_reads_only_the_active_sum_payload() {
    let program: Program = r#"{"session":"native.sum","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"pair":{"Record":{"x":"i32","y":"i32"}},"choice":{"Sum":{"empty":"unit","pair":"pair"}},"record":{"Record":{"choice":"choice"}}},"resources":{"input":["record",{"choice":{"pair":{"x":8,"y":13}}}],"empty":["choice",{"empty":{}}],"output":["i32",0],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"unit"},"slots":{"record":{"Inout":"record"},"choice":{"Inout":"choice"},"empty":{"Inout":"choice"},"payload":{"Inout":"pair"},"no_payload":{"Inout":"unit"},"field":{"Inout":"i32"},"taken":{"Value":"choice"},"missing":{"Value":"choice"},"taken_local":{"Inout":"choice"},"missing_local":{"Inout":"choice"},"number":{"Value":"i32"},"output":{"Inout":"i32"},"unit":{"Inout":"unit"},"result":{"Value":"unit"}},"owner":null,"lower":null}
entry:0 - Resource ["record","input"]
entry:1 ! Field ["choice","record","choice"]
entry:2 ! Read ["taken","choice"]
bind:0 - Local ["taken_local","taken"]
entry:3 ! Case ["payload","taken_local","pair"]
entry:4 ! Field ["field","payload","y"]
entry:5 ! Read ["number","field"]
entry:6 - Resource ["empty","empty"]
entry:7 ! Read ["missing","empty"]
bind:1 - Local ["missing_local","missing"]
entry:8 ! Case ["no_payload","missing_local","empty"]
entry:9 - Resource ["output","output"]
entry:10 ! Write ["output","number"]
entry:11 - Resource ["unit","unit"]
entry:12 ! Read ["result","unit"]
entry:13 - Return "result"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert_eq!(source.matches("n3_region_v2_read_sum(ctx,").count(), 2);
    let (library, dir) = compile(&image, "sum");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    native.step(&roots, vec![], 8, 4).unwrap();
    assert_eq!(native.resource("output"), serde_json::json!(13));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_call_entry_converts_logical_entities_and_sums() {
    let program: Program = r#"{"session":"native.call","entry":"main","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"mood":{"Sum":{"Feed":"entity","Idle":"unit"}},"ray":{"Record":{"fed":"i32","mood":"mood"}},"optional<ray>":{"Sum":{"none":"unit","some":"ray"}}},"resources":{"picked":["mood",{"Idle":{}}]},"components":{"ray":"ray"},"installed":[[5,"ray",{"fed":3,"mood":{"Idle":{}}}],[7,"ray",{"fed":4,"mood":{"Feed":5}}]],"before_resume":null,"budget":16,"fuel":16}
region probe {"signature":{"params":[["id",{"Value":"entity"}]],"result":"mood"},"slots":{"idv":{"Inout":"entity"},"idw":{"Value":"entity"},"found":{"Value":"optional<ray>"},"foundl":{"Inout":"optional<ray>"},"rayp":{"Inout":"ray"},"moodp":{"Inout":"mood"},"moodv":{"Value":"mood"}},"owner":null,"lower":null}
p:0 - Local ["idv","id"]
p:1 ! Read ["idw","idv"]
p:2 - ProbeComponent ["found","idw","ray"]
p:3 - Local ["foundl","found"]
p:4 ! Case ["rayp","foundl","some"]
p:5 ! Field ["moodp","rayp","mood"]
p:6 ! Read ["moodv","moodp"]
p:7 - Return "moodv"
region main {"signature":{"params":[],"result":"unit"},"slots":{"ep":{"Inout":"entity"},"e":{"Value":"entity"},"mood":{"Value":"mood"},"pp":{"Inout":"mood"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Const ["e",7]
m:2 ! Call ["mood","probe",{"id":"e"}]
m:5 - Resource ["pp","picked"]
m:6 ! Write ["pp","mood"]
m:7 - Const ["u",{}]
m:9 - Return "u"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &["probe".into()]).unwrap();
    assert!(image.ll.contains("i64 -8"), "调用入口应换成区域桥接桩");
    let (library, dir) = compile(&image, "call");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    assert!(oracle.step(&roots, vec![], FrameMeter { budget: 16, fuel: 16 }).unwrap().is_ok());
    native.step(&roots, vec![], 16, 16).unwrap();
    assert_eq!(native.resource("picked"), serde_json::json!({"Feed":5}));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

const NUMERIC: &str = r#"{"session":"native.numeric","entry":"tide","layouts":{"bool":"Bool","i32":"I32","fix":{"Number":"Fix"},"unit":{"Record":{}},"flow":{"Record":{"dx":"fix","dy":"fix"}},"flows":{"FixedArray":["flow",4]},"field":{"Record":{"flows":"flows"}}},"resources":{"field":["field",{"flows":[{"dx":0,"dy":0},{"dx":0,"dy":0},{"dx":0,"dy":0},{"dx":0,"dy":0}]}]},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region tide {"signature":{"params":[],"result":"unit"},"slots":{"fp":{"Inout":"field"},"arr":{"Inout":"flows"},"ip":{"Inout":"fix"},"iv":{"Value":"fix"},"hp":{"Inout":"fix"},"hv":{"Value":"fix"},"qp":{"Inout":"fix"},"qv":{"Value":"fix"},"prod":{"Value":"fix"},"idx":{"Value":"i32"},"el":{"Inout":"flow"},"s":{"Value":"fix"},"flow":{"Value":"flow"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
t:0 - Resource ["fp","field"]
t:1 ! Field ["arr","fp","flows"]
t:2 - Const ["iv",12884901888]
t:4 - Const ["hv",2147483648]
t:6 ! Numeric ["prod","Mul","iv","hv"]
t:7 ! Convert ["idx","prod"]
t:8 ! Index ["el","arr","idx"]
t:9 - Const ["qv",536870912]
t:11 ! Builtin ["s","CosTurns",["qv"],true]
t:14 - PackRecord ["flow",{"dx":"prod","dy":"s"}]
t:15 ! Write ["el","flow"]
t:16 - Const ["u",{}]
t:18 - Return "u"
region bounds {"signature":{"params":[],"result":"unit"},"slots":{"fp":{"Inout":"field"},"arr":{"Inout":"flows"},"ip":{"Inout":"fix"},"iv":{"Value":"fix"},"prod":{"Value":"fix"},"idx":{"Value":"i32"},"el":{"Inout":"flow"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
b:0 - Resource ["fp","field"]
b:1 ! Field ["arr","fp","flows"]
b:2 - Const ["iv",12884901888]
b:4 ! Numeric ["prod","Mul","iv","iv"]
b:5 ! Convert ["idx","prod"]
b:6 ! Index ["el","arr","idx"]
b:7 - Const ["u",{}]
b:9 - Return "u"
region square {"signature":{"params":[],"result":"unit"},"slots":{"gp":{"Inout":"fix"},"gv":{"Value":"fix"},"sq":{"Value":"fix"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
o:0 - Const ["gv",4611686018427387904]
o:2 ! Numeric ["sq","Mul","gv","gv"]
o:3 - Const ["u",{}]
o:5 - Return "u"
"#;

#[test]
fn hosted_fixed_point_and_array_writes_match_exec() {
    let program: Program = NUMERIC.parse().unwrap();
    let roots = ["tide".into(), "bounds".into(), "square".into()];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let legacy = faux_native::program::lower_all_native(&program, &roots).unwrap();
    let (hosted_library, hosted_dir) = compile(&hosted, "numeric");
    let (legacy_library, legacy_dir) = compile(&legacy, "numeric-legacy");
    for (root, fault) in [("tide", None), ("bounds", Some("b:6")), ("square", Some("o:2"))] {
        let roots = [root.to_string()];
        let mut native = unsafe { Session::new(&program, &hosted, &hosted_library).unwrap() };
        let mut reference = unsafe { Session::new(&program, &legacy, &legacy_library).unwrap() };
        let mut oracle = Oracle::new(&program).unwrap();
        let expected = oracle.step(&roots, vec![], FrameMeter { budget: 32, fuel: 32 }).unwrap().err();
        let got = native.step(&roots, vec![], 32, 32).err();
        assert_eq!(got, expected, "{root}");
        assert_eq!(got.map(|fault| fault.site.to_string()).as_deref(), fault, "{root}");
        reference.step(&roots, vec![], 32, 32).ok();
        assert_eq!(native.resource("field"), reference.resource("field"), "{root}");
    }
    drop(hosted_library);
    drop(legacy_library);
    fs::remove_dir_all(hosted_dir).unwrap();
    fs::remove_dir_all(legacy_dir).unwrap();
}

#[test]
fn hosted_pairs_and_overlap_match_exec() {
    let program: Program = r#"{"session":"native.pairs","entry":"count","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"cell":{"Record":{"n":"i32"}}},"resources":{"total":["i32",0]},"components":{"cell":"cell","skip":"i32"},"installed":[[3,"cell",{"n":1}],[5,"cell",{"n":10}],[8,"cell",{"n":100}],[8,"skip",0],[9,"cell",{"n":1000}]],"before_resume":null,"budget":64,"fuel":64}
region add {"signature":{"params":[["to",{"Inout":"i32"}],["from",{"Inout":"i32"}]],"result":"unit"},"slots":{"t":{"Value":"i32"},"f":{"Value":"i32"},"sum":{"Value":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
a:0 ! Read ["t","to"]
a:1 ! Read ["f","from"]
a:2 ! Numeric ["sum","Add","t","f"]
a:3 ! Write ["to","sum"]
a:4 - Const ["u",{}]
a:6 - Return "u"
region count {"signature":{"params":[],"result":"unit"},"slots":{"query":{"QueryCursor":[[["cell","Write"],["skip","Without"]],true]},"left":{"Value":"entity"},"lp":{"Inout":"cell"},"rp":{"Inout":"cell"},"tp":{"Inout":"i32"},"np":{"Inout":"i32"},"done":{"Value":"unit"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
c:0 - OpenQuery ["query",[["cell","Write"],["skip","Without"]],true]
c:1 - Mark
c:2 - AdvanceQuery ["query",["left","lp",null,"rp"],"c:10"]
c:3 - Resource ["tp","total"]
c:4 ! Field ["np","rp","n"]
c:5 ! Call ["done","add",{"to":"tp","from":"np"}]
c:8 ! Back "c:1"
c:10 - Const ["u",{}]
c:12 - Return "u"
region twice {"signature":{"params":[],"result":"unit"},"slots":{"tp":{"Inout":"i32"},"done":{"Value":"unit"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
w:0 - Resource ["tp","total"]
w:1 ! Call ["done","add",{"to":"tp","from":"tp"}]
w:4 - Const ["u",{}]
w:6 - Return "u"
"#.parse().unwrap();
    let roots = ["count".into(), "twice".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "pairs");
    for root in ["count", "twice"] {
        let roots = [root.to_string()];
        let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
        let mut oracle = Oracle::new(&program).unwrap();
        let expected = oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().err();
        assert_eq!(native.step(&roots, vec![], 64, 64).err(), expected, "{root}");
        if root == "count" {
            // 三个可见实体（8 被排除）成三对，每对加右行：10 + 1000 + 1000。
            assert_eq!(native.resource("total"), serde_json::json!(2010));
        } else {
            assert_eq!(expected.map(|fault| fault.site.to_string()).as_deref(), Some("w:1"));
        }
    }
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_spawn_attach_and_frame_arrays_match_legacy() {
    let program: Program = r#"{"session":"native.grow","entry":"grow","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"array<i32>":{"Array":"i32"},"mote":{"Record":{"n":"i32"}},"flow":{"Record":{"dx":"i32","dy":"i32"}},"flows":{"FixedArray":["flow",2]},"field":{"Record":{"flows":"flows"}}},"resources":{"field":["field",{"flows":[{"dx":5,"dy":7},{"dx":11,"dy":13}]}],"out":["i32",0]},"components":{"mote":"mote"},"installed":[[4,"mote",{"n":1}]],"before_resume":null,"budget":64,"fuel":64}
region grow {"signature":{"params":[],"result":"unit"},"slots":{"lp":{"Inout":"array<i32>"},"lv":{"Value":"array<i32>"},"arr":{"Inout":"array<i32>"},"fz":{"FrozenCursor":"i32"},"item":{"Value":"i32"},"pushed":{"Value":"unit"},"view":{"ReadOnly":"array<i32>"},"len":{"Value":"i32"},"one":{"Value":"i32"},"el":{"Inout":"i32"},"second":{"Value":"i32"},"fp":{"Inout":"field"},"flows":{"Inout":"flows"},"fe":{"Inout":"flow"},"flow":{"Value":"flow"},"fl":{"Inout":"flow"},"dyp":{"Inout":"i32"},"dy":{"Value":"i32"},"s1":{"Value":"i32"},"s2":{"Value":"i32"},"mv":{"Value":"mote"},"e":{"Value":"entity"},"op":{"Inout":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
g:0 - Const ["lv",[]]
g:2 - Local ["arr","lv"]
g:3 - OpenFrozen ["fz","i32",[3,4,5]]
g:4 - Mark
g:5 - AdvanceFrozen ["fz","item","g:12"]
g:6 ! Builtin ["pushed","ArrayPush",["arr","item"],true]
g:9 ! Back "g:4"
g:12 - BorrowRead ["view","arr"]
g:13 ! Builtin ["len","ArrayLength",["view"],true]
g:16 - Int ["one",1]
g:17 ! Index ["el","arr","one"]
g:18 ! Read ["second","el"]
g:19 - Resource ["fp","field"]
g:20 ! Field ["flows","fp","flows"]
g:21 ! Index ["fe","flows","one"]
g:22 ! Read ["flow","fe"]
g:23 - Local ["fl","flow"]
g:24 ! Field ["dyp","fl","dy"]
g:25 ! Read ["dy","dyp"]
g:26 ! Numeric ["s1","Add","len","second"]
g:27 ! Numeric ["s2","Add","s1","dy"]
g:28 - PackRecord ["mv",{"n":"s2"}]
g:29 ! Spawn "e"
g:31 ! Attach ["e","mote","mv"]
g:32 - Resource ["op","out"]
g:33 ! Write ["op","s2"]
g:34 - Const ["u",{}]
g:36 - Return "u"
"#.parse().unwrap();
    let roots = ["grow".into()];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let legacy = faux_native::program::lower_all_native(&program, &roots).unwrap();
    let (hosted_library, hosted_dir) = compile(&hosted, "grow");
    let (legacy_library, legacy_dir) = compile(&legacy, "grow-legacy");
    let mut native = unsafe { Session::new(&program, &hosted, &hosted_library).unwrap() };
    let mut reference = unsafe { Session::new(&program, &legacy, &legacy_library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    for _ in 0..3 {
        assert!(oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().is_ok());
        native.step(&roots, vec![], 64, 64).unwrap();
        reference.step(&roots, vec![], 64, 64).unwrap();
    }
    // 长 3、下标 1 的 4、资源数组元素 1 的 dy 13；预装的实体 4 之后新生三个。
    assert_eq!(native.resource("out"), serde_json::json!(20));
    assert_eq!(native.entities(), reference.entities());
    assert_eq!(native.entities().len(), 4);
    drop(native);
    drop(reference);
    drop(hosted_library);
    drop(legacy_library);
    fs::remove_dir_all(hosted_dir).unwrap();
    fs::remove_dir_all(legacy_dir).unwrap();
}

#[test]
fn hosted_scalar_i32_resource_array_reads_writes_and_rolls_back() {
    let program: Program = r#"{"session":"native.scalar_array","entry":"bump","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"cells":{"Array":"i32"},"board":{"Record":{"cells":"cells","sum":"i32"}}},"resources":{"board":["board",{"cells":[10,20,30],"sum":0}],"idx":["i32",1],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region bump {"signature":{"params":[],"result":"unit"},"slots":{"board":{"Inout":"board"},"cells":{"Inout":"cells"},"idx_place":{"Inout":"i32"},"idx":{"Value":"i32"},"elem":{"Inout":"i32"},"cur":{"Value":"i32"},"five":{"Value":"i32"},"next":{"Value":"i32"},"sum_place":{"Inout":"i32"},"sum":{"Value":"i32"},"total":{"Value":"i32"},"uplace":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
a:0 - Resource ["board","board"]
a:1 ! Field ["cells","board","cells"]
a:2 - Resource ["idx_place","idx"]
a:3 ! Read ["idx","idx_place"]
a:4 ! Index ["elem","cells","idx"]
a:5 ! Read ["cur","elem"]
a:6 - Int ["five",5]
a:7 ! Numeric ["next","Add","cur","five"]
a:8 ! Write ["elem","next"]
a:9 ! Field ["sum_place","board","sum"]
a:10 ! Read ["sum","sum_place"]
a:11 ! Numeric ["total","Add","sum","next"]
a:12 ! Write ["sum_place","total"]
a:13 - Resource ["uplace","unit"]
a:14 ! Read ["u","uplace"]
a:15 - Return "u"
region oob {"signature":{"params":[],"result":"unit"},"slots":{"board":{"Inout":"board"},"cells":{"Inout":"cells"},"zero":{"Value":"i32"},"ninety":{"Value":"i32"},"e0":{"Inout":"i32"},"bad_idx":{"Value":"i32"},"ebad":{"Inout":"i32"},"uplace":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
b:0 - Resource ["board","board"]
b:1 ! Field ["cells","board","cells"]
b:2 - Int ["zero",0]
b:3 ! Index ["e0","cells","zero"]
b:4 - Int ["ninety",99]
b:5 ! Write ["e0","ninety"]
b:6 - Int ["bad_idx",5]
b:7 ! Index ["ebad","cells","bad_idx"]
b:8 - Resource ["uplace","unit"]
b:9 ! Read ["u","uplace"]
b:10 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["bump".into(), "oob".into()];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = hosted.hosted_source().unwrap();
    assert!(
        source.contains("n6_element_valid(") && source.contains("n6_backup_array(ctx,"),
        "标量 [i32] 资源数组应直接走 Region v2 读写路径"
    );
    let plain = faux_native::program::without_physicalization(|| lower_all_native_hosted(&program, &roots, &roots).unwrap());
    let (_, plain_source) = plain.hosted_source().unwrap();
    assert!(
        plain_source.contains("n3_region_v2_array_read(ctx,") && plain_source.contains("n3_region_v2_array_write(ctx,"),
        "不做物理化时仍用逐次检查的数组读写"
    );
    let (library, dir) = compile(&hosted, "scalar-array");
    let mut native = unsafe { Session::new(&program, &hosted, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();

    for _ in 0..3 {
        assert!(
            oracle
                .step(&["bump".into()], vec![], FrameMeter { budget: 32, fuel: 32 })
                .unwrap()
                .is_ok()
        );
        native.step(&["bump".into()], vec![], 32, 32).unwrap();
    }
    assert_eq!(
        native.resource("board"),
        serde_json::json!({"cells": [10, 35, 30], "sum": 90})
    );

    // 越界下标必须回滚本帧对 [i32] 数组的修改
    let expected_fault = oracle
        .step(&["oob".into()], vec![], FrameMeter { budget: 32, fuel: 32 })
        .unwrap()
        .unwrap_err();
    let actual_fault = native.step(&["oob".into()], vec![], 32, 32).unwrap_err();
    assert_eq!(actual_fault, expected_fault);
    assert_eq!(
        native.resource("board"),
        serde_json::json!({"cells": [10, 35, 30], "sum": 90})
    );

    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_float_ops_conversions_and_edge_cases_match_reference() {
    let f32_bits = |v: f32| u64::from(v.to_bits());
    let f64_bits = |v: f64| v.to_bits();
    // (1i64 << 53) + (1i64 << 29) + 1：直接转 f32 向上舍入到 2^53 + 2^30，经 f64 二次舍入则会错成 2^53。
    let single_round_i64: i64 = (1i64 << 53) + (1i64 << 29) + 1;
    let large_u64: u64 = u64::MAX - 1024;
    let fma_a = f64::from_bits(0x3ff0_0000_0000_0001); // 1.0 + 2^-52
    let fma_c = -(1.0f64 + f64::from_bits(0x3cb0_0000_0000_0000) * 2.0); // -(1.0 + 2^-51)
    let f32_a = f32_bits(1.0000001_f32);
    let f32_b = f32_bits(3.25_f32);
    let f32_neg = f32_bits(-5.5_f32);
    let f32_two = f32_bits(2.0_f32);
    let f32_neg_zero = f32_bits(-0.0_f32);
    let f32_pos_zero = f32_bits(0.0_f32);
    let f32_nan = f32_bits(f32::NAN);
    let f32_inf = f32_bits(f32::INFINITY);
    let f32_ninf = f32_bits(f32::NEG_INFINITY);
    let f64_neg = f64_bits(-5.5_f64);
    let f64_two = f64_bits(2.0_f64);
    let f64_neg_zero = f64_bits(-0.0_f64);
    let f64_pos_zero = f64_bits(0.0_f64);
    let f64_nan = f64_bits(f64::NAN);
    let f64_neg_nan = f64_bits(-f64::NAN);
    let f64_inf = f64_bits(f64::INFINITY);
    let f64_ninf = f64_bits(f64::NEG_INFINITY);
    let f64_huge = f64_bits(1e300_f64);
    let f64_nhuge = f64_bits(-1e300_f64);
    let f64_neg_frac = f64_bits(-3.75_f64);
    let f64_half = f64_bits(0.5_f64);
    let f64_nhalf = f64_bits(-0.5_f64);
    let fix_sample: i64 = -((3i64 << 32) + (1i64 << 30)); // -3.25 in Q32.32

    let mut resources = serde_json::Map::new();
    for (k, v) in [
        ("unit", serde_json::json!(["unit", {}])),
        ("in_f32_a", serde_json::json!(["f32", f32_a])),
        ("in_f32_b", serde_json::json!(["f32", f32_b])),
        ("in_f32_neg", serde_json::json!(["f32", f32_neg])),
        ("in_f32_two", serde_json::json!(["f32", f32_two])),
        ("in_f32_nz", serde_json::json!(["f32", f32_neg_zero])),
        ("in_f32_pz", serde_json::json!(["f32", f32_pos_zero])),
        ("in_f32_nan", serde_json::json!(["f32", f32_nan])),
        ("in_f32_inf", serde_json::json!(["f32", f32_inf])),
        ("in_f32_ninf", serde_json::json!(["f32", f32_ninf])),
        ("in_f64_fma_a", serde_json::json!(["f64", f64_bits(fma_a)])),
        ("in_f64_fma_c", serde_json::json!(["f64", f64_bits(fma_c)])),
        ("in_f64_neg", serde_json::json!(["f64", f64_neg])),
        ("in_f64_two", serde_json::json!(["f64", f64_two])),
        ("in_f64_nz", serde_json::json!(["f64", f64_neg_zero])),
        ("in_f64_pz", serde_json::json!(["f64", f64_pos_zero])),
        ("in_f64_nan", serde_json::json!(["f64", f64_nan])),
        ("in_f64_nnan", serde_json::json!(["f64", f64_neg_nan])),
        ("in_f64_inf", serde_json::json!(["f64", f64_inf])),
        ("in_f64_ninf", serde_json::json!(["f64", f64_ninf])),
        ("in_f64_huge", serde_json::json!(["f64", f64_huge])),
        ("in_f64_nhuge", serde_json::json!(["f64", f64_nhuge])),
        ("in_f64_nfrac", serde_json::json!(["f64", f64_neg_frac])),
        ("in_f64_half", serde_json::json!(["f64", f64_half])),
        ("in_f64_nhalf", serde_json::json!(["f64", f64_nhalf])),
        ("in_i32", serde_json::json!(["i32", -12345])),
        ("in_i64_sr", serde_json::json!(["i64", single_round_i64])),
        ("in_u64", serde_json::json!(["u64", large_u64])),
        ("in_fix", serde_json::json!(["fix", fix_sample])),
    ] {
        resources.insert(k.into(), v);
    }
    for (k, ty) in [
        ("out_f32_add", "f32"),
        ("out_f32_sub", "f32"),
        ("out_f32_mul", "f32"),
        ("out_f32_div", "f32"),
        ("out_f32_rem", "f32"),
        ("out_f32_abs_nz", "f32"),
        ("out_f32_min_z", "f32"),
        ("out_f32_max_z", "f32"),
        ("out_f32_clamp", "f32"),
        ("out_f32_from_i64", "f32"),
        ("out_f32_from_u64", "f32"),
        ("out_f32_from_fix", "f32"),
        ("out_f32_from_f64", "f32"),
        ("out_f64_fma", "f64"),
        ("out_f64_rem", "f64"),
        ("out_f64_abs_nz", "f64"),
        ("out_f64_min_nan", "f64"),
        ("out_f64_max_nan", "f64"),
        ("out_f64_min_nnan", "f64"),
        ("out_f64_clamp_z", "f64"),
        ("out_f64_from_i32", "f64"),
        ("out_f64_from_u64", "f64"),
        ("out_f64_from_fix", "f64"),
        ("out_f64_from_f32", "f64"),
        ("out_fix_half", "fix"),
        ("out_fix_nhalf", "fix"),
        ("out_fix_inf", "fix"),
        ("out_fix_ninf", "fix"),
        ("out_fix_nan", "fix"),
        ("out_fix_from_f32", "fix"),
        ("out_i32_trunc", "i32"),
        ("out_i32_nan", "i32"),
        ("out_i32_sat_hi", "i32_sat"),
        ("out_i32_sat_lo", "i32_sat"),
        ("out_i32_wrap_inf", "i32_wrap"),
        ("out_u64_sat_neg", "u64_sat"),
        ("out_u64_sat_inf", "u64_sat"),
        ("out_cmp_mask", "i32"),
    ] {
        resources.insert(k.into(), serde_json::json!([ty, 0]));
    }
    let header = serde_json::json!({
        "session": "native.floats",
        "entry": "run_all",
        "layouts": {
            "bool": "Bool",
            "i32": "I32",
            "i64": "I64",
            "i32_sat": {"Number": {"Integer": {"bits": 32, "signed": true, "overflow": "Saturate"}}},
            "i32_wrap": {"Number": {"Integer": {"bits": 32, "signed": true, "overflow": "Wrap"}}},
            "u64": {"Number": {"Integer": {"bits": 64, "signed": false, "overflow": "Check"}}},
            "u64_sat": {"Number": {"Integer": {"bits": 64, "signed": false, "overflow": "Saturate"}}},
            "fix": {"Number": "Fix"},
            "f32": {"Number": "F32"},
            "f64": {"Number": "F64"},
            "pair_f": {"Record": {"a": "f32", "b": "f64"}},
            "unit": {"Record": {}}
        },
        "resources": resources,
        "components": {},
        "installed": [],
        "before_resume": null,
        "budget": 256,
        "fuel": 256
    });

    let body = r#"
region run_all {"signature":{"params":[],"result":"unit"},"slots":{"p0":{"Inout":"f32"},"p1":{"Inout":"f32"},"p2":{"Inout":"f32"},"p3":{"Inout":"f32"},"p4":{"Inout":"f32"},"p5":{"Inout":"f32"},"p6":{"Inout":"f32"},"p7":{"Inout":"f32"},"p8":{"Inout":"f32"},"q0":{"Inout":"f64"},"q1":{"Inout":"f64"},"q2":{"Inout":"f64"},"q3":{"Inout":"f64"},"q4":{"Inout":"f64"},"q5":{"Inout":"f64"},"q6":{"Inout":"f64"},"q7":{"Inout":"f64"},"q8":{"Inout":"f64"},"q9":{"Inout":"f64"},"q10":{"Inout":"f64"},"q11":{"Inout":"f64"},"q12":{"Inout":"f64"},"q13":{"Inout":"f64"},"q14":{"Inout":"f64"},"pi32":{"Inout":"i32"},"pi64":{"Inout":"i64"},"pu64":{"Inout":"u64"},"pfix":{"Inout":"fix"},"fa":{"Value":"f32"},"fb":{"Value":"f32"},"fneg":{"Value":"f32"},"ftwo":{"Value":"f32"},"fnz":{"Value":"f32"},"fpz":{"Value":"f32"},"fnan":{"Value":"f32"},"finf":{"Value":"f32"},"fninf":{"Value":"f32"},"da":{"Value":"f64"},"dc":{"Value":"f64"},"dneg":{"Value":"f64"},"dtwo":{"Value":"f64"},"dnz":{"Value":"f64"},"dpz":{"Value":"f64"},"dnan":{"Value":"f64"},"dnnan":{"Value":"f64"},"dinf":{"Value":"f64"},"dninf":{"Value":"f64"},"dhuge":{"Value":"f64"},"dnhuge":{"Value":"f64"},"dnfrac":{"Value":"f64"},"dhalf":{"Value":"f64"},"dnhalf":{"Value":"f64"},"vi32":{"Value":"i32"},"vi64":{"Value":"i64"},"vu64":{"Value":"u64"},"vfix":{"Value":"fix"},"r_f32":{"Value":"f32"},"r_f64":{"Value":"f64"},"r_f64_2":{"Value":"f64"},"r_fix":{"Value":"fix"},"r_i32":{"Value":"i32"},"r_i32_sat":{"Value":"i32_sat"},"r_i32_wrap":{"Value":"i32_wrap"},"r_u64_sat":{"Value":"u64_sat"},"out_f32":{"Inout":"f32"},"out_f64":{"Inout":"f64"},"out_fix":{"Inout":"fix"},"out_i32":{"Inout":"i32"},"out_i32_sat":{"Inout":"i32_sat"},"out_i32_wrap":{"Inout":"i32_wrap"},"out_u64_sat":{"Inout":"u64_sat"},"b0":{"Value":"bool"},"b1":{"Value":"bool"},"b2":{"Value":"bool"},"b3":{"Value":"bool"},"b4":{"Value":"bool"},"b5":{"Value":"bool"},"b6":{"Value":"bool"},"b7":{"Value":"bool"},"b8":{"Value":"bool"},"b9":{"Value":"bool"},"rec1":{"Value":"pair_f"},"rec2":{"Value":"pair_f"},"mask":{"Inout":"i32"},"m0":{"Value":"i32"},"m1":{"Value":"i32"},"bit":{"Value":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
f:0 - Resource ["p0","in_f32_a"]
f:1 ! Read ["fa","p0"]
f:2 - Resource ["p1","in_f32_b"]
f:3 ! Read ["fb","p1"]
f:4 - Resource ["p2","in_f32_neg"]
f:5 ! Read ["fneg","p2"]
f:6 - Resource ["p3","in_f32_two"]
f:7 ! Read ["ftwo","p3"]
f:8 - Resource ["p4","in_f32_nz"]
f:9 ! Read ["fnz","p4"]
f:10 - Resource ["p5","in_f32_pz"]
f:11 ! Read ["fpz","p5"]
f:12 - Resource ["p6","in_f32_nan"]
f:13 ! Read ["fnan","p6"]
f:14 - Resource ["p7","in_f32_inf"]
f:15 ! Read ["finf","p7"]
f:16 - Resource ["p8","in_f32_ninf"]
f:17 ! Read ["fninf","p8"]
f:18 - Resource ["q0","in_f64_fma_a"]
f:19 ! Read ["da","q0"]
f:20 - Resource ["q1","in_f64_fma_c"]
f:21 ! Read ["dc","q1"]
f:22 - Resource ["q2","in_f64_neg"]
f:23 ! Read ["dneg","q2"]
f:24 - Resource ["q3","in_f64_two"]
f:25 ! Read ["dtwo","q3"]
f:26 - Resource ["q4","in_f64_nz"]
f:27 ! Read ["dnz","q4"]
f:28 - Resource ["q5","in_f64_pz"]
f:29 ! Read ["dpz","q5"]
f:30 - Resource ["q6","in_f64_nan"]
f:31 ! Read ["dnan","q6"]
f:32 - Resource ["q7","in_f64_nnan"]
f:33 ! Read ["dnnan","q7"]
f:34 - Resource ["q8","in_f64_inf"]
f:35 ! Read ["dinf","q8"]
f:36 - Resource ["q9","in_f64_ninf"]
f:37 ! Read ["dninf","q9"]
f:38 - Resource ["q10","in_f64_huge"]
f:39 ! Read ["dhuge","q10"]
f:40 - Resource ["q11","in_f64_nhuge"]
f:41 ! Read ["dnhuge","q11"]
f:42 - Resource ["q12","in_f64_nfrac"]
f:43 ! Read ["dnfrac","q12"]
f:44 - Resource ["q13","in_f64_half"]
f:45 ! Read ["dhalf","q13"]
f:46 - Resource ["q14","in_f64_nhalf"]
f:47 ! Read ["dnhalf","q14"]
f:48 - Resource ["pi32","in_i32"]
f:49 ! Read ["vi32","pi32"]
f:50 - Resource ["pi64","in_i64_sr"]
f:51 ! Read ["vi64","pi64"]
f:52 - Resource ["pu64","in_u64"]
f:53 ! Read ["vu64","pu64"]
f:54 - Resource ["pfix","in_fix"]
f:55 ! Read ["vfix","pfix"]
f:56 ! Numeric ["r_f32","Add","fa","fb"]
f:57 - Resource ["out_f32","out_f32_add"]
f:58 ! Write ["out_f32","r_f32"]
f:59 ! Numeric ["r_f32","Sub","fa","fb"]
f:60 - Resource ["out_f32","out_f32_sub"]
f:61 ! Write ["out_f32","r_f32"]
f:62 ! Numeric ["r_f32","Mul","fa","fb"]
f:63 - Resource ["out_f32","out_f32_mul"]
f:64 ! Write ["out_f32","r_f32"]
f:65 ! Numeric ["r_f32","Div","fa","fb"]
f:66 - Resource ["out_f32","out_f32_div"]
f:67 ! Write ["out_f32","r_f32"]
f:68 ! Numeric ["r_f32","Rem","fneg","ftwo"]
f:69 - Resource ["out_f32","out_f32_rem"]
f:70 ! Write ["out_f32","r_f32"]
f:71 ! Builtin ["r_f32","Abs",["fnz"],false]
f:72 - Resource ["out_f32","out_f32_abs_nz"]
f:73 ! Write ["out_f32","r_f32"]
f:74 ! Builtin ["r_f32","Min",["fpz","fnz"],false]
f:75 - Resource ["out_f32","out_f32_min_z"]
f:76 ! Write ["out_f32","r_f32"]
f:77 ! Builtin ["r_f32","Max",["fnz","fpz"],false]
f:78 - Resource ["out_f32","out_f32_max_z"]
f:79 ! Write ["out_f32","r_f32"]
f:80 ! Builtin ["r_f32","Clamp",["fb","fneg","fa"],false]
f:81 - Resource ["out_f32","out_f32_clamp"]
f:82 ! Write ["out_f32","r_f32"]
f:83 ! Convert ["r_f32","vi64"]
f:84 - Resource ["out_f32","out_f32_from_i64"]
f:85 ! Write ["out_f32","r_f32"]
f:86 ! Convert ["r_f32","vu64"]
f:87 - Resource ["out_f32","out_f32_from_u64"]
f:88 ! Write ["out_f32","r_f32"]
f:89 ! Convert ["r_f32","vfix"]
f:90 - Resource ["out_f32","out_f32_from_fix"]
f:91 ! Write ["out_f32","r_f32"]
f:92 ! Convert ["r_f32","dnfrac"]
f:93 - Resource ["out_f32","out_f32_from_f64"]
f:94 ! Write ["out_f32","r_f32"]
f:95 ! Numeric ["r_f64","Mul","da","da"]
f:96 ! Numeric ["r_f64_2","Add","r_f64","dc"]
f:97 - Resource ["out_f64","out_f64_fma"]
f:98 ! Write ["out_f64","r_f64_2"]
f:99 ! Numeric ["r_f64","Rem","dneg","dtwo"]
f:100 - Resource ["out_f64","out_f64_rem"]
f:101 ! Write ["out_f64","r_f64"]
f:102 ! Builtin ["r_f64","Abs",["dnz"],false]
f:103 - Resource ["out_f64","out_f64_abs_nz"]
f:104 ! Write ["out_f64","r_f64"]
f:105 ! Builtin ["r_f64","Min",["da","dnan"],false]
f:106 - Resource ["out_f64","out_f64_min_nan"]
f:107 ! Write ["out_f64","r_f64"]
f:108 ! Builtin ["r_f64","Max",["da","dnan"],false]
f:109 - Resource ["out_f64","out_f64_max_nan"]
f:110 ! Write ["out_f64","r_f64"]
f:111 ! Builtin ["r_f64","Min",["dninf","dnnan"],false]
f:112 - Resource ["out_f64","out_f64_min_nnan"]
f:113 ! Write ["out_f64","r_f64"]
f:114 ! Builtin ["r_f64","Clamp",["dnz","dpz","dtwo"],false]
f:115 - Resource ["out_f64","out_f64_clamp_z"]
f:116 ! Write ["out_f64","r_f64"]
f:117 ! Convert ["r_f64","vi32"]
f:118 - Resource ["out_f64","out_f64_from_i32"]
f:119 ! Write ["out_f64","r_f64"]
f:120 ! Convert ["r_f64","vu64"]
f:121 - Resource ["out_f64","out_f64_from_u64"]
f:122 ! Write ["out_f64","r_f64"]
f:123 ! Convert ["r_f64","vfix"]
f:124 - Resource ["out_f64","out_f64_from_fix"]
f:125 ! Write ["out_f64","r_f64"]
f:126 ! Convert ["r_f64","fa"]
f:127 - Resource ["out_f64","out_f64_from_f32"]
f:128 ! Write ["out_f64","r_f64"]
f:129 ! Convert ["r_fix","dhalf"]
f:130 - Resource ["out_fix","out_fix_half"]
f:131 ! Write ["out_fix","r_fix"]
f:132 ! Convert ["r_fix","dnhalf"]
f:133 - Resource ["out_fix","out_fix_nhalf"]
f:134 ! Write ["out_fix","r_fix"]
f:135 ! Convert ["r_fix","dinf"]
f:136 - Resource ["out_fix","out_fix_inf"]
f:137 ! Write ["out_fix","r_fix"]
f:138 ! Convert ["r_fix","dninf"]
f:139 - Resource ["out_fix","out_fix_ninf"]
f:140 ! Write ["out_fix","r_fix"]
f:141 ! Convert ["r_fix","dnan"]
f:142 - Resource ["out_fix","out_fix_nan"]
f:143 ! Write ["out_fix","r_fix"]
f:144 ! Convert ["r_fix","fneg"]
f:145 - Resource ["out_fix","out_fix_from_f32"]
f:146 ! Write ["out_fix","r_fix"]
f:147 ! Convert ["r_i32","dnfrac"]
f:148 - Resource ["out_i32","out_i32_trunc"]
f:149 ! Write ["out_i32","r_i32"]
f:150 ! Convert ["r_i32","fnan"]
f:151 - Resource ["out_i32","out_i32_nan"]
f:152 ! Write ["out_i32","r_i32"]
f:153 ! Convert ["r_i32_sat","dhuge"]
f:154 - Resource ["out_i32_sat","out_i32_sat_hi"]
f:155 ! Write ["out_i32_sat","r_i32_sat"]
f:156 ! Convert ["r_i32_sat","dnhuge"]
f:157 - Resource ["out_i32_sat","out_i32_sat_lo"]
f:158 ! Write ["out_i32_sat","r_i32_sat"]
f:159 ! Convert ["r_i32_wrap","dinf"]
f:160 - Resource ["out_i32_wrap","out_i32_wrap_inf"]
f:161 ! Write ["out_i32_wrap","r_i32_wrap"]
f:162 ! Convert ["r_u64_sat","dneg"]
f:163 - Resource ["out_u64_sat","out_u64_sat_neg"]
f:164 ! Write ["out_u64_sat","r_u64_sat"]
f:165 ! Convert ["r_u64_sat","dinf"]
f:166 - Resource ["out_u64_sat","out_u64_sat_inf"]
f:167 ! Write ["out_u64_sat","r_u64_sat"]
f:168 ! Numeric ["b0","Eq","fnz","fpz"]
f:169 - Equal ["b1","fnz","fpz",false]
f:170 ! Numeric ["b2","Eq","dnan","dnan"]
f:171 ! Numeric ["b3","Ne","dnan","dnan"]
f:172 - Equal ["b4","dnan","dnan",false]
f:173 ! Numeric ["b5","Lt","dnan","dtwo"]
f:174 ! Numeric ["b6","Ge","finf","fa"]
f:175 ! Numeric ["b7","Le","fninf","fneg"]
f:176 - PackRecord ["rec1",{"a":"fnz","b":"dnan"}]
f:177 - PackRecord ["rec2",{"a":"fnz","b":"dnan"}]
f:178 - Equal ["b8","rec1","rec2",false]
f:179 - Equal ["b9","fnz","fpz",true]
f:180 - Int ["m0",0]
f:181 - Local ["mask","m0"]
f:182 - Branch ["b0","f:183","f:187"]
f:183 ! Read ["m1","mask"]
f:184 - Int ["bit",1]
f:185 ! Numeric ["m1","Add","m1","bit"]
f:186 ! Write ["mask","m1"]
f:187 - Branch ["b1","f:188","f:192"]
f:188 ! Read ["m1","mask"]
f:189 - Int ["bit",2]
f:190 ! Numeric ["m1","Add","m1","bit"]
f:191 ! Write ["mask","m1"]
f:192 - Branch ["b2","f:193","f:197"]
f:193 ! Read ["m1","mask"]
f:194 - Int ["bit",4]
f:195 ! Numeric ["m1","Add","m1","bit"]
f:196 ! Write ["mask","m1"]
f:197 - Branch ["b3","f:198","f:202"]
f:198 ! Read ["m1","mask"]
f:199 - Int ["bit",8]
f:200 ! Numeric ["m1","Add","m1","bit"]
f:201 ! Write ["mask","m1"]
f:202 - Branch ["b4","f:203","f:207"]
f:203 ! Read ["m1","mask"]
f:204 - Int ["bit",16]
f:205 ! Numeric ["m1","Add","m1","bit"]
f:206 ! Write ["mask","m1"]
f:207 - Branch ["b5","f:208","f:212"]
f:208 ! Read ["m1","mask"]
f:209 - Int ["bit",32]
f:210 ! Numeric ["m1","Add","m1","bit"]
f:211 ! Write ["mask","m1"]
f:212 - Branch ["b6","f:213","f:217"]
f:213 ! Read ["m1","mask"]
f:214 - Int ["bit",64]
f:215 ! Numeric ["m1","Add","m1","bit"]
f:216 ! Write ["mask","m1"]
f:217 - Branch ["b7","f:218","f:222"]
f:218 ! Read ["m1","mask"]
f:219 - Int ["bit",128]
f:220 ! Numeric ["m1","Add","m1","bit"]
f:221 ! Write ["mask","m1"]
f:222 - Branch ["b8","f:223","f:227"]
f:223 ! Read ["m1","mask"]
f:224 - Int ["bit",256]
f:225 ! Numeric ["m1","Add","m1","bit"]
f:226 ! Write ["mask","m1"]
f:227 - Branch ["b9","f:228","f:232"]
f:228 ! Read ["m1","mask"]
f:229 - Int ["bit",512]
f:230 ! Numeric ["m1","Add","m1","bit"]
f:231 ! Write ["mask","m1"]
f:232 ! Read ["m1","mask"]
f:233 - Resource ["out_i32","out_cmp_mask"]
f:234 ! Write ["out_i32","m1"]
f:235 - Resource ["up","unit"]
f:236 ! Read ["u","up"]
f:237 - Return "u"
region overflow_inf {"signature":{"params":[],"result":"unit"},"slots":{"q":{"Inout":"f64"},"d":{"Value":"f64"},"x":{"Value":"i64"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
ov:0 - Resource ["q","in_f64_inf"]
ov:1 ! Read ["d","q"]
ov:2 ! Convert ["x","d"]
ov:3 - Resource ["up","unit"]
ov:4 ! Read ["u","up"]
ov:5 - Return "u"
"#;

    let program: Program = format!("{header}{body}").parse().unwrap();
    let roots = ["run_all".into(), "overflow_inf".into()];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let legacy = faux_native::program::lower_all_native(&program, &roots).unwrap();
    let (hosted_lib, hosted_dir) = compile(&hosted, "floats");
    let (legacy_lib, legacy_dir) = compile(&legacy, "floats-legacy");

    let mut native = unsafe { Session::new(&program, &hosted, &hosted_lib).unwrap() };
    let mut reference = unsafe { Session::new(&program, &legacy, &legacy_lib).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();

    assert!(
        oracle
            .step(&["run_all".into()], vec![], FrameMeter { budget: 256, fuel: 256 })
            .unwrap()
            .is_ok()
    );
    native.step(&["run_all".into()], vec![], 256, 256).unwrap();
    reference.step(&["run_all".into()], vec![], 256, 256).unwrap();

    for name in program.config.resources.keys() {
        let expected = oracle
            .world
            .read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource(name.clone()),
                path: vec![],
            })
            .unwrap();
        assert_eq!(native.resource(name), expected, "hosted vs oracle: {name}");
        assert_eq!(native.resource(name), reference.resource(name), "hosted vs legacy: {name}");
    }
    // 明确断言单次舍入与 FP_CONTRACT OFF 结果：
    assert_eq!(
        native.resource("out_f32_from_i64"),
        serde_json::json!(u64::from((single_round_i64 as f32).to_bits()))
    );
    assert_eq!(
        native.resource("out_f64_fma"),
        serde_json::json!(0.0f64.to_bits()),
        "禁止 FMA 收缩：((1+2^-52)*(1+2^-52)) + (-(1+2^-51)) 须精确等于 0.0"
    );
    // 比较掩码：b0(1) + b3(8) + b4(16) + b6(64) + b7(128) + b8(256) + b9(512) = 985
    assert_eq!(native.resource("out_cmp_mask"), serde_json::json!(1 + 8 + 16 + 64 + 128 + 256 + 512));

    // +Inf -> i64 (Check) 必须触发完全一致的 Overflow 故障及位点
    let expected_fault = oracle
        .step(&["overflow_inf".into()], vec![], FrameMeter { budget: 256, fuel: 256 })
        .unwrap()
        .unwrap_err();
    let actual_fault = native.step(&["overflow_inf".into()], vec![], 256, 256).unwrap_err();
    assert_eq!(actual_fault, expected_fault);
    assert_eq!(actual_fault.site.to_string(), "ov:2");

    drop(native);
    drop(reference);
    drop(hosted_lib);
    drop(legacy_lib);
    fs::remove_dir_all(hosted_dir).unwrap();
    fs::remove_dir_all(legacy_dir).unwrap();
}

#[test]
fn hosted_world_array_len_clear_push_pop_match_reference() {
    // 模拟 rebuild_visible：clear + 跨页 push(70 项) + 内联 len + 下标读写 + pop(some/none) + 记录数组 + 越界整帧回滚
    let program: Program = r#"{"session":"native.world_array","entry":"rebuild_visible","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"opt_i32":{"Sum":{"none":"unit","some":"i32"}},"pair":{"Record":{"x":"i32","y":"i32"}},"opt_pair":{"Sum":{"none":"unit","some":"pair"}},"arr_i32":{"Array":"i32"},"arr_pair":{"Array":"pair"},"vis":{"Record":{"xs":"arr_i32","pairs":"arr_pair","tick":"i32","last_len":"i32","popped":"i32","empty_none":"bool","popped_pair":"pair"}}},"resources":{"vis":["vis",{"xs":[101,102,103],"pairs":[{"x":1,"y":2}],"tick":0,"last_len":0,"popped":0,"empty_none":false,"popped_pair":{"x":0,"y":0}}],"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":512,"fuel":512}
region rebuild_visible {"signature":{"params":[],"result":"unit"},"slots":{"vp":{"Inout":"vis"},"xs":{"Inout":"arr_i32"},"xs_ro":{"ReadOnly":"arr_i32"},"pairs":{"Inout":"arr_pair"},"pairs_ro":{"ReadOnly":"arr_pair"},"tp":{"Inout":"i32"},"tick":{"Value":"i32"},"one":{"Value":"i32"},"next_tick":{"Value":"i32"},"zero":{"Value":"i32"},"limit":{"Value":"i32"},"i_loc":{"Inout":"i32"},"i":{"Value":"i32"},"cond":{"Value":"bool"},"val":{"Value":"i32"},"unit_tmp":{"Value":"unit"},"len":{"Value":"i32"},"idx65":{"Value":"i32"},"e65":{"Inout":"i32"},"v65":{"Value":"i32"},"ten":{"Value":"i32"},"v65_new":{"Value":"i32"},"pop1":{"Value":"opt_i32"},"pop1_loc":{"Inout":"opt_i32"},"pop1_in":{"Inout":"i32"},"pop1_val":{"Value":"i32"},"lp":{"Inout":"i32"},"pp":{"Inout":"i32"},"pair_v":{"Value":"pair"},"pop_p":{"Value":"opt_pair"},"pop_p_loc":{"Inout":"opt_pair"},"pop_p_in":{"Inout":"pair"},"pop_p_val":{"Value":"pair"},"pop_empty":{"Value":"opt_pair"},"is_none":{"Value":"bool"},"ep":{"Inout":"bool"},"ppp":{"Inout":"pair"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
r:0 - Resource ["vp","vis"]
r:1 ! Field ["tp","vp","tick"]
r:2 ! Read ["tick","tp"]
r:3 - Int ["one",1]
r:4 ! Numeric ["next_tick","Add","tick","one"]
r:5 ! Write ["tp","next_tick"]
r:6 ! Field ["xs","vp","xs"]
r:7 ! Builtin ["unit_tmp","ArrayClear",["xs"],true]
r:10 - Int ["zero",0]
r:11 - Int ["limit",70]
r:12 - Local ["i_loc","zero"]
r:13 - Mark
r:14 ! Read ["i","i_loc"]
r:15 ! Numeric ["cond","Lt","i","limit"]
r:16 - Branch ["cond","r:17","r:25"]
r:17 ! Numeric ["val","Add","i","next_tick"]
r:18 ! Builtin ["unit_tmp","ArrayPush",["xs","val"],true]
r:21 ! Numeric ["i","Add","i","one"]
r:22 ! Write ["i_loc","i"]
r:23 ! Back "r:13"
r:25 - Int ["idx65",65]
r:26 ! Index ["e65","xs","idx65"]
r:27 ! Read ["v65","e65"]
r:28 - Int ["ten",10]
r:29 ! Numeric ["v65_new","Add","v65","ten"]
r:30 ! Write ["e65","v65_new"]
r:31 ! Builtin ["pop1","ArrayPop",["xs"],true]
r:34 - Local ["pop1_loc","pop1"]
r:35 ! Case ["pop1_in","pop1_loc","some"]
r:36 ! Read ["pop1_val","pop1_in"]
r:37 - BorrowRead ["xs_ro","xs"]
r:38 ! Builtin ["len","ArrayLength",["xs_ro"],true]
r:41 ! Field ["lp","vp","last_len"]
r:42 ! Write ["lp","len"]
r:43 ! Field ["pp","vp","popped"]
r:44 ! Write ["pp","pop1_val"]
r:45 ! Field ["pairs","vp","pairs"]
r:46 ! Builtin ["unit_tmp","ArrayClear",["pairs"],true]
r:49 - PackRecord ["pair_v",{"x":"next_tick","y":"len"}]
r:50 ! Builtin ["unit_tmp","ArrayPush",["pairs","pair_v"],true]
r:53 ! Builtin ["pop_p","ArrayPop",["pairs"],true]
r:56 - Local ["pop_p_loc","pop_p"]
r:57 ! Case ["pop_p_in","pop_p_loc","some"]
r:58 ! Read ["pop_p_val","pop_p_in"]
r:59 ! Field ["ppp","vp","popped_pair"]
r:60 ! Write ["ppp","pop_p_val"]
r:61 ! Builtin ["pop_empty","ArrayPop",["pairs"],true]
r:64 - IsCase ["is_none","pop_empty","none"]
r:65 ! Field ["ep","vp","empty_none"]
r:66 ! Write ["ep","is_none"]
r:67 - BorrowRead ["pairs_ro","pairs"]
r:68 ! Builtin ["len","ArrayLength",["pairs_ro"],true]
r:71 - Resource ["up","unit"]
r:72 ! Read ["u","up"]
r:73 - Return "u"
region fault_after_edits {"signature":{"params":[],"result":"unit"},"slots":{"vp":{"Inout":"vis"},"xs":{"Inout":"arr_i32"},"unit_tmp":{"Value":"unit"},"v999":{"Value":"i32"},"bad_idx":{"Value":"i32"},"el":{"Inout":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
e:0 - Resource ["vp","vis"]
e:1 ! Field ["xs","vp","xs"]
e:2 ! Builtin ["unit_tmp","ArrayClear",["xs"],true]
e:5 - Int ["v999",999]
e:6 ! Builtin ["unit_tmp","ArrayPush",["xs","v999"],true]
e:9 - Int ["bad_idx",5]
e:10 ! Index ["el","xs","bad_idx"]
e:11 - Resource ["up","unit"]
e:12 ! Read ["u","up"]
e:13 - Return "u"
"#
    .parse()
    .unwrap();

    let roots = ["rebuild_visible".into(), "fault_after_edits".into()];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = hosted.hosted_source().unwrap();
    // 平铺资源数组的 ArrayLength 和 ArrayPush 走区域内联辅助函数，不发 N6_HOST(11 / 13)
    assert!(
        source.contains("n3_region_v2_array_len(ctx, entry->arrays["),
        "平铺资源数组 ArrayLength 应走区域内联辅助函数 n3_region_v2_array_len"
    );
    assert!(
        source.contains("n3_region_v2_array_push(ctx, entry->arrays["),
        "平铺资源数组 ArrayPush 应走区域内联辅助函数 n3_region_v2_array_push"
    );
    assert!(
        !source.contains("N6_HOST(11,"),
        "平铺资源数组 ArrayLength 不应回退 N6_HOST(11)"
    );
    assert!(
        !source.contains("N6_HOST_IN(13,"),
        "平铺资源数组 ArrayPush 不应回退 N6_HOST_IN(13)"
    );
    assert!(source.contains("N6_HOST(12,") && source.contains("N6_HOST(14,"));

    let (library, dir) = compile(&hosted, "world-array");
    let mut native = unsafe { Session::new(&program, &hosted, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();

    for frame in 0..3 {
        assert!(
            oracle
                .step(&["rebuild_visible".into()], vec![], FrameMeter { budget: 512, fuel: 512 })
                .unwrap()
                .is_ok()
        );
        native.step(&["rebuild_visible".into()], vec![], 512, 512).unwrap();
        let expected = oracle
            .world
            .read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource("vis".into()),
                path: vec![],
            })
            .unwrap();
        assert_eq!(native.resource("vis"), expected, "第 {frame} 帧资源状态不一致");
    }
    let before_fault = native.resource("vis");
    assert_eq!(before_fault["last_len"], serde_json::json!(69));
    assert_eq!(before_fault["popped"], serde_json::json!(72));
    assert_eq!(before_fault["empty_none"], serde_json::json!(true));
    assert_eq!(before_fault["popped_pair"], serde_json::json!({"x": 3, "y": 69}));
    assert_eq!(before_fault["xs"].as_array().unwrap().len(), 69);
    assert_eq!(before_fault["xs"][65], serde_json::json!(65 + 3 + 10));

    // 本帧先 clear + push 再越界，故障位点须一致且整个数组长度与元素完整回滚！
    let expected_fault = oracle
        .step(&["fault_after_edits".into()], vec![], FrameMeter { budget: 512, fuel: 512 })
        .unwrap()
        .unwrap_err();
    let actual_fault = native.step(&["fault_after_edits".into()], vec![], 512, 512).unwrap_err();
    assert_eq!(actual_fault, expected_fault);
    assert_eq!(actual_fault.site.to_string(), "e:10");
    assert_eq!(native.resource("vis"), before_fault, "故障回滚后数组长度与元素必须完全恢复");

    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_text_handles_concat_format_equal_and_world_field_match_reference() {
    let f32_val = u64::from(1.25f32.to_bits());
    let f64_val = (-3.5f64).to_bits();
    let fix_val: i64 = (1i64 << 32) + (1i64 << 30); // 1.25
    let header = serde_json::json!({
        "session": "native.text",
        "entry": "run_text",
        "layouts": {
            "bool": "Bool",
            "i32": "I32",
            "i64": "I64",
            "u64": {"Number": {"Integer": {"bits": 64, "signed": false, "overflow": "Wrap"}}},
            "fix": {"Number": "Fix"},
            "f32": {"Number": "F32"},
            "f64": {"Number": "F64"},
            "text": "Text",
            "unit": {"Record": {}},
            "opt_text": {"Sum": {"none": "unit", "some": "text"}},
            "pair_text": {"Record": {"label": "text", "n": "i32"}},
            "ui": {"Record": {
                "chat_input": "text",
                "chat_msg": "text",
                "out_line": "text",
                "eq_mask": "i32",
                "tick": "i32"
            }}
        },
        "resources": {
            "ui": ["ui", {
                "chat_input": "hello",
                "chat_msg": "",
                "out_line": "",
                "eq_mask": 0,
                "tick": 0
            }],
            "in_i64": ["i64", -9000000000i64],
            "in_u64": ["u64", 123456789012u64],
            "in_fix": ["fix", fix_val],
            "in_f32": ["f32", f32_val],
            "in_f64": ["f64", f64_val],
            "unit": ["unit", {}],
            "$literal:[\"text\",\"\"]": ["text", ""],
            "$literal:[\"text\",\"> \"]": ["text", "> "],
            "$literal:[\"text\",\"_\"]": ["text", "_"],
            "$literal:[\"text\",\"hello\"]": ["text", "hello"],
            "$literal:[\"text\",\"world\"]": ["text", "world"],
            "$literal:[\"text\",\" | \"]": ["text", " | "],
            "$literal:[\"bool\",true]": ["bool", true],
            "$literal:[\"unit\",{}]": ["unit", {}]
        },
        "components": {},
        "installed": [],
        "before_resume": null,
        "budget": 512,
        "fuel": 512
    });
    let body = r#"
region wrap_text {"signature":{"params":[["s",{"Value":"text"}]],"result":"text"},"slots":{"p1":{"Inout":"text"},"p2":{"Inout":"text"},"pre":{"Value":"text"},"suf":{"Value":"text"},"t1":{"Value":"text"},"t2":{"Value":"text"}},"owner":null,"lower":null}
w:0 - Resource ["p1","$literal:[\"text\",\"> \"]"]
w:1 ! Read ["pre","p1"]
w:2 - Resource ["p2","$literal:[\"text\",\"_\"]"]
w:3 ! Read ["suf","p2"]
w:4 ! Builtin ["t1","TextConcat",["pre","s"],true]
w:7 ! Builtin ["t2","TextConcat",["t1","suf"],true]
w:10 - Return "t2"
region run_text {"signature":{"params":[],"result":"unit"},"slots":{"uip":{"Inout":"ui"},"cinp":{"Inout":"text"},"cmsgp":{"Inout":"text"},"outp":{"Inout":"text"},"maskp":{"Inout":"i32"},"cin":{"Value":"text"},"cmsg":{"Value":"text"},"emptyp":{"Inout":"text"},"empty":{"Value":"text"},"hellop":{"Inout":"text"},"hello":{"Value":"text"},"worldp":{"Inout":"text"},"world_s":{"Value":"text"},"sepp":{"Inout":"text"},"sep":{"Value":"text"},"wrapped":{"Value":"text"},"neg_i32":{"Value":"i32"},"zero":{"Value":"i32"},"one":{"Value":"i32"},"two":{"Value":"i32"},"i64p":{"Inout":"i64"},"i64v":{"Value":"i64"},"u64p":{"Inout":"u64"},"u64v":{"Value":"u64"},"fixp":{"Inout":"fix"},"fixv":{"Value":"fix"},"f32p":{"Inout":"f32"},"f32v":{"Value":"f32"},"f64p":{"Inout":"f64"},"f64v":{"Value":"f64"},"boolp":{"Inout":"bool"},"boolv":{"Value":"bool"},"fi32":{"Value":"text"},"fi64":{"Value":"text"},"fu64":{"Value":"text"},"ffix1":{"Value":"text"},"ffix2":{"Value":"text"},"ff32":{"Value":"text"},"ff64":{"Value":"text"},"fbool":{"Value":"text"},"ftext":{"Value":"text"},"acc":{"Value":"text"},"b0":{"Value":"bool"},"b1":{"Value":"bool"},"b2":{"Value":"bool"},"b3":{"Value":"bool"},"b4":{"Value":"bool"},"b5":{"Value":"bool"},"opt1":{"Value":"opt_text"},"opt2":{"Value":"opt_text"},"optn":{"Value":"opt_text"},"rec1":{"Value":"pair_text"},"rec2":{"Value":"pair_text"},"mask":{"Inout":"i32"},"m":{"Value":"i32"},"bit":{"Value":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
r:0 - Resource ["uip","ui"]
r:1 ! Field ["cinp","uip","chat_input"]
r:2 ! Read ["cin","cinp"]
r:3 ! Field ["cmsgp","uip","chat_msg"]
r:4 ! Read ["cmsg","cmsgp"]
r:5 - Resource ["emptyp","$literal:[\"text\",\"\"]"]
r:6 ! Read ["empty","emptyp"]
r:7 - Resource ["hellop","$literal:[\"text\",\"hello\"]"]
r:8 ! Read ["hello","hellop"]
r:9 - Resource ["worldp","$literal:[\"text\",\"world\"]"]
r:10 ! Read ["world_s","worldp"]
r:11 - Resource ["sepp","$literal:[\"text\",\" | \"]"]
r:12 ! Read ["sep","sepp"]
r:13 ! Call ["wrapped","wrap_text",{"s":"cin"}]
r:16 ! Write ["cmsgp","wrapped"]
r:17 - Int ["neg_i32",-42]
r:18 - Int ["zero",0]
r:19 - Int ["one",1]
r:20 - Int ["two",2]
r:21 - Resource ["i64p","in_i64"]
r:22 ! Read ["i64v","i64p"]
r:23 - Resource ["u64p","in_u64"]
r:24 ! Read ["u64v","u64p"]
r:25 - Resource ["fixp","in_fix"]
r:26 ! Read ["fixv","fixp"]
r:27 - Resource ["f32p","in_f32"]
r:28 ! Read ["f32v","f32p"]
r:29 - Resource ["f64p","in_f64"]
r:30 ! Read ["f64v","f64p"]
r:31 - Resource ["boolp","$literal:[\"bool\",true]"]
r:32 ! Read ["boolv","boolp"]
r:33 ! Builtin ["fi32","Format",["neg_i32","zero"],true]
r:36 ! Builtin ["fi64","Format",["i64v","zero"],true]
r:39 ! Builtin ["fu64","Format",["u64v","zero"],true]
r:42 ! Builtin ["ffix1","Format",["fixv","one"],true]
r:45 ! Builtin ["ffix2","Format",["fixv","two"],true]
r:48 ! Builtin ["ff32","Format",["f32v","two"],true]
r:51 ! Builtin ["ff64","Format",["f64v","one"],true]
r:54 ! Builtin ["fbool","Format",["boolv","zero"],true]
r:57 ! Builtin ["ftext","Format",["hello","zero"],true]
r:60 ! Builtin ["acc","TextConcat",["fi32","sep"],true]
r:63 ! Builtin ["acc","TextConcat",["acc","fi64"],true]
r:66 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:69 ! Builtin ["acc","TextConcat",["acc","fu64"],true]
r:72 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:75 ! Builtin ["acc","TextConcat",["acc","ffix1"],true]
r:78 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:81 ! Builtin ["acc","TextConcat",["acc","ffix2"],true]
r:84 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:87 ! Builtin ["acc","TextConcat",["acc","ff32"],true]
r:90 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:93 ! Builtin ["acc","TextConcat",["acc","ff64"],true]
r:96 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:99 ! Builtin ["acc","TextConcat",["acc","fbool"],true]
r:102 ! Builtin ["acc","TextConcat",["acc","sep"],true]
r:105 ! Builtin ["acc","TextConcat",["acc","ftext"],true]
r:108 ! Field ["outp","uip","out_line"]
r:109 ! Write ["outp","acc"]
r:110 - Equal ["b0","cin","hello",false]
r:111 - Equal ["b1","cmsg","empty",false]
r:112 - Equal ["b2","cin","world_s",true]
r:113 - PackSum ["opt1","some","cin"]
r:114 - PackSum ["opt2","some","hello"]
r:115 - Resource ["up","unit"]
r:116 ! Read ["u","up"]
r:117 - PackSum ["optn","none","u"]
r:118 - Equal ["b3","opt1","opt2",false]
r:119 - Equal ["b4","opt1","optn",false]
r:120 - PackRecord ["rec1",{"label":"cin","n":"one"}]
r:121 - PackRecord ["rec2",{"label":"hello","n":"one"}]
r:122 - Equal ["b5","rec1","rec2",false]
r:123 - Local ["mask","zero"]
r:124 - Branch ["b0","r:125","r:129"]
r:125 ! Read ["m","mask"]
r:126 - Int ["bit",1]
r:127 ! Numeric ["m","Add","m","bit"]
r:128 ! Write ["mask","m"]
r:129 - Branch ["b1","r:130","r:134"]
r:130 ! Read ["m","mask"]
r:131 - Int ["bit",2]
r:132 ! Numeric ["m","Add","m","bit"]
r:133 ! Write ["mask","m"]
r:134 - Branch ["b2","r:135","r:139"]
r:135 ! Read ["m","mask"]
r:136 - Int ["bit",4]
r:137 ! Numeric ["m","Add","m","bit"]
r:138 ! Write ["mask","m"]
r:139 - Branch ["b3","r:140","r:144"]
r:140 ! Read ["m","mask"]
r:141 - Int ["bit",8]
r:142 ! Numeric ["m","Add","m","bit"]
r:143 ! Write ["mask","m"]
r:144 - Branch ["b4","r:145","r:149"]
r:145 ! Read ["m","mask"]
r:146 - Int ["bit",16]
r:147 ! Numeric ["m","Add","m","bit"]
r:148 ! Write ["mask","m"]
r:149 - Branch ["b5","r:150","r:154"]
r:150 ! Read ["m","mask"]
r:151 - Int ["bit",32]
r:152 ! Numeric ["m","Add","m","bit"]
r:153 ! Write ["mask","m"]
r:154 ! Read ["m","mask"]
r:155 ! Field ["maskp","uip","eq_mask"]
r:156 ! Write ["maskp","m"]
r:157 - Return "u"
region fmt_neg_digits {"signature":{"params":[],"result":"unit"},"slots":{"uip":{"Inout":"ui"},"cmsgp":{"Inout":"text"},"hellop":{"Inout":"text"},"hello":{"Value":"text"},"fixp":{"Inout":"fix"},"fixv":{"Value":"fix"},"neg":{"Value":"i32"},"out":{"Value":"text"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
fn:0 - Resource ["uip","ui"]
fn:1 ! Field ["cmsgp","uip","chat_msg"]
fn:2 - Resource ["hellop","$literal:[\"text\",\"hello\"]"]
fn:3 ! Read ["hello","hellop"]
fn:4 ! Write ["cmsgp","hello"]
fn:5 - Resource ["fixp","in_fix"]
fn:6 ! Read ["fixv","fixp"]
fn:7 - Int ["neg",-1]
fn:8 ! Builtin ["out","Format",["fixv","neg"],true]
fn:11 - Resource ["up","unit"]
fn:12 ! Read ["u","up"]
fn:13 - Return "u"
region fmt_huge_digits {"signature":{"params":[],"result":"unit"},"slots":{"fixp":{"Inout":"fix"},"fixv":{"Value":"fix"},"huge":{"Value":"i32"},"out":{"Value":"text"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
fh:0 - Resource ["fixp","in_fix"]
fh:1 ! Read ["fixv","fixp"]
fh:2 - Int ["huge",1000]
fh:3 ! Builtin ["out","Format",["fixv","huge"],true]
fh:6 - Resource ["up","unit"]
fh:7 ! Read ["u","up"]
fh:8 - Return "u"
"#;

    let program: Program = format!("{header}{body}").parse().unwrap();
    let roots = [
        "run_text".into(),
        "fmt_neg_digits".into(),
        "fmt_huge_digits".into(),
    ];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let legacy = faux_native::program::lower_all_native(&program, &roots).unwrap();
    let (_, source) = hosted.hosted_source().unwrap();
    assert!(source.contains("N6_HOST(15,"), "世界 Text 读应走 N6_HOST(15)");
    assert!(source.contains("N6_HOST(16,"), "世界 Text 写应走 N6_HOST(16)");
    assert!(source.contains("N6_HOST(17,"), "Text Equal 应走 N6_HOST(17)");
    assert!(source.contains("N6_HOST(18,"), "TextConcat 应走 N6_HOST(18)");
    assert!(source.contains("N6_HOST(19,"), "Format 应走 N6_HOST(19)");
    // 资源根恒有效（每个声明过的资源都存在），根的有效性凭结构性恒真证明，不再向宿主探测。
    assert!(!source.contains("N6_HOST(23,"), "资源根的有效性不应再经宿主探测");

    let (hosted_lib, hosted_dir) = compile(&hosted, "text-handles");
    let (legacy_lib, legacy_dir) = compile(&legacy, "text-handles-legacy");
    let mut native = unsafe { Session::new(&program, &hosted, &hosted_lib).unwrap() };
    let mut reference = unsafe { Session::new(&program, &legacy, &legacy_lib).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();

    // 1. 正常执行：静态字面量、世界 Text 读写、跨函数 Text 传参/返回、Concat、Format、Equal
    assert!(
        oracle
            .step(&["run_text".into()], vec![], FrameMeter { budget: 512, fuel: 512 })
            .unwrap()
            .is_ok()
    );
    native.step(&["run_text".into()], vec![], 512, 512).unwrap();
    reference.step(&["run_text".into()], vec![], 512, 512).unwrap();

    let expected_ui = oracle
        .world
        .read(&faux_exec::model::Place {
            root: faux_exec::model::Root::Resource("ui".into()),
            path: vec![],
        })
        .unwrap();
    assert_eq!(native.resource("ui"), expected_ui);
    assert_eq!(native.resource("ui"), reference.resource("ui"));
    assert_eq!(native.resource("ui")["chat_msg"], serde_json::json!("> hello_"));
    assert_eq!(
        native.resource("ui")["out_line"],
        serde_json::json!("-42 | -9000000000 | 123456789012 | 1.2 | 1.25 | 1.25 | -3.5 | true | hello")
    );
    // b0(1) + b1(2) + b2(4) + b3(8) + b5(32) = 47 (b4 为 false)
    assert_eq!(native.resource("ui")["eq_mask"], serde_json::json!(1 + 2 + 4 + 8 + 32));

    // 2. Format 负精度故障（Overflow）且先前世界 Text 写入必须完整回滚
    let before_fault = native.resource("ui");
    let expected_neg = oracle
        .step(&["fmt_neg_digits".into()], vec![], FrameMeter { budget: 512, fuel: 512 })
        .unwrap()
        .unwrap_err();
    let got_neg = native.step(&["fmt_neg_digits".into()], vec![], 512, 512).unwrap_err();
    assert_eq!(got_neg, expected_neg);
    assert_eq!(got_neg.site.to_string(), "fn:10");
    assert_eq!(native.hosted_op_count(23), 0, "资源根的有效性不应再经宿主探测");
    assert_eq!(native.resource("ui"), before_fault, "故障后世界 Text 写入必须回滚");

    // 3. Format digits > budget 故障（Abandoned）
    let expected_huge = oracle
        .step(&["fmt_huge_digits".into()], vec![], FrameMeter { budget: 100, fuel: 100 })
        .unwrap()
        .unwrap_err();
    let got_huge = native.step(&["fmt_huge_digits".into()], vec![], 100, 100).unwrap_err();
    assert_eq!(got_huge, expected_huge);
    assert_eq!(got_huge.site.to_string(), "fh:5");

    drop(native);
    drop(reference);
    drop(hosted_lib);
    drop(legacy_lib);
    fs::remove_dir_all(hosted_dir).unwrap();
    fs::remove_dir_all(legacy_dir).unwrap();
}

#[test]
fn hosted_extern_call_sync_host_requests_and_error_match_reference() {
    let header = serde_json::json!({
        "session": "native.extern",
        "entry": "run_extern",
        "layouts": {
            "bool": "Bool",
            "i32": "I32",
            "f32": {"Number": "F32"},
            "f64": {"Number": "F64"},
            "text": "Text",
            "unit": {"Record": {}},
            "color": {"Record": {"0": "f64", "1": "f64", "2": "f64", "3": "f64"}}
        },
        "resources": {
            "out_sum": ["i32", 0],
            "out_text": ["text", ""],
            "out_color": ["color", {"0": 0, "1": 0, "2": 0, "3": 0}],
            "in_f1": ["f32", u64::from(1.5f32.to_bits())],
            "in_f2": ["f32", u64::from(0.25f32.to_bits())],
            "in_f3": ["f32", u64::from(0.5f32.to_bits())],
            "in_f4": ["f32", u64::from(0.75f32.to_bits())],
            "$literal:[\"text\",\"HUD: \"]": ["text", "HUD: "],
            "$literal:[\"unit\",{}]": ["unit", {}]
        },
        "components": {},
        "installed": [],
        "before_resume": null,
        "budget": 256,
        "fuel": 256
    });
    let body = r#"
region run_extern {"signature":{"params":[],"result":"unit"},"slots":{"f1p":{"Inout":"f32"},"f2p":{"Inout":"f32"},"f3p":{"Inout":"f32"},"f4p":{"Inout":"f32"},"f1":{"Value":"f32"},"f2":{"Value":"f32"},"f3":{"Value":"f32"},"f4":{"Value":"f32"},"col":{"Value":"color"},"colp":{"Inout":"color"},"a":{"Value":"i32"},"b":{"Value":"i32"},"sum":{"Value":"i32"},"sump":{"Inout":"i32"},"tp":{"Inout":"text"},"t":{"Value":"text"},"echoed":{"Value":"text"},"outtp":{"Inout":"text"},"u":{"Value":"unit"},"up":{"Inout":"unit"}},"owner":null,"lower":null}
e:0 - Resource ["f1p","in_f1"]
e:1 ! Read ["f1","f1p"]
e:2 - Resource ["f2p","in_f2"]
e:3 ! Read ["f2","f2p"]
e:4 - Resource ["f3p","in_f3"]
e:5 ! Read ["f3","f3p"]
e:6 - Resource ["f4p","in_f4"]
e:7 ! Read ["f4","f4p"]
e:8 ! ExternCall ["col","test.rgba",["f1","f2","f3","f4"],true]
e:11 - Resource ["colp","out_color"]
e:12 ! Write ["colp","col"]
e:13 - Int ["a",-7]
e:14 - Int ["b",20]
e:15 ! ExternCall ["sum","test.add_i32",["a","b"],true]
e:18 - Resource ["sump","out_sum"]
e:19 ! Write ["sump","sum"]
e:20 - Resource ["tp","$literal:[\"text\",\"HUD: \"]"]
e:21 ! Read ["t","tp"]
e:22 ! ExternCall ["echoed","test.echo_text",["t","sum"],true]
e:25 - Resource ["outtp","out_text"]
e:26 ! Write ["outtp","echoed"]
e:27 ! ExternCall ["u","test.draw_box_rotated",["f1","f2","f3","f4","f1","f2","f3","f4","f1","col","a","b","sum","a"],true]
e:30 ! ExternCall ["u","test.draw_text_2d",["f1","f2","echoed","col","f4"],true]
e:33 - Resource ["up","$literal:[\"unit\",{}]"]
e:34 ! Read ["u","up"]
e:35 - Return "u"
region extern_err {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Value":"i32"},"r":{"Value":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
x:0 - Int ["a",1]
x:1 ! ExternCall ["r","test.fail",["a"],true]
x:4 - Resource ["up","$literal:[\"unit\",{}]"]
x:5 ! Read ["u","up"]
x:6 - Return "u"
region extern_unhandled {"signature":{"params":[],"result":"unit"},"slots":{"r":{"Value":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
y:0 ! ExternCall ["r","test.missing",[],true]
y:3 - Resource ["up","$literal:[\"unit\",{}]"]
y:4 ! Read ["u","up"]
y:5 - Return "u"
"#;

    let program: Program = format!("{header}{body}").parse().unwrap();
    let roots = [
        "run_extern".into(),
        "extern_err".into(),
        "extern_unhandled".into(),
    ];
    let hosted = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let legacy = faux_native::program::lower_all_native(&program, &roots).unwrap();
    let (_, source) = hosted.hosted_source().unwrap();
    assert!(source.contains("N6_HOST_IN(20,"), "带参 ExternCall 应走 N6_HOST_IN(20)");
    assert!(source.contains("N6_HOST(20,"), "零参 ExternCall 应走 N6_HOST(20)");

    let (hosted_lib, hosted_dir) = compile(&hosted, "extern-call");
    let (legacy_lib, legacy_dir) = compile(&legacy, "extern-call-legacy");
    let mut native = unsafe { Session::new(&program, &hosted, &hosted_lib).unwrap() };
    let mut reference = unsafe { Session::new(&program, &legacy, &legacy_lib).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();

    // Oracle 外部处理器
    let oracle_rgba: faux_exec::reference::ExternFn = |args| {
        let [r, g, b, a] = args else { return Err("bad args".into()) };
        let f = |v: &serde_json::Value| f32::from_bits(v.as_u64().unwrap() as u32) as f64;
        Ok(serde_json::json!({
            "0": f(r).to_bits(),
            "1": f(g).to_bits(),
            "2": f(b).to_bits(),
            "3": f(a).to_bits(),
        }))
    };
    let oracle_add: faux_exec::reference::ExternFn = |args| {
        let [a, b] = args else { return Err("bad args".into()) };
        Ok(serde_json::json!(a.as_i64().unwrap() + b.as_i64().unwrap()))
    };
    let oracle_echo: faux_exec::reference::ExternFn = |args| {
        let [t, n] = args else { return Err("bad args".into()) };
        Ok(serde_json::json!(format!("{}{}", t.as_str().unwrap(), n.as_i64().unwrap())))
    };
    let oracle_fail: faux_exec::reference::ExternFn = |_| Err("boom".into());
    oracle.register_extern("test.rgba", oracle_rgba);
    oracle.register_extern("test.add_i32", oracle_add);
    oracle.register_extern("test.echo_text", oracle_echo);
    oracle.register_extern("test.fail", oracle_fail);

    // RuntimeIds-based 外部处理器（同时挂到 hosted 与 legacy Session）
    let make_handler = |ids: &faux_runtime::RuntimeIds| -> faux_vm::ExternHandler {
        let f0 = ids.fields.resolve("0").unwrap();
        let f1 = ids.fields.resolve("1").unwrap();
        let f2 = ids.fields.resolve("2").unwrap();
        let f3 = ids.fields.resolve("3").unwrap();
        std::sync::Arc::new(move |name, args| match name {
            "test.rgba" => {
                let [
                    faux_runtime::Value::Word(r),
                    faux_runtime::Value::Word(g),
                    faux_runtime::Value::Word(b),
                    faux_runtime::Value::Word(a),
                ] = args else {
                    return Some(Err("bad rgba args".into()));
                };
                let w = |bits: u64| faux_runtime::Value::Word((f32::from_bits(bits as u32) as f64).to_bits());
                Some(Ok(faux_runtime::Value::Record(std::collections::BTreeMap::from([
                    (f0, w(*r)),
                    (f1, w(*g)),
                    (f2, w(*b)),
                    (f3, w(*a)),
                ]))))
            }
            "test.add_i32" => {
                let [faux_runtime::Value::Word(a), faux_runtime::Value::Word(b)] = args else {
                    return Some(Err("bad add args".into()));
                };
                let sum = (*a as i64) + (*b as i64);
                Some(Ok(faux_runtime::Value::Word(sum as u64)))
            }
            "test.echo_text" => {
                let [faux_runtime::Value::Text(t), faux_runtime::Value::Word(n)] = args else {
                    return Some(Err("bad echo args".into()));
                };
                Some(Ok(faux_runtime::Value::Text(format!("{t}{}", *n as i64))))
            }
            "test.fail" => Some(Err("boom".into())),
            _ => None,
        })
    };
    native.set_extern_handler(Some(make_handler(native.runtime_ids())));
    reference.set_extern_handler(Some(make_handler(reference.runtime_ids())));

    // 1. 正常执行：Color 返回值 + i32 负数参数/返回值 + Text 参数/返回值 + 14 参 HostRequest + 含 Text/Color HostRequest
    assert!(
        oracle
            .step(&["run_extern".into()], vec![], FrameMeter { budget: 256, fuel: 256 })
            .unwrap()
            .is_ok()
    );
    native.step(&["run_extern".into()], vec![], 256, 256).unwrap();
    reference.step(&["run_extern".into()], vec![], 256, 256).unwrap();

    for res in ["out_sum", "out_text", "out_color"] {
        let expected = oracle
            .world
            .read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource(res.into()),
                path: vec![],
            })
            .unwrap();
        assert_eq!(native.resource(res), expected, "hosted vs oracle: {res}");
        assert_eq!(native.resource(res), reference.resource(res), "hosted vs legacy: {res}");
    }
    assert_eq!(native.resource("out_sum"), serde_json::json!(13));
    assert_eq!(native.resource("out_text"), serde_json::json!("HUD: 13"));
    assert_eq!(native.host_requests, reference.host_requests, "HostRequest 须与旧路径逐位一致");
    assert_eq!(native.host_requests.len(), 2);
    assert_eq!(native.host_requests[0].call, "test.draw_box_rotated");
    assert_eq!(native.host_requests[0].args.len(), 14);
    assert_eq!(native.host_requests[1].call, "test.draw_text_2d");
    assert_eq!(native.host_requests[1].args.len(), 5);
    assert_eq!(
        native.host_requests[1].args[2],
        faux_runtime::Value::Text("HUD: 13".into())
    );
    assert_eq!(oracle.host_requests.len(), 2);
    assert_eq!(oracle.host_requests[0].call, "test.draw_box_rotated");
    assert_eq!(oracle.host_requests[1].call, "test.draw_text_2d");

    // 2. 外部回调返回 Err -> Fault::HostError，位点须与 Oracle/Legacy 一致（ordinal + 2 = x:3）
    let expected_err = oracle
        .step(&["extern_err".into()], vec![], FrameMeter { budget: 256, fuel: 256 })
        .unwrap()
        .unwrap_err();
    let got_err = native.step(&["extern_err".into()], vec![], 256, 256).unwrap_err();
    let ref_err = reference.step(&["extern_err".into()], vec![], 256, 256).unwrap_err();
    assert_eq!(got_err, expected_err);
    assert_eq!(got_err, ref_err);
    assert_eq!(got_err.kind, faux_exec::model::Fault::HostError);
    assert_eq!(got_err.site.to_string(), "x:3");

    // 3. 未拦截的非 unit 外部调用 -> Fault::HostError（位点 y:2）
    let expected_missing = oracle
        .step(&["extern_unhandled".into()], vec![], FrameMeter { budget: 256, fuel: 256 })
        .unwrap()
        .unwrap_err();
    let got_missing = native.step(&["extern_unhandled".into()], vec![], 256, 256).unwrap_err();
    let ref_missing = reference.step(&["extern_unhandled".into()], vec![], 256, 256).unwrap_err();
    assert_eq!(got_missing, expected_missing);
    assert_eq!(got_missing, ref_missing);
    assert_eq!(got_missing.kind, faux_exec::model::Fault::HostError);
    assert_eq!(got_missing.site.to_string(), "y:2");

    // 4. metered ExternCall 预算耗尽 -> Fault::Abandoned 在 phase 1（位点 y:1）
    let expected_budget = oracle
        .step(&["extern_unhandled".into()], vec![], FrameMeter { budget: 0, fuel: 0 })
        .unwrap()
        .unwrap_err();
    let got_budget = native.step(&["extern_unhandled".into()], vec![], 0, 0).unwrap_err();
    assert_eq!(got_budget, expected_budget);
    assert_eq!(got_budget.kind, faux_exec::model::Fault::Abandoned);
    assert_eq!(got_budget.site.to_string(), "y:1");

    drop(native);
    drop(reference);
    drop(hosted_lib);
    drop(legacy_lib);
    fs::remove_dir_all(hosted_dir).unwrap();
    fs::remove_dir_all(legacy_dir).unwrap();
}

/// 构造共享世界里的托管区域会话（部分函数走区域原生入口，其余函数走快速 VM），供跨引擎对照使用。
fn shared_hosted_session(
    program: &Program,
    hosted_roots: &[String],
    tag: &str,
) -> (faux_vm::Code, faux_native::program::Image, std::rc::Rc<Library>, faux_exec::abi::SessionPlan, PathBuf) {
    use faux_exec::abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan};
    use faux_native::program::{lower_shared_hosted, lower_table};
    let mut image = lower_shared_hosted(program, hosted_roots, true).unwrap();
    let sealed = image.symbols.clone();
    let table_image = lower_table(program, hosted_roots, &image).unwrap();
    let table_symbols = table_image.symbols.clone();
    let mut entries = Vec::new();
    for name in hosted_roots {
        let sym = format!("region{}", sealed[name]);
        entries.push((
            EntryKey {
                region: name.clone(),
                instance: vec![],
                domain: Domain::Sim,
                meter: Meter::Base,
                kind: EntryKind::Root,
            },
            Binding::Signed(sym),
        ));
    }
    let plan = SessionPlan { session: program.config.session.clone(), entries };
    image.append_table(table_image);
    let rejected = image.select_shared_hosted(program, &plan, &sealed, &table_symbols);
    assert!(rejected.is_empty(), "共享世界托管入口不应被拒：{rejected:?}");
    let (library, dir) = compile(&image, tag);
    let mut code = faux_vm::compile(program).unwrap();
    if let Some(base) = image.base_ids() {
        code.set_base_ids(base.clone());
    }
    (code, image, std::rc::Rc::new(library), plan, dir)
}

#[test]
fn scalar_call_preserves_host_callbacks_and_retries_after_faults() {
    use faux_exec::abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan};
    use faux_exec::model::Fault;
    use faux_native::program::{lower_shared_hosted, run::MixedTable};
    let program: Program = r#"{"session":"scalar.callback","entry":"main","layouts":{"bool":"Bool","i32":"I32","text":"Text"},"resources":{"msg":["text","a"]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region append {"signature":{"params":[["x",{"Value":"i32"}]],"result":"i32"},"slots":{"p":{"Inout":"text"},"s":{"Value":"text"},"v":{"Value":"text"}},"owner":null,"lower":null}
child:0 - Resource ["p","msg"]
child:1 ! Read ["s","p"]
child:2 ! Builtin ["v","TextConcat",["s","s"],false]
child:5 ! Write ["p","v"]
child:6 ! Charge {"node":"child","ordinal":6}
child:7 - Return "x"
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":"patch","lower":null}
main:0 - Int ["n",-23]
main:1 ! Call ["n","append",{"x":"n"}]
main:4 - Return "n"
"#.parse().unwrap();
    let mut image = lower_shared_hosted(&program, &["append".into()], true).unwrap();
    image.attach_region_fields();
    let symbols = image.symbols.clone();
    let plan = SessionPlan { session: program.config.session.clone(), entries: vec![(
        EntryKey { region: "append".into(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind: EntryKind::Call },
        Binding::Signed(format!("region{}", symbols["append"])),
    )] };
    assert!(image.select_shared_hosted(&program, &plan, &symbols, &Default::default()).is_empty());
    let (library, dir) = compile(&image, "scalar-callback");
    let table = MixedTable { program: &program, library: std::rc::Rc::new(library), sites: image.sites.clone().into(), image: &image };
    let (mut code, report) = faux_vm::compile_optimized(&program, faux_vm::Passes::NONE, Default::default()).unwrap();
    assert!(report.optimized.iter().any(|name| name == "main"));
    code.set_base_ids(image.base_ids().unwrap().clone());
    let mut session = unsafe { table.session(&code, &plan) }.unwrap();
    let main = session.link("main").unwrap();
    let mut oracle = Oracle::new(&program).unwrap();
    for (budget, fuel, fault) in [(1, 1, Some(Fault::Abandoned)), (2, 1, Some(Fault::FuelExhausted)), (2, 2, None)] {
        let expected = oracle.step(&["main".into()], vec![], FrameMeter { budget, fuel }).unwrap();
        assert_eq!(expected.as_ref().err().map(|failure| &failure.kind), fault.as_ref());
        let mut meter = FrameMeter { budget, fuel };
        let mut frame = session.begin(0, vec![], &mut meter).unwrap();
        match (expected, frame.enter_root(&main).unwrap()) {
            (Err(a), Err(b)) => {
                assert_eq!((a.kind, a.site, a.frame, a.segment), (b.kind, b.site, b.frame, b.segment));
                assert!(frame.commit().is_err());
                assert_eq!(session.snapshot().resources["msg"], "a");
            }
            (Ok(_), Ok(faux_vm::MixedOutcome::Returned(n))) => {
                assert_eq!(n, -23);
                assert_eq!((frame.meter().budget, frame.meter().fuel), (0, 0));
                frame.commit().unwrap();
                assert_eq!(session.snapshot().resources["msg"], "aa");
            }
            _ => panic!("原生调用结果不符"),
        }
    }
    drop(session);
    drop(table);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_array_push_metered_budget_and_fuel_exhaustion() {
    let program: Program = r#"{"session":"native.push.meter","entry":"push_one","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"arr":{"Array":"i32"},"box":{"Record":{"xs":"arr"}}},"resources":{"box":["box",{"xs":[]}]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region push_one {"signature":{"params":[],"result":"unit"},"slots":{"bp":{"Inout":"box"},"xs":{"Inout":"arr"},"v":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
p:0 - Resource ["bp","box"]
p:1 ! Field ["xs","bp","xs"]
p:2 - Int ["v",42]
p:3 ! Builtin ["u","ArrayPush",["xs","v"],true]
p:6 - Return "u"
region mod_caller {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":"mod_a","lower":null}
c:0 ! Call ["u","push_one",{}]
c:3 - Return "u"
"#
    .parse()
    .unwrap();
    // 1) 根入口预算为 0：第 1 相（p:4）报 Abandoned，长度与慢路径计数均不变。
    let root_image = lower_all_native_hosted(&program, &["push_one".into()], &["push_one".into()]).unwrap();
    let (root_lib, root_dir) = compile(&root_image, "push-meter-root");
    let mut native = unsafe { Session::new(&program, &root_image, &root_lib).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let expected = oracle.step(&["push_one".into()], vec![], FrameMeter { budget: 0, fuel: 8 }).unwrap().unwrap_err();
    let got = native.step(&["push_one".into()], vec![], 0, 8).unwrap_err();
    assert_eq!(got, expected);
    assert_eq!(got.kind, faux_exec::model::Fault::Abandoned);
    assert_eq!(got.site.to_string(), "p:4");
    assert_eq!(native.resource("box"), serde_json::json!({"xs": []}));
    assert_eq!(native.region_counts().array_pushes, 0);
    drop(native);
    drop(root_lib);
    fs::remove_dir_all(root_dir).unwrap();

    // 2) 模组调用者进入托管调用入口（call->metered == 1）：调用扣完 1 燃料后进入 push_one 时燃料为 0，
    // 第 1 相（p:4）报 FuelExhausted，长度与计数器不变。
    let call_image = lower_all_native_hosted(&program, &["mod_caller".into()], &["push_one".into()]).unwrap();
    let (call_lib, call_dir) = compile(&call_image, "push-meter-call");
    let mut native = unsafe { Session::new(&program, &call_image, &call_lib).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let expected = oracle.step(&["mod_caller".into()], vec![], FrameMeter { budget: 8, fuel: 1 }).unwrap().unwrap_err();
    let got = native.step(&["mod_caller".into()], vec![], 8, 1).unwrap_err();
    assert_eq!(got, expected);
    assert_eq!(got.kind, faux_exec::model::Fault::FuelExhausted);
    assert_eq!(got.site.to_string(), "p:4");
    assert_eq!(native.resource("box"), serde_json::json!({"xs": []}));
    assert_eq!(native.region_counts().array_pushes, 0);
    // 燃料给够（2）则成功追加。
    assert!(oracle.step(&["mod_caller".into()], vec![], FrameMeter { budget: 8, fuel: 2 }).unwrap().is_ok());
    native.step(&["mod_caller".into()], vec![], 8, 2).unwrap();
    assert_eq!(native.resource("box"), serde_json::json!({"xs": [42]}));
    assert_eq!(native.region_counts().array_pushes, 1);
    drop(native);
    drop(call_lib);
    fs::remove_dir_all(call_dir).unwrap();
}

#[test]
fn hosted_array_push_meter_boundary_sweep_matches_exec() {
    let program: Program = r#"{"session":"native.push.sweep","entry":"base_caller","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"arr":{"Array":"i32"},"box":{"Record":{"xs":"arr","n":"i32"}}},"resources":{"box":["box",{"xs":[],"n":0}]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region push_loop {"signature":{"params":[],"result":"unit"},"slots":{"bp":{"Inout":"box"},"xs":{"Inout":"arr"},"xs_ro":{"ReadOnly":"arr"},"np":{"Inout":"i32"},"i":{"Value":"i32"},"one":{"Value":"i32"},"five":{"Value":"i32"},"cond":{"Value":"bool"},"len":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
l:0 - Resource ["bp","box"]
l:1 ! Field ["xs","bp","xs"]
l:2 - Int ["i",0]
l:3 - Int ["one",1]
l:4 - Int ["five",5]
l:5 ! Numeric ["cond","Lt","i","five"]
l:6 - Branch ["cond","l:7","l:13"]
l:7 ! Builtin ["u","ArrayPush",["xs","i"],true]
l:10 ! Numeric ["i","Add","i","one"]
l:11 ! Back "l:5"
l:13 - BorrowRead ["xs_ro","xs"]
l:14 ! Builtin ["len","ArrayLength",["xs_ro"],true]
l:17 ! Field ["np","bp","n"]
l:18 ! Write ["np","len"]
l:19 - Const ["u",{}]
l:20 - Return "u"
region base_caller {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
b:0 ! Call ["u","push_loop",{}]
b:3 - Return "u"
region mod_caller {"signature":{"params":[],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":"mod_a","lower":null}
m:0 ! Call ["u","push_loop",{}]
m:3 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["base_caller".into(), "mod_caller".into()];
    let image = lower_all_native_hosted(&program, &roots, &["push_loop".into()]).unwrap();
    let (library, dir) = compile(&image, "push-sweep");
    for caller in ["base_caller", "mod_caller"] {
        // 预算扫描（0..=16，燃料充足）
        for budget in 0..=16u64 {
            let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
            let mut oracle = Oracle::new(&program).unwrap();
            let got = native.step(&[caller.into()], vec![], budget, 100);
            let exp = oracle.step(&[caller.into()], vec![], FrameMeter { budget, fuel: 100 }).unwrap().map(|_| ());
            assert_eq!(got, exp, "caller={caller} budget={budget} 故障不一致");
            let expected_res = oracle.world.read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource("box".into()), path: vec![],
            }).unwrap();
            assert_eq!(native.resource("box"), expected_res, "caller={caller} budget={budget} 状态不一致");
        }
        // 燃料扫描（0..=16，预算充足）：base_caller 非受计始终成功，mod_caller 受计逐位匹配。
        for fuel in 0..=16u64 {
            let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
            let mut oracle = Oracle::new(&program).unwrap();
            let got = native.step(&[caller.into()], vec![], 100, fuel);
            let exp = oracle.step(&[caller.into()], vec![], FrameMeter { budget: 100, fuel }).unwrap().map(|_| ());
            assert_eq!(got, exp, "caller={caller} fuel={fuel} 故障不一致");
            let expected_res = oracle.world.read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource("box".into()), path: vec![],
            }).unwrap();
            assert_eq!(native.resource("box"), expected_res, "caller={caller} fuel={fuel} 状态不一致");
        }
    }
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_array_push_types_match_exec_and_shared_vm() {
    let neg_f32 = u64::from((-3.25f32).to_bits());
    let neg_f64 = (-12.75f64).to_bits();
    let neg_fix: i64 = -(3i64 << 32) - (1i64 << 31); // -3.5
    let header = serde_json::json!({
        "session": "native.push.types",
        "entry": "push_all",
        "layouts": {
            "bool": "Bool",
            "i8": {"Number": {"Integer": {"bits": 8, "signed": true, "overflow": "Check"}}},
            "i16": {"Number": {"Integer": {"bits": 16, "signed": true, "overflow": "Check"}}},
            "i32": "I32",
            "i64": "I64",
            "f32": {"Number": "F32"},
            "f64": {"Number": "F64"},
            "fix": {"Number": "Fix"},
            "entity": "Entity",
            "unit": {"Record": {}},
            "tag": {"Record": {"v": "i32"}},
            "item": {"Record": {
                "a_i8": "i8",
                "b_i16": "i16",
                "c_i32": "i32",
                "d_i64": "i64",
                "e_f32": "f32",
                "f_f64": "f64",
                "g_bool": "bool",
                "h_ent": "entity",
                "i_fix": "fix"
            }},
            "arr_item": {"Array": "item"},
            "arr_i64": {"Array": "i64"},
            "arr_f32": {"Array": "f32"},
            "arr_f64": {"Array": "f64"},
            "arr_bool": {"Array": "bool"},
            "arr_ent": {"Array": "entity"},
            "arr_fix": {"Array": "fix"},
            "store": {"Record": {
                "items": "arr_item",
                "i64s": "arr_i64",
                "f32s": "arr_f32",
                "f64s": "arr_f64",
                "bools": "arr_bool",
                "ents": "arr_ent",
                "fixs": "arr_fix"
            }},
            "check_out": {"Record": {
                "got_i8": "i8",
                "got_i16": "i16",
                "got_i32": "i32",
                "got_i64": "i64",
                "got_f32": "f32",
                "got_f64": "f64",
                "got_bool": "bool",
                "got_ent": "entity",
                "got_fix": "fix",
                "has_i64": "bool",
                "has_f32": "bool",
                "has_f64": "bool",
                "has_bool": "bool",
                "has_ent": "bool",
                "has_fix": "bool"
            }}
        },
        "resources": {
            "store": ["store", {
                "items": [], "i64s": [], "f32s": [], "f64s": [], "bools": [], "ents": [], "fixs": []
            }],
            "in_ent": ["entity", 1],
            "out": ["check_out", {
                "got_i8": 0, "got_i16": 0, "got_i32": 0, "got_i64": 0,
                "got_f32": 0, "got_f64": 0, "got_bool": false, "got_ent": 1, "got_fix": 0,
                "has_i64": false, "has_f32": false, "has_f64": false,
                "has_bool": false, "has_ent": false, "has_fix": false
            }]
        },
        "components": {"tag": "tag"},
        "installed": [[1, "tag", {"v": 1}]],
        "before_resume": null,
        "budget": 512,
        "fuel": 512
    });
    let body = format!(r#"
region push_all {{"signature":{{"params":[],"result":"unit"}},"slots":{{"sp":{{"Inout":"store"}},"ep_in":{{"Inout":"entity"}},"ip":{{"Inout":"arr_item"}},"p64":{{"Inout":"arr_i64"}},"pf32":{{"Inout":"arr_f32"}},"pf64":{{"Inout":"arr_f64"}},"pb":{{"Inout":"arr_bool"}},"pe":{{"Inout":"arr_ent"}},"pfx":{{"Inout":"arr_fix"}},"v8":{{"Value":"i8"}},"v16":{{"Value":"i16"}},"v32":{{"Value":"i32"}},"v64":{{"Value":"i64"}},"vf32":{{"Value":"f32"}},"vf64":{{"Value":"f64"}},"vb":{{"Value":"bool"}},"ve":{{"Value":"entity"}},"vfx":{{"Value":"fix"}},"rec":{{"Value":"item"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
p:0 - Resource ["sp","store"]
p:1 ! Field ["ip","sp","items"]
p:2 ! Field ["p64","sp","i64s"]
p:3 ! Field ["pf32","sp","f32s"]
p:4 ! Field ["pf64","sp","f64s"]
p:5 ! Field ["pb","sp","bools"]
p:6 ! Field ["pe","sp","ents"]
p:7 ! Field ["pfx","sp","fixs"]
p:8 - Const ["v8",12]
p:9 - Const ["v16",300]
p:10 - Int ["v32",-42]
p:11 - Const ["v64",-9000000000]
p:12 - Const ["vf32",{neg_f32}]
p:13 - Const ["vf64",{neg_f64}]
p:14 - Const ["vb",true]
p:15 - Resource ["ep_in","in_ent"]
p:150 ! Read ["ve","ep_in"]
p:16 - Const ["vfx",{neg_fix}]
p:17 - PackRecord ["rec",{{"a_i8":"v8","b_i16":"v16","c_i32":"v32","d_i64":"v64","e_f32":"vf32","f_f64":"vf64","g_bool":"vb","h_ent":"ve","i_fix":"vfx"}}]
p:18 ! Builtin ["u","ArrayPush",["ip","rec"],true]
p:21 ! Builtin ["u","ArrayPush",["p64","v64"],true]
p:24 ! Builtin ["u","ArrayPush",["pf32","vf32"],true]
p:27 ! Builtin ["u","ArrayPush",["pf64","vf64"],true]
p:30 ! Builtin ["u","ArrayPush",["pb","vb"],true]
p:33 ! Builtin ["u","ArrayPush",["pe","ve"],true]
p:36 ! Builtin ["u","ArrayPush",["pfx","vfx"],true]
p:39 - Return "u"
region vm_check {{"signature":{{"params":[],"result":"unit"}},"slots":{{"sp":{{"Inout":"store"}},"op":{{"Inout":"check_out"}},"ip":{{"Inout":"arr_item"}},"p64":{{"Inout":"arr_i64"}},"pf32":{{"Inout":"arr_f32"}},"pf64":{{"Inout":"arr_f64"}},"pb":{{"Inout":"arr_bool"}},"pe":{{"Inout":"arr_ent"}},"pfx":{{"Inout":"arr_fix"}},"p64r":{{"ReadOnly":"arr_i64"}},"pf32r":{{"ReadOnly":"arr_f32"}},"pf64r":{{"ReadOnly":"arr_f64"}},"pbr":{{"ReadOnly":"arr_bool"}},"per":{{"ReadOnly":"arr_ent"}},"pfxr":{{"ReadOnly":"arr_fix"}},"zero":{{"Value":"i32"}},"el":{{"Inout":"item"}},"f8":{{"Inout":"i8"}},"f16":{{"Inout":"i16"}},"f32i":{{"Inout":"i32"}},"f64i":{{"Inout":"i64"}},"ff32":{{"Inout":"f32"}},"ff64":{{"Inout":"f64"}},"fb":{{"Inout":"bool"}},"fe":{{"Inout":"entity"}},"ffx":{{"Inout":"fix"}},"g8":{{"Value":"i8"}},"g16":{{"Value":"i16"}},"g32":{{"Value":"i32"}},"g64":{{"Value":"i64"}},"gf32":{{"Value":"f32"}},"gf64":{{"Value":"f64"}},"gb":{{"Value":"bool"}},"ge":{{"Value":"entity"}},"gfx":{{"Value":"fix"}},"c64":{{"Value":"i64"}},"cf32":{{"Value":"f32"}},"cf64":{{"Value":"f64"}},"cb":{{"Value":"bool"}},"ce":{{"Value":"entity"}},"cfx":{{"Value":"fix"}},"h64":{{"Value":"bool"}},"hf32":{{"Value":"bool"}},"hf64":{{"Value":"bool"}},"hb":{{"Value":"bool"}},"he":{{"Value":"bool"}},"hfx":{{"Value":"bool"}},"res":{{"Value":"check_out"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
v:0 - Resource ["sp","store"]
v:1 ! Field ["ip","sp","items"]
v:2 - Int ["zero",0]
v:3 ! Index ["el","ip","zero"]
v:4 ! Field ["f8","el","a_i8"]
v:5 ! Read ["g8","f8"]
v:6 ! Field ["f16","el","b_i16"]
v:7 ! Read ["g16","f16"]
v:8 ! Field ["f32i","el","c_i32"]
v:9 ! Read ["g32","f32i"]
v:10 ! Field ["f64i","el","d_i64"]
v:11 ! Read ["g64","f64i"]
v:12 ! Field ["ff32","el","e_f32"]
v:13 ! Read ["gf32","ff32"]
v:14 ! Field ["ff64","el","f_f64"]
v:15 ! Read ["gf64","ff64"]
v:16 ! Field ["fb","el","g_bool"]
v:17 ! Read ["gb","fb"]
v:18 ! Field ["fe","el","h_ent"]
v:19 ! Read ["ge","fe"]
v:20 ! Field ["ffx","el","i_fix"]
v:21 ! Read ["gfx","ffx"]
v:22 ! Field ["p64","sp","i64s"]
v:23 - BorrowRead ["p64r","p64"]
v:24 - Const ["c64",-9000000000]
v:25 ! Builtin ["h64","ArrayContains",["p64r","c64"],true]
v:28 ! Field ["pf32","sp","f32s"]
v:29 - BorrowRead ["pf32r","pf32"]
v:30 - Const ["cf32",{neg_f32}]
v:31 ! Builtin ["hf32","ArrayContains",["pf32r","cf32"],true]
v:34 ! Field ["pf64","sp","f64s"]
v:35 - BorrowRead ["pf64r","pf64"]
v:36 - Const ["cf64",{neg_f64}]
v:37 ! Builtin ["hf64","ArrayContains",["pf64r","cf64"],true]
v:40 ! Field ["pb","sp","bools"]
v:41 - BorrowRead ["pbr","pb"]
v:42 - Const ["cb",true]
v:43 ! Builtin ["hb","ArrayContains",["pbr","cb"],true]
v:46 ! Field ["pe","sp","ents"]
v:47 - BorrowRead ["per","pe"]
v:48 - Const ["ce",1]
v:49 ! Builtin ["he","ArrayContains",["per","ce"],true]
v:52 ! Field ["pfx","sp","fixs"]
v:53 - BorrowRead ["pfxr","pfx"]
v:54 - Const ["cfx",{neg_fix}]
v:55 ! Builtin ["hfx","ArrayContains",["pfxr","cfx"],true]
v:58 - PackRecord ["res",{{"got_i8":"g8","got_i16":"g16","got_i32":"g32","got_i64":"g64","got_f32":"gf32","got_f64":"gf64","got_bool":"gb","got_ent":"ge","got_fix":"gfx","has_i64":"h64","has_f32":"hf32","has_f64":"hf64","has_bool":"hb","has_ent":"he","has_fix":"hfx"}}]
v:59 - Resource ["op","out"]
v:60 ! Write ["op","res"]
v:61 - Const ["u",{{}}]
v:62 - Return "u"
"#);
    let program: Program = format!("{header}\n{body}").parse().unwrap();

    // 1) exec 参考实现
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&["push_all".into(), "vm_check".into()], vec![], FrameMeter { budget: 512, fuel: 512 }).unwrap().unwrap();
    let oracle_store = oracle.world.read(&faux_exec::model::Place { root: faux_exec::model::Root::Resource("store".into()), path: vec![] }).unwrap();
    let oracle_out = oracle.world.read(&faux_exec::model::Place { root: faux_exec::model::Root::Resource("out".into()), path: vec![] }).unwrap();

    // 2) 纯快速 VM
    let vm_code = faux_vm::compile(&program).unwrap();
    let mut vm = vm_code.mixed_session();
    let vm_push = vm.link("push_all").unwrap();
    let vm_check = vm.link("vm_check").unwrap();
    let mut meter = FrameMeter { budget: 512, fuel: 512 };
    let mut frame = vm.begin(0, vec![], &mut meter).unwrap();
    frame.enter_root(&vm_push).unwrap().unwrap();
    frame.enter_root(&vm_check).unwrap().unwrap();
    frame.commit().unwrap();
    assert_eq!(vm.snapshot().resources["store"], oracle_store);
    assert_eq!(vm.snapshot().resources["out"], oracle_out);

    // 3) 共享世界：push_all 走区域内追加，vm_check 走快速 VM 读回并校验 ArrayContains。
    let (code, image, library, plan, dir) = shared_hosted_session(&program, &["push_all".into()], "push-types-shared");
    let (_, src) = image.hosted_source().unwrap();
    assert!(image.fallbacks.is_empty(), "{:?}", image.fallbacks);
    // 两个版本都从优化形发射，追加直接写尾页；实际次数在后面按计数器核对。
    assert_eq!(src.matches("view->tail.stamps[row] = ++*ctx->witness").count(), 2 * 7, "push_all 必须走区域内追加");
    let table = faux_native::program::run::MixedTable {
        program: &program,
        image: &image,
        library,
        sites: image.sites.clone().into(),
    };
    let mut shared = unsafe { table.session(&code, &plan) }.unwrap();
    let push_entry = shared.link("push_all").unwrap();
    let check_entry = shared.link("vm_check").unwrap();
    let mut meter = FrameMeter { budget: 512, fuel: 512 };
    let mut frame = shared.begin(0, vec![], &mut meter).unwrap();
    frame.enter_root(&push_entry).unwrap().unwrap();
    frame.enter_root(&check_entry).unwrap().unwrap();
    frame.commit().unwrap();
    let snap = shared.snapshot();
    assert_eq!(shared.native_world().region_counts().array_pushes, 7, "push_all 的 7 个资源数组追加都应走区域内追加");
    assert_eq!(snap.resources["store"], oracle_store);
    assert_eq!(snap.resources["out"], oracle_out);
    for key in ["has_i64", "has_f32", "has_f64", "has_bool", "has_ent", "has_fix"] {
        assert_eq!(snap.resources["out"][key], serde_json::json!(true), "{key} 应为 true");
    }
    drop(shared);
    drop(table);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_array_push_narrow_signed_integers_match_vm_readback_and_contains() {
    let header = serde_json::json!({
        "session": "native.push.narrow",
        "entry": "push_narrow",
        "layouts": {
            "bool": "Bool",
            "i8": {"Number": {"Integer": {"bits": 8, "signed": true, "overflow": "Check"}}},
            "i16": {"Number": {"Integer": {"bits": 16, "signed": true, "overflow": "Check"}}},
            "i32": "I32",
            "unit": {"Record": {}},
            "arr_i8": {"Array": "i8"},
            "arr_i16": {"Array": "i16"},
            "arr_i32": {"Array": "i32"},
            "store": {"Record": {"a8": "arr_i8", "a16": "arr_i16", "a32": "arr_i32"}},
            "out": {"Record": {"g8": "i8", "g16": "i16", "g32": "i32", "eq8": "bool", "eq16": "bool", "h8": "bool", "h16": "bool", "h32": "bool"}}
        },
        "resources": {
            "store": ["store", {"a8": [], "a16": [], "a32": []}],
            "out": ["out", {"g8": 0, "g16": 0, "g32": 0, "eq8": false, "eq16": false, "h8": false, "h16": false, "h32": false}]
        },
        "components": {},
        "installed": [],
        "before_resume": null,
        "budget": 512,
        "fuel": 512
    });
    let body = r#"
region push_narrow {"signature":{"params":[],"result":"unit"},"slots":{"sp":{"Inout":"store"},"p8":{"Inout":"arr_i8"},"p16":{"Inout":"arr_i16"},"p32":{"Inout":"arr_i32"},"v8":{"Value":"i8"},"v16":{"Value":"i16"},"v32":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
p:0 - Resource ["sp","store"]
p:1 ! Field ["p8","sp","a8"]
p:2 ! Field ["p16","sp","a16"]
p:3 ! Field ["p32","sp","a32"]
p:4 - Const ["v8",-7]
p:5 - Const ["v16",-300]
p:6 - Int ["v32",-42]
p:7 ! Builtin ["u","ArrayPush",["p8","v8"],true]
p:10 ! Builtin ["u","ArrayPush",["p16","v16"],true]
p:13 ! Builtin ["u","ArrayPush",["p32","v32"],true]
p:16 - Return "u"
region vm_check {"signature":{"params":[],"result":"unit"},"slots":{"sp":{"Inout":"store"},"op":{"Inout":"out"},"p8":{"Inout":"arr_i8"},"p16":{"Inout":"arr_i16"},"p32":{"Inout":"arr_i32"},"r8":{"ReadOnly":"arr_i8"},"r16":{"ReadOnly":"arr_i16"},"r32":{"ReadOnly":"arr_i32"},"z":{"Value":"i32"},"e8":{"Inout":"i8"},"e16":{"Inout":"i16"},"e32":{"Inout":"i32"},"g8":{"Value":"i8"},"g16":{"Value":"i16"},"g32":{"Value":"i32"},"c8":{"Value":"i8"},"c16":{"Value":"i16"},"c32":{"Value":"i32"},"eq8":{"Value":"bool"},"eq16":{"Value":"bool"},"h8":{"Value":"bool"},"h16":{"Value":"bool"},"h32":{"Value":"bool"},"res":{"Value":"out"},"u":{"Value":"unit"}},"owner":null,"lower":null}
v:0 - Resource ["sp","store"]
v:1 - Int ["z",0]
v:2 ! Field ["p8","sp","a8"]
v:3 ! Index ["e8","p8","z"]
v:4 ! Read ["g8","e8"]
v:5 - BorrowRead ["r8","p8"]
v:6 - Const ["c8",-7]
v:61 - Equal ["eq8","g8","c8",false]
v:7 ! Builtin ["h8","ArrayContains",["r8","c8"],true]
v:10 ! Field ["p16","sp","a16"]
v:11 ! Index ["e16","p16","z"]
v:12 ! Read ["g16","e16"]
v:13 - BorrowRead ["r16","p16"]
v:14 - Const ["c16",-300]
v:141 - Equal ["eq16","g16","c16",false]
v:15 ! Builtin ["h16","ArrayContains",["r16","c16"],true]
v:18 ! Field ["p32","sp","a32"]
v:19 ! Index ["e32","p32","z"]
v:20 ! Read ["g32","e32"]
v:21 - BorrowRead ["r32","p32"]
v:22 - Int ["c32",-42]
v:23 ! Builtin ["h32","ArrayContains",["r32","c32"],true]
v:26 - PackRecord ["res",{"g8":"g8","g16":"g16","g32":"g32","eq8":"eq8","eq16":"eq16","h8":"h8","h16":"h16","h32":"h32"}]
v:27 - Resource ["op","out"]
v:28 ! Write ["op","res"]
v:29 - Const ["u",{}]
v:30 - Return "u"
"#;
    let program: Program = format!("{header}\n{body}").parse().unwrap();
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&["push_narrow".into(), "vm_check".into()], vec![], FrameMeter { budget: 512, fuel: 512 }).unwrap().unwrap();
    let oracle_out = oracle.world.read(&faux_exec::model::Place { root: faux_exec::model::Root::Resource("out".into()), path: vec![] }).unwrap();

    let (code, image, library, plan, dir) = shared_hosted_session(&program, &["push_narrow".into()], "push-narrow-shared");
    let table = faux_native::program::run::MixedTable {
        program: &program,
        image: &image,
        library,
        sites: image.sites.clone().into(),
    };
    let mut shared = unsafe { table.session(&code, &plan) }.unwrap();
    let push_entry = shared.link("push_narrow").unwrap();
    let check_entry = shared.link("vm_check").unwrap();
    let mut meter = FrameMeter { budget: 512, fuel: 512 };
    let mut frame = shared.begin(0, vec![], &mut meter).unwrap();
    frame.enter_root(&push_entry).unwrap().unwrap();
    frame.enter_root(&check_entry).unwrap().unwrap();
    frame.commit().unwrap();
    let snap = shared.snapshot();
    let pushes = shared.native_world().region_counts().array_pushes;
    let store_place = faux_runtime::Place {
        root: faux_runtime::Root::Resource(shared.runtime_ids().resources.resolve("store").unwrap()),
        path: vec![],
    };
    let a32_field = shared.native_world().project(&store_place, faux_runtime::Step::Field(shared.runtime_ids().fields.resolve("a32").unwrap())).unwrap();
    let rt_contains_neg32 = shared.native_world().array_contains(&a32_field, &faux_runtime::Value::Word((-42i64) as u64)).unwrap();
    drop(shared);
    drop(table);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(pushes, 3, "push_narrow 的 3 个数组追加必须真正走区域内追加");
    assert_eq!(snap.resources["out"], oracle_out);
    assert!(rt_contains_neg32, "运行时对规范 64 位补码 -42i32 的 array_contains 应为真");
}

#[test]
fn hosted_array_push_thousand_elements_uses_in_region_fast_path() {
    let program: Program = r#"{"session":"native.push.thousand","entry":"rebuild","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"pair":{"Record":{"x":"i32","y":"i32"}},"arr_i32":{"Array":"i32"},"arr_pair":{"Array":"pair"},"vis":{"Record":{"xs":"arr_i32","pairs":"arr_pair","tick":"i32","len":"i32","sample_x":"i32","sample_y":"i32"}}},"resources":{"vis":["vis",{"xs":[1,2,3],"pairs":[],"tick":0,"len":0,"sample_x":0,"sample_y":0}]},"components":{},"installed":[],"before_resume":null,"budget":16384,"fuel":16384}
region rebuild {"signature":{"params":[],"result":"unit"},"slots":{"vp":{"Inout":"vis"},"xs":{"Inout":"arr_i32"},"xs_ro":{"ReadOnly":"arr_i32"},"ps":{"Inout":"arr_pair"},"tp":{"Inout":"i32"},"lp":{"Inout":"i32"},"sxp":{"Inout":"i32"},"syp":{"Inout":"i32"},"tick":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"i":{"Value":"i32"},"cond":{"Value":"bool"},"val":{"Value":"i32"},"pair":{"Value":"pair"},"len":{"Value":"i32"},"idx":{"Value":"i32"},"el_x":{"Inout":"i32"},"el_p":{"Inout":"pair"},"got_pair":{"Value":"pair"},"got_pair_loc":{"Inout":"pair"},"el_py":{"Inout":"i32"},"sx":{"Value":"i32"},"sy":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
r:0 - Resource ["vp","vis"]
r:1 ! Field ["tp","vp","tick"]
r:2 ! Read ["tick","tp"]
r:3 - Int ["one",1]
r:4 ! Numeric ["tick","Add","tick","one"]
r:5 ! Write ["tp","tick"]
r:6 ! Field ["xs","vp","xs"]
r:7 ! Field ["ps","vp","pairs"]
r:8 ! Builtin ["u","ArrayClear",["xs"],true]
r:11 ! Builtin ["u","ArrayClear",["ps"],true]
r:14 - Int ["i",0]
r:15 - Int ["limit",1050]
r:16 ! Numeric ["cond","Lt","i","limit"]
r:17 - Branch ["cond","r:18","r:27"]
r:18 ! Numeric ["val","Add","i","tick"]
r:19 ! Builtin ["u","ArrayPush",["xs","val"],true]
r:22 - PackRecord ["pair",{"x":"i","y":"val"}]
r:23 ! Builtin ["u","ArrayPush",["ps","pair"],true]
r:26 ! Numeric ["i","Add","i","one"]
r:260 ! Back "r:16"
r:27 - BorrowRead ["xs_ro","xs"]
r:28 ! Builtin ["len","ArrayLength",["xs_ro"],true]
r:31 ! Field ["lp","vp","len"]
r:32 ! Write ["lp","len"]
r:33 - Int ["idx",1049]
r:34 ! Index ["el_x","xs","idx"]
r:35 ! Read ["sx","el_x"]
r:36 ! Index ["el_p","ps","idx"]
r:361 ! Read ["got_pair","el_p"]
r:362 - Local ["got_pair_loc","got_pair"]
r:37 ! Field ["el_py","got_pair_loc","y"]
r:38 ! Read ["sy","el_py"]
r:39 ! Field ["sxp","vp","sample_x"]
r:40 ! Write ["sxp","sx"]
r:41 ! Field ["syp","vp","sample_y"]
r:42 ! Write ["syp","sy"]
r:43 - Const ["u",{}]
r:44 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["rebuild".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "push-thousand");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let pages_per_array = 1050usize.div_ceil(64) as u64; // 17
    for frame in 0..3u64 {
        oracle.step(&roots, vec![], FrameMeter { budget: 16384, fuel: 16384 }).unwrap().unwrap();
        native.step(&roots, vec![], 16384, 16384).unwrap();
        let expected = oracle.world.read(&faux_exec::model::Place {
            root: faux_exec::model::Root::Resource("vis".into()), path: vec![],
        }).unwrap();
        assert_eq!(native.resource("vis"), expected, "第 {frame} 帧不一致");
        assert_eq!(native.hosted_op_count(13), 0, "资源平铺数组追加不得走宿主操作 13");
        assert_eq!(native.region_counts().array_pushes, (frame + 1) * pages_per_array * 2);
    }
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_array_push_in_view_frames_rolls_back_repeatedly() {
    let program: Program = r#"{"session":"native.push.view","entry":"sim_step","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"arr":{"Array":"i32"},"box":{"Record":{"xs":"arr"}}},"resources":{"box":["box",{"xs":[10,20,30]}]},"components":{},"installed":[],"before_resume":null,"budget":2048,"fuel":2048}
region sim_step {"signature":{"params":[],"result":"unit"},"slots":{"bp":{"Inout":"box"},"xs":{"Inout":"arr"},"v":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
s:0 - Resource ["bp","box"]
s:1 ! Field ["xs","bp","xs"]
s:2 - Int ["v",40]
s:3 ! Builtin ["u","ArrayPush",["xs","v"],true]
s:6 - Return "u"
region present {"signature":{"params":[],"result":"unit"},"slots":{"bp":{"Inout":"box"},"xs":{"Inout":"arr"},"xs_ro":{"ReadOnly":"arr"},"i":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"cond":{"Value":"bool"},"len":{"Value":"i32"},"idx":{"Value":"i32"},"el":{"Inout":"i32"},"last":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
v:0 - Resource ["bp","box"]
v:1 ! Field ["xs","bp","xs"]
v:2 - Int ["i",0]
v:3 - Int ["one",1]
v:4 - Int ["limit",130]
v:5 ! Numeric ["cond","Lt","i","limit"]
v:6 - Branch ["cond","v:7","v:13"]
v:7 ! Builtin ["u","ArrayPush",["xs","i"],true]
v:10 ! Numeric ["i","Add","i","one"]
v:11 ! Back "v:5"
v:13 - BorrowRead ["xs_ro","xs"]
v:14 ! Builtin ["len","ArrayLength",["xs_ro"],true]
v:17 ! Numeric ["idx","Sub","len","one"]
v:18 ! Index ["el","xs","idx"]
v:19 ! Read ["last","el"]
v:20 ! ExternCall ["u","view.probe",["len","last"],false]
v:21 - Const ["u",{}]
v:22 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["sim_step".into(), "present".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "push-view");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();

    for step in 0..2 {
        let segments = oracle.step(&["sim_step".into()], vec![], FrameMeter { budget: 2048, fuel: 2048 }).unwrap().unwrap();
        native.step(&["sim_step".into()], vec![], 2048, 2048).unwrap();
        let committed = native.resource("box");
        let expected_len = committed["xs"].as_array().unwrap().len() as i64 + 130;
        for view_round in 0..5 {
            native.take_host_requests();
            let faults = native.views(&["present".into()], 2048, 2048);
            assert!(faults.is_empty(), "step={step} view={view_round} 视图帧不应失败：{faults:?}");
            let reqs = native.take_host_requests();
            assert_eq!(reqs.len(), 1);
            assert_eq!(reqs[0].call, "view.probe");
            assert_eq!(reqs[0].args, vec![faux_runtime::Value::Word(expected_len as u64), faux_runtime::Value::Word(129)]);
            let mut view = oracle.clone();
            view.frame -= 1;
            view.host_requests.clear();
            view.root("present", segments, true, FrameMeter { budget: 2048, fuel: 2048 }).unwrap().unwrap();
            assert_eq!(view.host_requests.len(), 1);
            assert_eq!(view.host_requests[0].args, vec![serde_json::json!(expected_len), serde_json::json!(129)]);
            assert_eq!(native.resource("box"), committed, "视图帧回滚后模拟世界资源不得被改动");
        }
    }
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_array_push_falls_back_to_host_op_13_for_non_flat_and_component() {
    let program: Program = r#"{"session":"native.push.fallback","entry":"push_fallback","layouts":{"bool":"Bool","i32":"I32","text":"Text","entity":"Entity","unit":{"Record":{}},"opt_i32":{"Sum":{"none":"unit","some":"i32"}},"arr_text":{"Array":"text"},"arr_opt":{"Array":"opt_i32"},"arr_i32":{"Array":"i32"},"res":{"Record":{"texts":"arr_text","opts":"arr_opt"}},"bag":{"Record":{"items":"arr_i32"}}},"resources":{"res":["res",{"texts":[],"opts":[]}],"target":["entity",1]},"components":{"bag":"bag"},"installed":[[1,"bag",{"items":[]}]],"before_resume":null,"budget":256,"fuel":256}
region push_fallback {"signature":{"params":[],"result":"unit"},"slots":{"rp":{"Inout":"res"},"ep":{"Inout":"entity"},"tp":{"Inout":"arr_text"},"op":{"Inout":"arr_opt"},"e":{"Value":"entity"},"bp":{"Inout":"bag"},"ip":{"Inout":"arr_i32"},"txt":{"Value":"text"},"n":{"Value":"i32"},"some":{"Value":"opt_i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
f:0 - Resource ["rp","res"]
f:1 ! Field ["tp","rp","texts"]
f:2 ! Field ["op","rp","opts"]
f:3 - Const ["txt","hello"]
f:4 ! Builtin ["u","ArrayPush",["tp","txt"],true]
f:7 - Int ["n",77]
f:8 - PackSum ["some","some","n"]
f:9 ! Builtin ["u","ArrayPush",["op","some"],true]
f:12 - Resource ["ep","target"]
f:120 ! Read ["e","ep"]
f:13 ! EntityComponent ["bp","e","bag",true]
f:14 ! Field ["ip","bp","items"]
f:15 ! Builtin ["u","ArrayPush",["ip","n"],true]
f:18 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["push_fallback".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert_eq!(source.matches("N6_HOST_IN(13,").count(), 3, "非平铺与组件数组追加应全部退回宿主操作 13");
    assert!(!source.contains("n3_region_v2_array_push("));

    let (library, dir) = compile(&image, "push-fallback");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    for _ in 0..2 {
        oracle.step(&roots, vec![], FrameMeter { budget: 256, fuel: 256 }).unwrap().unwrap();
        native.step(&roots, vec![], 256, 256).unwrap();
        let expected_res = oracle.world.read(&faux_exec::model::Place {
            root: faux_exec::model::Root::Resource("res".into()), path: vec![],
        }).unwrap();
        assert_eq!(native.resource("res"), expected_res);
        assert_eq!(native.entities(), oracle.world.entity_snapshot());
    }
    assert_eq!(native.hosted_op_count(13), 6);
    assert_eq!(native.region_counts().array_pushes, 0);
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_snapshot_without_a_declared_resource_is_rejected() {
    let program: Program = r#"{"session":"native.push.absent","entry":"push_metered","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"arr":{"Array":"i32"}},"resources":{"arr":["arr",[]]},"components":{},"installed":[],"before_resume":null,"budget":16,"fuel":16}
region push_metered {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Inout":"arr"},"v":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
pm:0 - Resource ["a","arr"]
pm:1 - Int ["v",1]
pm:2 ! Builtin ["u","ArrayPush",["a","v"],true]
pm:5 - Return "u"
region push_unmetered {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Inout":"arr"},"v":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
pu:0 - Resource ["a","arr"]
pu:1 - Int ["v",1]
pu:2 ! Builtin ["u","ArrayPush",["a","v"],false]
pu:3 - Return "u"
region len_metered {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"arr"},"ar":{"ReadOnly":"arr"},"n":{"Value":"i32"}},"owner":null,"lower":null}
lm:0 - Resource ["a","arr"]
lm:1 - BorrowRead ["ar","a"]
lm:2 ! Builtin ["n","ArrayLength",["ar"],true]
lm:5 - Return "n"
region len_unmetered {"signature":{"params":[],"result":"i32"},"slots":{"a":{"Inout":"arr"},"ar":{"ReadOnly":"arr"},"n":{"Value":"i32"}},"owner":null,"lower":null}
lu:0 - Resource ["a","arr"]
lu:1 - BorrowRead ["ar","a"]
lu:2 ! Builtin ["n","ArrayLength",["ar"],false]
lu:3 - Return "n"
"#
    .parse()
    .unwrap();
    let roots: Vec<String> = ["push_metered", "push_unmetered", "len_metered", "len_unmetered"]
        .into_iter().map(str::to_owned).collect();
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "push-absent");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    // 每个声明过的资源都存在，是区域代码依赖的世界不变式（资源根恒有效）：缺了资源的快照整份
    // 拒绝，世界不变，造不出“已声明但未创建”的状态。
    assert!(native.native_world_mut().restore_snapshot(0, 0, 0, 0, vec![], vec![]).is_err());
    assert_eq!(native.resource("arr"), serde_json::json!([]));

    // 带计费 push：预算 0 在第 1 相报 Abandoned；预算 1 时追加成功。
    let err = native.step(&["push_metered".into()], vec![], 0, 8).unwrap_err();
    assert_eq!((err.kind, err.site.to_string()), (faux_exec::model::Fault::Abandoned, "pm:3".into()));
    native.step(&["push_metered".into()], vec![], 1, 8).unwrap();
    // 不带计费的 push 与取长不扣费，预算为 0 也成功。
    native.step(&["push_unmetered".into()], vec![], 0, 8).unwrap();
    native.step(&["len_metered".into()], vec![], 1, 8).unwrap();
    native.step(&["len_unmetered".into()], vec![], 0, 8).unwrap();
    assert_eq!(native.resource("arr"), serde_json::json!([1, 1]));
    assert_eq!(native.region_counts().array_pushes, 2);
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_region_counts_match_runtime_activity() {
    // 1) 从 native 测试直接调用 runtime 的公开计数接口，验证跨 crate 可见。
    let mut world = faux_runtime::Fast::default();
    world.declare(faux_runtime::Kind::Resource(0), &faux_runtime::Declaration {
        base: faux_runtime::Layout::Array(Box::new(faux_runtime::Layout::Word)),
        extensions: vec![],
    });
    world.resource(0, &faux_runtime::Value::Array(vec![]));
    let mut plan = world.region_plan_v2();
    let arr = world.link_region_array_v2(&mut plan, 0, &[]).unwrap();
    assert_eq!(world.region_counts(), faux_runtime::RegionCounts { array_pushes: 0, array_describes: 0 });
    assert_eq!(plan.array_describes(arr), 0);

    // 2) 通过 Session 端到端核对 array_pushes 与每个数组链接的重描述次数。
    let program: Program = r#"{"session":"native.push.counts","entry":"grow","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"arr":{"Array":"i32"},"box":{"Record":{"xs":"arr"}}},"resources":{"box":["box",{"xs":[]}]},"components":{},"installed":[],"before_resume":null,"budget":1024,"fuel":1024}
region grow {"signature":{"params":[],"result":"unit"},"slots":{"bp":{"Inout":"box"},"xs":{"Inout":"arr"},"i":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"cond":{"Value":"bool"},"u":{"Value":"unit"}},"owner":null,"lower":null}
g:0 - Resource ["bp","box"]
g:1 ! Field ["xs","bp","xs"]
g:2 - Int ["i",0]
g:3 - Int ["one",1]
g:4 - Int ["limit",130]
g:5 ! Numeric ["cond","Lt","i","limit"]
g:6 - Branch ["cond","g:7","g:13"]
g:7 ! Builtin ["u","ArrayPush",["xs","i"],true]
g:10 ! Numeric ["i","Add","i","one"]
g:11 ! Back "g:5"
g:13 - Const ["u",{}]
g:14 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["grow".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "push-counts");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    assert_eq!(native.region_counts(), faux_runtime::RegionCounts { array_pushes: 0, array_describes: 0 });
    native.step(&roots, vec![], 1024, 1024).unwrap();
    // 130 个元素横跨 3 页（0、64、128 各一次慢路径），首入描述 1 次 + 3 次慢路径各重描述 1 次 = 4 次。
    let counts = native.region_counts();
    assert_eq!(counts.array_pushes, 3);
    let per_entry = native.hosted_array_describes();
    assert_eq!(per_entry.len(), 1);
    assert_eq!(per_entry[0].0, "grow");
    assert_eq!(per_entry[0].1, vec![counts.array_describes]);
    assert_eq!(counts.array_describes, 4);
    assert_eq!(native.hosted_op_count(13), 0);
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

fn compile(image: &Image, name: &str) -> (Library, PathBuf) {
    compile_edited(image, name, |source| source)
}

/// 同 `compile`，区域 C 先经 `edit` 改写（供测试注入错误）。
fn compile_edited(image: &Image, name: &str, edit: impl Fn(String) -> String) -> (Library, PathBuf) {
    let dir = std::env::temp_dir().join(format!("nat-hosted-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let library_path = dir.join(format!("hosted.{}", std::env::consts::DLL_EXTENSION));
    fs::write(dir.join("program.ll"), &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.current_dir(&dir).args(["-O3", "-Wno-override-module", "program.ll"]);
    if let Some((header, source)) = image.hosted_source() {
        fs::write(dir.join("n3.h"), header).unwrap();
        fs::write(dir.join("hosted.c"), edit(source)).unwrap();
        clang.arg("hosted.c");
    }
    if cfg!(target_vendor = "apple") { clang.arg("-dynamiclib"); } else { clang.arg("-shared"); }
    if cfg!(windows) {
        if cfg!(target_env = "msvc") {
            clang.arg("-rtlib=compiler-rt");
        }
        for index in image.symbols.values() {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
        if image.has_region_fields() {
            for symbol in ["n6_region_load", "n6_region_store", "n6_region_read4", "n6_region_distance"] {
                clang.arg("-Xlinker").arg(format!("/EXPORT:{symbol}"));
            }
        }
    } else { clang.arg("-fPIC"); }
    clang.arg("-o").arg(&library_path);
    if cfg!(target_os = "linux") && image.hosted_source().is_some() {
        clang.arg("-lm");
    }
    assert!(clang.status().unwrap().success());
    let library = unsafe { Library::open(&library_path).unwrap() };
    (library, dir)
}

/// 有符号整数（`i8`、`i16`、`i32`、`Wrap<i8>`、`Wrap<i32>`、`Sat<i32>`）在区域代码里一律按
/// 64 位补码规范字编码：常量（含 `Int`）、算术结果、回绕溢出与 `MIN/-1` 都符号扩展进 64 位字槽。
#[test]
fn hosted_narrow_signed_world_words_are_sign_extended() {
    let program: Program = r#"{"session":"native.narrow","entry":"main","layouts":{"bool":"Bool","i32":"I32","i64":"I64","i8":{"Number":{"Integer":{"bits":8,"signed":true,"overflow":"Check"}}},"i16":{"Number":{"Integer":{"bits":16,"signed":true,"overflow":"Check"}}},"wrap8":{"Number":{"Integer":{"bits":8,"signed":true,"overflow":"Wrap"}}},"wrap32":{"Number":{"Integer":{"bits":32,"signed":true,"overflow":"Wrap"}}},"sat32":{"Number":{"Integer":{"bits":32,"signed":true,"overflow":"Saturate"}}},"unit":{"Record":{}}},"resources":{"i8v":["i8",0],"i16v":["i16",0],"i32v":["i32",0],"wrap8v":["wrap8",0],"wrap8div":["wrap8",0],"wrapv":["wrap32",0],"satv":["sat32",0],"sum8":["i8",0],"sum16":["i16",0],"a8":["i8",-3],"b16":["i16",-200]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":32}
region main {"signature":{"params":[],"result":"unit"},"slots":{"ap":{"Inout":"i8"},"bp":{"Inout":"i16"},"i8p":{"Inout":"i8"},"i16p":{"Inout":"i16"},"i32p":{"Inout":"i32"},"w8p":{"Inout":"wrap8"},"w8dp":{"Inout":"wrap8"},"wrap":{"Inout":"wrap32"},"sat":{"Inout":"sat32"},"sum8p":{"Inout":"i8"},"sum16p":{"Inout":"i16"},"n5":{"Value":"i8"},"n300":{"Value":"i16"},"n11":{"Value":"i32"},"n7":{"Value":"wrap32"},"n9":{"Value":"sat32"},"wmax":{"Value":"wrap8"},"wone":{"Value":"wrap8"},"wov":{"Value":"wrap8"},"wmin":{"Value":"wrap8"},"wm1":{"Value":"wrap8"},"wdiv":{"Value":"wrap8"},"a":{"Value":"i8"},"b":{"Value":"i16"},"n4":{"Value":"i8"},"n100":{"Value":"i16"},"r8":{"Value":"i8"},"r16":{"Value":"i16"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Resource ["i8p","i8v"]
m:1 - Const ["n5",-5]
m:2 ! Write ["i8p","n5"]
m:3 - Resource ["i16p","i16v"]
m:4 - Const ["n300",-300]
m:5 ! Write ["i16p","n300"]
m:6 - Resource ["i32p","i32v"]
m:7 - Int ["n11",-11]
m:8 ! Write ["i32p","n11"]
m:9 - Resource ["wrap","wrapv"]
m:10 - Const ["n7",-7]
m:11 ! Write ["wrap","n7"]
m:12 - Resource ["sat","satv"]
m:13 - Const ["n9",-9]
m:14 ! Write ["sat","n9"]
m:15 - Const ["wmax",127]
m:16 - Const ["wone",1]
m:17 ! Numeric ["wov","Add","wmax","wone"]
m:18 - Resource ["w8p","wrap8v"]
m:19 ! Write ["w8p","wov"]
m:20 - Const ["wmin",-128]
m:21 - Const ["wm1",-1]
m:22 ! Numeric ["wdiv","Div","wmin","wm1"]
m:23 - Resource ["w8dp","wrap8div"]
m:24 ! Write ["w8dp","wdiv"]
m:25 - Resource ["ap","a8"]
ma:0 ! Read ["a","ap"]
m:26 - Const ["n4",4]
m:27 ! Numeric ["r8","Sub","a","n4"]
m:28 - Resource ["sum8p","sum8"]
m:29 ! Write ["sum8p","r8"]
m:30 - Resource ["bp","b16"]
mb:0 ! Read ["b","bp"]
m:31 - Const ["n100",100]
m:32 ! Numeric ["r16","Sub","b","n100"]
m:33 - Resource ["sum16p","sum16"]
m:34 ! Write ["sum16p","r16"]
m:35 - Const ["u",{}]
m:36 - Return "u"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().expect("应有区域代码");
    // 常量（含 Int）：-5i8、-300i16、-11i32 均须符号扩展为 64 位补码。
    for literal in [
        "UINT64_C(18446744073709551611)", // -5 as u64
        "UINT64_C(18446744073709551316)", // -300 as u64
        "UINT64_C(18446744073709551605)", // -11 as u64
    ] {
        assert!(source.contains(literal), "常量字未符号扩展：缺 {literal}");
    }
    assert!(source.contains("(int64_t)(int8_t)"), "i8 算术结果未按有符号类型扩展");
    assert!(source.contains("(int64_t)(int16_t)"), "i16 算术结果未按有符号类型扩展");
    // 编译并运行，与参考执行器逐资源对照（含回绕溢出 127+1=-128 与 MIN/-1=-128）。
    let (library, dir) = compile(&image, "narrow-signed");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 32 }).unwrap().unwrap();
    native.step(&roots, vec![], 64, 32).unwrap();
    for res in ["i8v", "i16v", "i32v", "wrap8v", "wrap8div", "wrapv", "satv", "sum8", "sum16"] {
        let expected = oracle
            .world
            .read(&faux_exec::model::Place {
                root: faux_exec::model::Root::Resource(res.into()),
                path: vec![],
            })
            .unwrap();
        assert_eq!(native.resource(res), expected, "资源 {res} 与参考执行器不符");
    }
    assert_eq!(native.resource("wrap8v"), serde_json::json!(-128));
    assert_eq!(native.resource("wrap8div"), serde_json::json!(-128));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

/// 共享世界跨引擎一致性：原生托管区域写入有符号整数（`i8`、`i16`、`i32`、`Wrap<i32>`、`Sat<i32>`）
/// 标量与动态数组元素，被模组替换而落入快速解释器的系统在同一世界里读出做相等、大小、算术与
/// `Array.contains` 比较。若原生侧把任一有符号整数写成零扩展字，比较与 `contains` 都会失败或误报溢出。
#[test]
fn shared_world_signed_integer_words_match_across_native_and_vm() {
    use faux::SourceFile;
    use faux_native::aot::{AotModule, infer_domains};
    use faux_pipeline::{Script, load_modules};

    let std_core = SourceFile {
        path: "std/core.fox".into(),
        text: include_str!("../../std/core.fox").into(),
        is_mod: false,
    };
    let host = SourceFile {
        path: "base.fox".into(),
        text: r#"module base : sim; use std.game.*
use std.core.*
phase write_phase
phase read_phase after write_phase
struct StateState {
    v8: i8,
    v16: i16,
    v32: i32,
    vw: Wrap<i32>,
    vs: Sat<i32>,
    a8: [i8],
    a16: [i16],
    a32: [i32],
    aw: [Wrap<i32>],
    asat: [Sat<i32>],
    flags: i32,
}; var state: StateState = default
system writer in write_phase {
    let x8: i8 = -5
    let x16: i16 = -300
    let x32: i32 = -11
    let xw: Wrap<i32> = -7
    let xs: Sat<i32> = -9
    state.v8 = x8
    state.v16 = x16
    state.v32 = x32
    state.vw = xw
    state.vs = xs
    state.a8.push(x8)
    state.a16.push(x16)
    state.a32.push(x32)
    state.aw.push(xw)
    state.asat.push(xs)
}
system reader in read_phase {
    state.flags = 0
}
"#.into(),
        is_mod: false,
    };
    let addon = SourceFile {
        path: "addon.fox".into(),
        text: r#"module addon : sim
use std.core.*
use base.*
patch inspect on reader {
    replace {
        var mask: i32 = 0
        let five8: i8 = 5
        let zero8: i8 = 0
        let neg5: i8 = -5
        let neg300: i16 = -300
        let neg11: i32 = -11
        let neg7: Wrap<i32> = -7
        let neg9: Sat<i32> = -9
        if state.v8 == neg5 { mask = mask + 1 }
        if state.v8 < zero8 { mask = mask + 2 }
        if state.v8 + five8 == zero8 { mask = mask + 4 }
        if state.v16 == neg300 { mask = mask + 8 }
        if state.v32 == neg11 { mask = mask + 16 }
        if state.vw == neg7 { mask = mask + 32 }
        if state.vs == neg9 { mask = mask + 64 }
        if state.a8.contains(neg5) { mask = mask + 128 }
        if state.a16.contains(neg300) { mask = mask + 256 }
        if state.a32.contains(neg11) { mask = mask + 512 }
        if state.aw.contains(neg7) { mask = mask + 1024 }
        if state.asat.contains(neg9) { mask = mask + 2048 }
        state.flags = mask
    }
}
"#.into(),
        is_mod: true,
    };

    let dir = std::env::temp_dir().join(format!("nat-shared-signed-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    faux::emit::write(&[support::runner(), std_core.clone(), host.clone()], &dir.join("base")).unwrap();
    faux::emit::write(&[support::runner(), std_core, host, addon], &dir.join("mod")).unwrap();
    let read_art = |sub: &str, name: &str| {
        faux::core::decode(&fs::read_to_string(dir.join(sub).join(name)).unwrap()).unwrap()
    };
    let script: Script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let baseline = load_modules(
        vec![read_art("base", "std.core.json"), read_art("base", "base.json")],
        2,
        &script,
    ).unwrap();
    let mut modded = load_modules(
        vec![
            read_art("base", "std.core.json"),
            read_art("base", "base.json"),
            read_art("mod", "addon.json"),
        ],
        2,
        &script,
    ).unwrap();

    let domains = infer_domains(&modded);
    let (aot_mixed, audit) = AotModule::compile_with_mods(
        &baseline,
        &mut modded,
        None,
        &domains,
        &dir.join("cache"),
    ).unwrap();
    assert!(audit.signed > 0, "未改动的 writer 应走原生签版");
    assert!(audit.checked > 0, "被模组替换的 reader 应走解释器");
    assert!(
        aot_mixed.hosted_entries().contains(&"base::writer"),
        "writer 必须实际走原生托管区域，当前入口：{:?}",
        aot_mixed.hosted_entries()
    );

    let mut mixed = aot_mixed.session(None).unwrap();
    let mut oracle = Oracle::new(&modded.program).unwrap();
    let meter = || FrameMeter { budget: 4096, fuel: 4096 };
    oracle.step(modded.systems(), vec![], meter()).unwrap().unwrap();
    mixed.step(modded.systems(), vec![], meter()).unwrap().unwrap();

    let oracle_state = oracle
        .world
        .read(&faux_exec::model::Place {
            root: faux_exec::model::Root::Resource("base::state".into()),
            path: vec![],
        })
        .unwrap();
    assert_eq!(oracle_state["flags"], serde_json::json!(4095));
    let mixed_state = &mixed.snapshot().resources["base::state"];
    assert_eq!(mixed_state, &oracle_state, "原生写入与解释器读取/contains 必须与参考执行器逐项一致");
    drop(mixed);
    drop(aot_mixed);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hosted_bundle_and_sealed_session_share_plan_literals_and_sites() {
    use faux::SourceFile;
    use faux_native::aot::{AotModule, BundleMeta, infer_domains};
    use faux_pipeline::{Script, load_modules};
    use std::collections::BTreeMap;

    // 1) 封闭会话多入口共用同一份 RegionPlanV2：共用资源数组跨页追加与读取只维护一份描述符。
    let sealed_program: Program = r#"{"session":"native.shared_plan","entry":"writer","layouts":{"bool":"Bool","i32":"I32","text":"Text","unit":{"Record":{}},"arr":{"Array":"i32"}},"resources":{"xs":["arr",[]],"out":["i32",0],"tag":["text",""]},"components":{},"installed":[],"before_resume":null,"budget":2048,"fuel":2048}
region writer {"signature":{"params":[],"result":"unit"},"slots":{"xp":{"Inout":"arr"},"tp":{"Inout":"text"},"txt":{"Value":"text"},"i":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"cond":{"Value":"bool"},"u":{"Value":"unit"}},"owner":null,"lower":null}
writer:0 ! Charge {"node":"writer","ordinal":0}
writer:1 - Resource ["xp","xs"]
writer:2 - Int ["i",0]
writer:3 - Int ["one",1]
writer:4 - Int ["limit",130]
writer:5 ! Numeric ["cond","Lt","i","limit"]
writer:6 - Branch ["cond","writer:7","writer:13"]
writer:7 ! Builtin ["u","ArrayPush",["xp","i"],true]
writer:10 ! Numeric ["i","Add","i","one"]
writer:11 ! Back "writer:5"
writer:13 - Resource ["tp","tag"]
writer:14 - Const ["txt","shared_literal"]
writer:15 ! Write ["tp","txt"]
writer:16 - Const ["u",{}]
writer:17 - Return "u"
region reader {"signature":{"params":[],"result":"unit"},"slots":{"xp":{"Inout":"arr"},"idx":{"Value":"i32"},"el":{"Inout":"i32"},"val":{"Value":"i32"},"op":{"Inout":"i32"},"tp":{"Inout":"text"},"txt":{"Value":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
reader:0 ! Charge {"node":"reader","ordinal":0}
reader:1 - Resource ["xp","xs"]
reader:2 - Int ["idx",129]
reader:3 ! Index ["el","xp","idx"]
reader:4 ! Read ["val","el"]
reader:5 ! Builtin ["u","ArrayPush",["xp","val"],true]
reader:8 - Resource ["op","out"]
reader:9 ! Write ["op","val"]
reader:10 - Resource ["tp","tag"]
reader:11 - Const ["txt","shared_literal"]
reader:12 ! Write ["tp","txt"]
reader:13 - Const ["u",{}]
reader:14 - Return "u"
"#.parse().unwrap();
    let roots = ["writer".into(), "reader".into()];
    let sealed_image = lower_all_native_hosted(&sealed_program, &roots, &roots).unwrap();
    let (sealed_lib, sealed_dir) = compile(&sealed_image, "shared-plan");
    let mut native = unsafe { Session::new(&sealed_program, &sealed_image, &sealed_lib).unwrap() };
    // 人为使两个入口的私有位点下标都为 0（同 ordinal=0），燃料耗尽须各自报到 writer:0 与 reader:0。
    let err_w = native.step(&["writer".into()], vec![], 8, 0).unwrap_err();
    assert_eq!((err_w.kind, err_w.site.to_string()), (faux_exec::model::Fault::FuelExhausted, "writer:0".into()));
    let err_r = native.step(&["reader".into()], vec![], 8, 0).unwrap_err();
    assert_eq!((err_r.kind, err_r.site.to_string()), (faux_exec::model::Fault::FuelExhausted, "reader:0".into()));

    native.step(&["writer".into(), "reader".into()], vec![], 2048, 2048).unwrap();
    assert_eq!(native.resource("out"), serde_json::json!(129));
    assert_eq!(native.resource("tag"), serde_json::json!("shared_literal"));
    let describes = native.hosted_array_describes();
    let total_describes = native.region_counts().array_describes;
    assert_eq!(describes.len(), 2);
    assert_eq!(describes[0], ("writer".into(), vec![total_describes]));
    assert_eq!(describes[1], ("reader".into(), vec![total_describes]));
    drop(native);
    drop(sealed_lib);
    fs::remove_dir_all(sealed_dir).unwrap();

    // 2) 共享世界 AOT + 模组改常量走读表版 + export_bundle/load_bundle 零 clang 直载：
    //    保留共享静态文本、读表新增文本与多入口会话位点表。
    let std_core = SourceFile {
        path: "std/core.fox".into(),
        text: include_str!("../../std/core.fox").into(),
        is_mod: false,
    };
    let host = SourceFile {
        path: "base.fox".into(),
        text: r#"module base : sim; use std.game.*
use std.core.*
phase p
const delta: i32 = 10
struct OutState { left: Text = "", right: Text = "", right_lit: Text = "", shared_r: Text = "", n: i32 = 0 }; var out: OutState = default
fn bump(d: i32) -> i32 {
    var acc = d
    for i in 0..2 {
        acc += i
    }
    acc
}
system left_sys in p {
    out.left = "shared"
    out.n = bump(out.n)
}
system right_sys in p {
    out.right = format(delta)
    out.right_lit = "right_only"
    out.shared_r = "shared"
    out.n = bump(out.n)
}
"#.into(),
        is_mod: false,
    };
    let addon = SourceFile {
        path: "addon.fox".into(),
        text: r#"module addon : sim
use base.*
patch boost on delta { add 15 }
"#.into(),
        is_mod: true,
    };
    let dir = std::env::temp_dir().join(format!("nat-hosted-bundle-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    faux::emit::write(&[support::runner(), std_core.clone(), host.clone()], &dir.join("base")).unwrap();
    faux::emit::write(&[support::runner(), std_core, host, addon], &dir.join("mod")).unwrap();
    let read_art = |sub: &str, name: &str| {
        faux::core::decode(&fs::read_to_string(dir.join(sub).join(name)).unwrap()).unwrap()
    };
    let script: Script = serde_json::from_value(serde_json::json!({"frames": 1})).unwrap();
    let base_arts = vec![read_art("base", "std.core.json"), read_art("base", "base.json")];
    let baseline = load_modules(base_arts, 2, &script).unwrap();
    let mut modded = load_modules(
        vec![read_art("base", "std.core.json"), read_art("base", "base.json"), read_art("mod", "addon.json")],
        2,
        &script,
    ).unwrap();
    let domains = infer_domains(&modded);
    let (aot_mixed, _) = AotModule::compile_with_mods(
        &baseline,
        &mut modded,
        None,
        &domains,
        &dir.join("cache"),
    ).unwrap();
    let hosted = aot_mixed.hosted_entries();
    assert!(hosted.contains(&"base::left_sys") && hosted.contains(&"base::right_sys"), "{hosted:?}");

    let bundle_dir = dir.join("bundle");
    let meta = BundleMeta {
        systems: modded.systems().to_vec(),
        views: modded.views().to_vec(),
        call_entry: None,
        mods: vec!["addon".into()],
        unit_enums: BTreeMap::new(),
        fault_map: modded.fault_map(),
    };
    aot_mixed.export_bundle(&bundle_dir, &meta).unwrap();
    drop(aot_mixed);
    let (reloaded, _) = AotModule::load_bundle(&bundle_dir).unwrap();

    let mut sess = reloaded.session(None).unwrap();
    let mut oracle = Oracle::new(&modded.program).unwrap();
    let meter = || FrameMeter { budget: 1024, fuel: 1024 };
    oracle.step(modded.systems(), vec![], meter()).unwrap().unwrap();
    sess.step(modded.systems(), vec![], meter()).unwrap().unwrap();
    assert_eq!(sess.snapshot().resources["base::out"], serde_json::json!({
        "left": "shared",
        "right": "25",
        "right_lit": "right_only",
        "shared_r": "shared",
        "n": 2,
    }));

    // 分别在 left_sys 与 right_sys 的独立入口触发预算耗尽，核对直载制品包的会话位点表准确区分入口。
    let left_only = ["base::left_sys".to_owned()];
    let right_only = ["base::right_sys".to_owned()];
    let oracle_left = oracle.step(&left_only, vec![], FrameMeter { budget: 0, fuel: 16 }).unwrap().unwrap_err();
    let sess_left = sess.step(&left_only, vec![], FrameMeter { budget: 0, fuel: 16 }).unwrap().unwrap_err();
    assert_eq!(sess_left.kind, oracle_left.kind);
    assert_eq!(sess_left.site, oracle_left.site);
    let oracle_right = oracle.step(&right_only, vec![], FrameMeter { budget: 0, fuel: 16 }).unwrap().unwrap_err();
    let sess_right = sess.step(&right_only, vec![], FrameMeter { budget: 0, fuel: 16 }).unwrap().unwrap_err();
    assert_eq!(sess_right.kind, oracle_right.kind);
    assert_eq!(sess_right.site, oracle_right.site);
    assert_ne!(sess_left.site, sess_right.site);

    drop(sess);
    drop(reloaded);
    fs::remove_dir_all(dir).unwrap();
}

/// 带断言陷阱降级：已证明的断言与省去的访问检查在原处复验，正常负载上零触发，结果不变；
/// 把其中一条断言的条件改反，当帧就以内部错误报出。
fn trapped_scan() -> (Program, Image) {
    let program: Program = r#"{"session":"native.traps","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"items":{"Array":"i32"}},"resources":{"items":["items",[3,4,5]],"sum":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"unit"},"slots":{"xs":{"Inout":"items"},"e":{"Inout":"i32"},"sp":{"Inout":"i32"},"i":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"more":{"Value":"bool"},"v":{"Value":"i32"},"s":{"Value":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Resource ["xs","items"]
m:1 - Resource ["sp","sum"]
m:2 - Int ["i",0]
m:3 - Int ["n",3]
m:4 - Int ["one",1]
h:0 - Less ["more","i","n"]
h:1 - Branch ["more","b:0","d:0"]
b:0 ! Index ["e","xs","i"]
b:1 ! Read ["v","e"]
b:2 ! Read ["s","sp"]
b:3 ! Add ["s","s","v"]
b:4 ! Write ["sp","s"]
b:5 ! Add ["i","i","one"]
b:6 ! Back "h:0"
d:0 - Const ["u",{}]
d:1 - Return "u"
"#
    .parse()
    .unwrap();
    let roots = ["main".to_owned()];
    let image = faux_native::program::with_assume_traps(|| lower_all_native_hosted(&program, &roots, &roots).unwrap());
    (program, image)
}

#[test]
fn assume_traps_recheck_proved_facts_without_firing() {
    let (program, image) = trapped_scan();
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("N6_ASSUME(n6_element_valid("), "省去的元素有效性复验应作断言");
    let roots = ["main".to_owned()];
    let plain = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let body = |source: &str| source[source.find("N6_EXPORT uint32_t n6_hosted_0").unwrap()..].to_owned();
    assert!(!body(&plain.hosted_source().unwrap().1).contains("N6_ASSUME("), "发布构建不发射断言");
    let (library, dir) = compile(&image, "traps");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    native.step(&["main".into()], vec![], 64, 64).unwrap();
    assert_eq!(native.resource("sum"), serde_json::json!(12));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[should_panic(expected = "已证明的断言不成立")]
fn a_false_assumption_is_reported_in_its_frame() {
    let (program, image) = trapped_scan();
    let (library, _dir) = compile_edited(&image, "false-assume", |source| {
        source.replacen("N6_ASSUME(n6_element_valid(", "N6_ASSUME(!n6_element_valid(", 1)
    });
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let _ = native.step(&["main".into()], vec![], 64, 64);
}

#[test]
fn hosted_loop_variables_take_their_new_values_together() {
    // 回边上 `trail` 取 `i` 的旧值、`i` 取加一后的值，`a` 与 `b` 对换：逐个赋值会让后一个读到新值。
    let program: Program = r#"{"session":"native.rotate","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"i32"},"i":{"Value":"i32"},"trail":{"Value":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"},"t":{"Value":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"ten":{"Value":"i32"},"sum":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
s:0 - Int ["i",0]
s:1 - Int ["trail",0]
s:2 - Int ["a",1]
s:3 - Int ["b",2]
s:4 - Int ["n",5]
s:5 - Int ["one",1]
s:6 - Int ["ten",10]
s:7 - Int ["sum",0]
head:0 - Less ["more","i","n"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Arithmetic32 ["sum","Mul","sum","ten"]
body:1 ! Add ["sum","sum","trail"]
body:2 ! Add ["sum","sum","a"]
body:3 - Copy ["trail","i"]
body:4 - Copy ["t","a"]
body:5 - Copy ["a","b"]
body:6 - Copy ["b","t"]
body:7 ! Add ["i","i","one"]
body:8 ! Back "head:0"
done:0 - Resource ["p","out"]
done:1 ! Write ["p","sum"]
done:2 - Return "sum"
"#.parse().unwrap();
    let roots = ["main".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "rotate");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().unwrap();
    native.step(&roots, vec![], 64, 64).unwrap();
    assert_eq!(native.resource("out"), oracle.world.resource_snapshot()["out"]);
    assert_eq!(native.resource("out"), serde_json::json!(12_244));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

/// 只改字面量的会话用读表版：代码从本体程序构建，字面量（整数、记录、布尔、文本、数组元素）在装载时
/// 按会话程序填表。读表版须从优化形发射，不能退回执行形发射器，结果和各预算下的故障与参考执行器相同。
#[test]
fn literal_only_changes_use_the_optimized_table_version() {
    use faux_exec::abi::{Binding, Domain, EntryKey, EntryKind, Meter, SessionPlan};
    use faux_native::program::{lower_shared_hosted, lower_table, run::{MixedScheduler, MixedTable}};
    let source = |step: i32, extra: i32, on: bool, label: &str, items: &str| -> Program {
        format!(r#"{{"session":"native.table.literal","entry":"main","layouts":{{"bool":"Bool","i32":"I32","text":"Text","unit":{{"Record":{{}}}},"pair":{{"Record":{{"a":"i32","b":"i32"}}}},"items":{{"Array":"i32"}},"out":{{"Record":{{"n":"i32","label":"text","last":"i32"}}}}}},"resources":{{"out":["out",{{"n":1,"label":"","last":0}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":64,"fuel":64}}
region amount {{"signature":{{"params":[],"result":"i32"}},"slots":{{"p":{{"Value":"pair"}},"l":{{"ReadOnly":"pair"}},"b":{{"ReadOnly":"i32"}},"v":{{"Value":"i32"}}}},"owner":null,"lower":null}}
a:0 - Const ["p",{{"a":100,"b":{extra}}}]
a:1 - ReadOnlyLocal ["l","p"]
a:2 ! Field ["b","l","b"]
a:3 ! Read ["v","b"]
a:4 - Return "v"
region main {{"signature":{{"params":[],"result":"unit"}},"slots":{{"o":{{"Inout":"out"}},"n":{{"Inout":"i32"}},"label":{{"Inout":"text"}},"t":{{"Value":"text"}},"v":{{"Value":"i32"}},"d":{{"Value":"i32"}},"e":{{"Value":"i32"}},"on":{{"Value":"bool"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
m:0 - Resource ["o","out"]
m:1 ! Field ["n","o","n"]
m:2 ! Read ["v","n"]
m:3 - Int ["d",{step}]
m:4 ! Numeric ["v","Add","v","d"]
m:5 - Const ["on",{on}]
m:6 - Branch ["on","m:7","m:12"]
m:7 ! Call ["e","amount",{{}}]
m:10 ! Numeric ["v","Add","v","e"]
m:12 ! Write ["n","v"]
m:13 - Const ["t","{label}"]
m:14 ! Field ["label","o","label"]
m:15 ! Write ["label","t"]
m:16 - Const ["u",{{}}]
m:17 - Return "u"
region tail {{"signature":{{"params":[],"result":"unit"}},"slots":{{"o":{{"Inout":"out"}},"last":{{"Inout":"i32"}},"e":{{"Value":"i32"}},"xs":{{"Value":"items"}},"xl":{{"ReadOnly":"items"}},"i":{{"Value":"i32"}},"x":{{"ReadOnly":"i32"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
t:0 - Resource ["o","out"]
t:1 - Const ["xs",{items}]
t:2 - ReadOnlyLocal ["xl","xs"]
t:3 - Int ["i",1]
t:4 ! Index ["x","xl","i"]
t:5 ! Read ["e","x"]
t:6 ! Field ["last","o","last"]
t:7 ! Write ["last","e"]
t:8 - Const ["u",{{}}]
t:9 - Return "u"
"#).parse().unwrap()
    };
    let base = source(3, 5, true, "base", "[1,2]");
    let roots = ["main".to_owned(), "tail".to_owned()];
    for (tag, current) in [
        ("same", base.clone()),
        ("changed", source(-40, 9, true, "changed", "[7,8]")),
        ("overflow", source(2147483647, 5, false, "x", "[0,-1]")),
    ] {
        let mut image = lower_shared_hosted(&base, &roots, true).unwrap();
        assert!(image.fallbacks.iter().all(|item| item.function == "tail"), "{:?}", image.fallbacks);
        let sealed = image.symbols.clone();
        let table = lower_table(&base, &roots, &image).unwrap();
        let symbols = table.symbols.clone();
        let entries = symbols.iter().map(|(name, index)| (
            EntryKey { region: name.clone(), instance: vec![], domain: Domain::Sim, meter: Meter::Base, kind: EntryKind::Call },
            Binding::Signed(format!("region{index}")),
        )).collect();
        let plan = SessionPlan { session: base.config.session.clone(), entries };
        image.symbols = symbols.clone();
        image.append_table(table);
        let rejected = image.select_shared_hosted(&current, &plan, &sealed, &symbols);
        assert!(rejected.is_empty(), "{rejected:?}");
        assert_eq!(image.hosted_tabled("main"), Some(true));
        let (library, dir) = compile(&image, &format!("literal-{tag}"));
        let mut code = faux_vm::compile(&current).unwrap();
        code.set_base_ids(image.base_ids().unwrap().clone());
        let table = MixedTable { program: &current, library: std::rc::Rc::new(library), sites: image.sites.clone().into(), image: &image };
        let session = unsafe { table.session(&code, &plan) }.unwrap();
        let entries = roots.each_ref().map(|name| session.link(name).unwrap());
        let mut scheduler = MixedScheduler::new(session);
        let mut oracle = Oracle::new(&current).unwrap();
        for budget in (0..=16).chain([64, 64]) {
            let expected = oracle.step(&roots, vec![], FrameMeter { budget, fuel: 64 }).unwrap().map(|_| ());
            let got = scheduler.step(vec![], &mut FrameMeter { budget, fuel: 64 }, 2, |frame, index| frame.enter_root(&entries[index])).unwrap()
                .map(|_| ()).map_err(|failure| (failure.kind, failure.site, failure.frame, failure.segment));
            assert_eq!(got, expected.map_err(|failure| (failure.kind, failure.site, failure.frame, failure.segment)), "{tag} 预算 {budget}");
            assert_eq!(scheduler.session().snapshot().resources["out"], oracle.world.resource_snapshot()["out"], "{tag} 预算 {budget}");
        }
        drop(scheduler);
        drop(table);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn hosted_checked_f64_to_i32_truncates_before_range_check() {
    let mut program: Program = r#"{"session":"native.coords","entry":"cell","layouts":{"i32":"I32","f64":{"Number":"F64"},"bool":"Bool"},"resources":{"x":["f64",0],"out":["i32",42]},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region cell {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"f64"},"q":{"Inout":"i32"},"x":{"Value":"f64"},"n":{"Value":"i32"}},"owner":null,"lower":null}
c:0 - Resource ["p","x"]
c:1 ! Read ["x","p"]
c:2 ! Convert ["n","x"]
c:3 - Resource ["q","out"]
c:4 ! Write ["q","n"]
c:5 - Return "n"
"#.parse().unwrap();
    let roots = ["cell".into()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    assert!(!source.contains("n6_f64_to_i128_sat(trunc("));
    let (library, dir) = compile(&image, "checked-f64-i32");
    for x in [0.0_f64, -0.0, 0.75, -7.9, -2147483648.75, 2147483647.75,
        -2147483649.0, 2147483648.0, f64::MAX, f64::MIN, f64::INFINITY, f64::NEG_INFINITY, f64::NAN]
    {
        program.config.resources.get_mut("x").unwrap().1 = x.to_bits().into();
        let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
        let mut oracle = Oracle::new(&program).unwrap();
        let expected = oracle.step(&roots, vec![], FrameMeter { budget: 32, fuel: 32 }).unwrap().map(|_| ());
        assert_eq!(native.step(&roots, vec![], 32, 32), expected, "{x}");
        let out = if expected.is_ok() { x as i32 } else { 42 };
        assert_eq!(native.resource("out"), out, "{x}");
    }
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}
