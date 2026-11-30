use faux_exec::{ir::Program, reference::{FrameMeter, Session as Oracle}};
use faux_native::program::{Image, lower_all_native_hosted, run::{Library, Session}};
use std::{fs, path::PathBuf, process::Command};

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
    let program: Program = r#"{"session":"native.call","entry":"main","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"mood":{"Sum":{"Feed":"entity","Idle":"unit"}},"ray":{"Record":{"fed":"i32","mood":"mood"}},"optional<ray>":{"Sum":{"none":"unit","some":"ray"}}},"resources":{"picked":["mood",{"Idle":{}}],"$literal:[\"entity\",7]":["entity",7],"$literal:[\"unit\",{}]":["unit",{}]},"components":{"ray":"ray"},"installed":[[5,"ray",{"fed":3,"mood":{"Idle":{}}}],[7,"ray",{"fed":4,"mood":{"Feed":5}}]],"before_resume":null,"budget":16,"fuel":16}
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
m:0 - Resource ["ep","$literal:[\"entity\",7]"]
m:1 ! Read ["e","ep"]
m:2 ! Call ["mood","probe",{"id":"e"}]
m:5 - Resource ["pp","picked"]
m:6 ! Write ["pp","mood"]
m:7 - Resource ["up","$literal:[\"unit\",{}]"]
m:8 ! Read ["u","up"]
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

const NUMERIC: &str = r#"{"session":"native.numeric","entry":"tide","layouts":{"bool":"Bool","i32":"I32","fix":{"Number":"Fix"},"unit":{"Record":{}},"flow":{"Record":{"dx":"fix","dy":"fix"}},"flows":{"FixedArray":["flow",4]},"field":{"Record":{"flows":"flows"}}},"resources":{"field":["field",{"flows":[{"dx":0,"dy":0},{"dx":0,"dy":0},{"dx":0,"dy":0},{"dx":0,"dy":0}]}],"$literal:[\"fix\",12884901888]":["fix",12884901888],"$literal:[\"fix\",2147483648]":["fix",2147483648],"$literal:[\"fix\",536870912]":["fix",536870912],"$literal:[\"fix\",4611686018427387904]":["fix",4611686018427387904],"$literal:[\"unit\",{}]":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":32,"fuel":32}
region tide {"signature":{"params":[],"result":"unit"},"slots":{"fp":{"Inout":"field"},"arr":{"Inout":"flows"},"ip":{"Inout":"fix"},"iv":{"Value":"fix"},"hp":{"Inout":"fix"},"hv":{"Value":"fix"},"qp":{"Inout":"fix"},"qv":{"Value":"fix"},"prod":{"Value":"fix"},"idx":{"Value":"i32"},"el":{"Inout":"flow"},"s":{"Value":"fix"},"flow":{"Value":"flow"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
t:0 - Resource ["fp","field"]
t:1 ! Field ["arr","fp","flows"]
t:2 - Resource ["ip","$literal:[\"fix\",12884901888]"]
t:3 ! Read ["iv","ip"]
t:4 - Resource ["hp","$literal:[\"fix\",2147483648]"]
t:5 ! Read ["hv","hp"]
t:6 ! Numeric ["prod","Mul","iv","hv"]
t:7 ! Convert ["idx","prod"]
t:8 ! Index ["el","arr","idx"]
t:9 - Resource ["qp","$literal:[\"fix\",536870912]"]
t:10 ! Read ["qv","qp"]
t:11 ! Builtin ["s","CosTurns",["qv"],true]
t:14 - PackRecord ["flow",{"dx":"prod","dy":"s"}]
t:15 ! Write ["el","flow"]
t:16 - Resource ["up","$literal:[\"unit\",{}]"]
t:17 ! Read ["u","up"]
t:18 - Return "u"
region bounds {"signature":{"params":[],"result":"unit"},"slots":{"fp":{"Inout":"field"},"arr":{"Inout":"flows"},"ip":{"Inout":"fix"},"iv":{"Value":"fix"},"prod":{"Value":"fix"},"idx":{"Value":"i32"},"el":{"Inout":"flow"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
b:0 - Resource ["fp","field"]
b:1 ! Field ["arr","fp","flows"]
b:2 - Resource ["ip","$literal:[\"fix\",12884901888]"]
b:3 ! Read ["iv","ip"]
b:4 ! Numeric ["prod","Mul","iv","iv"]
b:5 ! Convert ["idx","prod"]
b:6 ! Index ["el","arr","idx"]
b:7 - Resource ["up","$literal:[\"unit\",{}]"]
b:8 ! Read ["u","up"]
b:9 - Return "u"
region square {"signature":{"params":[],"result":"unit"},"slots":{"gp":{"Inout":"fix"},"gv":{"Value":"fix"},"sq":{"Value":"fix"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
o:0 - Resource ["gp","$literal:[\"fix\",4611686018427387904]"]
o:1 ! Read ["gv","gp"]
o:2 ! Numeric ["sq","Mul","gv","gv"]
o:3 - Resource ["up","$literal:[\"unit\",{}]"]
o:4 ! Read ["u","up"]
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
    let program: Program = r#"{"session":"native.pairs","entry":"count","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"cell":{"Record":{"n":"i32"}}},"resources":{"total":["i32",0],"$literal:[\"unit\",{}]":["unit",{}]},"components":{"cell":"cell","skip":"i32"},"installed":[[3,"cell",{"n":1}],[5,"cell",{"n":10}],[8,"cell",{"n":100}],[8,"skip",0],[9,"cell",{"n":1000}]],"before_resume":null,"budget":64,"fuel":64}
region add {"signature":{"params":[["to",{"Inout":"i32"}],["from",{"Inout":"i32"}]],"result":"unit"},"slots":{"t":{"Value":"i32"},"f":{"Value":"i32"},"sum":{"Value":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
a:0 ! Read ["t","to"]
a:1 ! Read ["f","from"]
a:2 ! Numeric ["sum","Add","t","f"]
a:3 ! Write ["to","sum"]
a:4 - Resource ["up","$literal:[\"unit\",{}]"]
a:5 ! Read ["u","up"]
a:6 - Return "u"
region count {"signature":{"params":[],"result":"unit"},"slots":{"query":{"QueryCursor":[[["cell","Write"],["skip","Without"]],true]},"left":{"Value":"entity"},"lp":{"Inout":"cell"},"rp":{"Inout":"cell"},"tp":{"Inout":"i32"},"np":{"Inout":"i32"},"done":{"Value":"unit"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
c:0 - OpenQuery ["query",[["cell","Write"],["skip","Without"]],true]
c:1 - Mark
c:2 - AdvanceQuery ["query",["left","lp",null,"rp"],"c:10"]
c:3 - Resource ["tp","total"]
c:4 ! Field ["np","rp","n"]
c:5 ! Call ["done","add",{"to":"tp","from":"np"}]
c:8 ! Back "c:1"
c:10 - Resource ["up","$literal:[\"unit\",{}]"]
c:11 ! Read ["u","up"]
c:12 - Return "u"
region twice {"signature":{"params":[],"result":"unit"},"slots":{"tp":{"Inout":"i32"},"done":{"Value":"unit"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
w:0 - Resource ["tp","total"]
w:1 ! Call ["done","add",{"to":"tp","from":"tp"}]
w:4 - Resource ["up","$literal:[\"unit\",{}]"]
w:5 ! Read ["u","up"]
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
    let program: Program = r#"{"session":"native.grow","entry":"grow","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"array<i32>":{"Array":"i32"},"mote":{"Record":{"n":"i32"}},"flow":{"Record":{"dx":"i32","dy":"i32"}},"flows":{"FixedArray":["flow",2]},"field":{"Record":{"flows":"flows"}}},"resources":{"field":["field",{"flows":[{"dx":5,"dy":7},{"dx":11,"dy":13}]}],"out":["i32",0],"$literal:[\"array<i32>\",[]]":["array<i32>",[]],"$literal:[\"unit\",{}]":["unit",{}]},"components":{"mote":"mote"},"installed":[[4,"mote",{"n":1}]],"before_resume":null,"budget":64,"fuel":64}
region grow {"signature":{"params":[],"result":"unit"},"slots":{"lp":{"Inout":"array<i32>"},"lv":{"Value":"array<i32>"},"arr":{"Inout":"array<i32>"},"fz":{"FrozenCursor":"i32"},"item":{"Value":"i32"},"pushed":{"Value":"unit"},"view":{"ReadOnly":"array<i32>"},"len":{"Value":"i32"},"one":{"Value":"i32"},"el":{"Inout":"i32"},"second":{"Value":"i32"},"fp":{"Inout":"field"},"flows":{"Inout":"flows"},"fe":{"Inout":"flow"},"flow":{"Value":"flow"},"fl":{"Inout":"flow"},"dyp":{"Inout":"i32"},"dy":{"Value":"i32"},"s1":{"Value":"i32"},"s2":{"Value":"i32"},"mv":{"Value":"mote"},"e":{"Value":"entity"},"op":{"Inout":"i32"},"up":{"Inout":"unit"},"u":{"Value":"unit"}},"owner":null,"lower":null}
g:0 - Resource ["lp","$literal:[\"array<i32>\",[]]"]
g:1 ! Read ["lv","lp"]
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
g:34 - Resource ["up","$literal:[\"unit\",{}]"]
g:35 ! Read ["u","up"]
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
        source.contains("n3_region_v2_array_read(ctx,")
            && source.contains("n3_region_v2_array_write(ctx,"),
        "标量 [i32] 资源数组应直接走 Region v2 读写路径"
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

fn compile(image: &Image, name: &str) -> (Library, PathBuf) {
    let dir = std::env::temp_dir().join(format!("nat-hosted-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let library_path = dir.join(format!("hosted.{}", std::env::consts::DLL_EXTENSION));
    fs::write(dir.join("program.ll"), &image.ll).unwrap();
    let mut clang = Command::new("clang");
    clang.current_dir(&dir).args(["-O3", "-Wno-override-module", "program.ll"]);
    if let Some((header, source)) = image.hosted_source() {
        fs::write(dir.join("n3.h"), header).unwrap();
        fs::write(dir.join("hosted.c"), source).unwrap();
        clang.arg("hosted.c");
    }
    if cfg!(target_vendor = "apple") { clang.arg("-dynamiclib"); } else { clang.arg("-shared"); }
    if cfg!(windows) {
        for index in image.symbols.values() {
            clang.arg("-Xlinker").arg(format!("/EXPORT:region{index}"));
        }
    } else { clang.arg("-fPIC"); }
    assert!(clang.arg("-o").arg(&library_path).status().unwrap().success());
    let library = unsafe { Library::open(&library_path).unwrap() };
    (library, dir)
}
