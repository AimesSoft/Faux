//! 区域内调用：未内联的调用经会话入口槽进入被调者的区域入口，调用者不编进被调者的符号。
//! 全速版会展开这些小函数，这里降级时不内联，让调用都经入口槽。
use faux_exec::{
    ir::Program,
    model::{Place, Root},
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::program::{
    Image,
    run::{Library, Session},
    without_inlining,
};
use std::{fs, path::PathBuf, process::Command};

fn compile(image: &Image, name: &str) -> (Library, PathBuf) {
    let dir = std::env::temp_dir().join(format!("nat-region-calls-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let library_path = dir.join(format!("hosted.{}", std::env::consts::DLL_EXTENSION));
    fs::write(dir.join("program.ll"), &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.current_dir(&dir).args(["-O3", "-Wno-override-module", "program.ll"]);
    let (header, source) = image.hosted_source().unwrap();
    fs::write(dir.join("n3.h"), header).unwrap();
    fs::write(dir.join("hosted.c"), source).unwrap();
    clang.arg("hosted.c");
    if cfg!(target_vendor = "apple") { clang.arg("-dynamiclib"); } else { clang.arg("-shared").arg("-fPIC"); }
    clang.arg("-o").arg(&library_path);
    if cfg!(target_os = "linux") { clang.arg("-lm"); }
    assert!(clang.status().unwrap().success());
    let library = unsafe { Library::open(&library_path).unwrap() };
    (library, dir)
}

fn lower_all_native_hosted(program: &Program, roots: &[String], targets: &[String]) -> Result<Image, String> {
    without_inlining(|| faux_native::program::lower_all_native_hosted(program, roots, targets))
}

fn resource(oracle: &mut Oracle, name: &str) -> serde_json::Value {
    oracle.world.read(&Place { root: Root::Resource(name.into()), path: vec![] }).unwrap()
}

/// 每帧都与 exec 比故障和资源；返回各帧的结果。
fn frames_match(program: &Program, roots: &[String], tag: &str, frames: usize, meter: (u64, u64)) -> Vec<Result<(), String>> {
    let image = lower_all_native_hosted(program, roots, roots).unwrap();
    let (library, dir) = compile(&image, tag);
    let mut native = unsafe { Session::new(program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(program).unwrap();
    let mut outcomes = vec![];
    for frame in 0..frames {
        let expected = oracle.step(roots, vec![], FrameMeter { budget: meter.0, fuel: meter.1 }).unwrap().map(|_| ());
        let got = native.step(roots, vec![], meter.0, meter.1);
        assert_eq!(got, expected, "{tag} 第 {frame} 帧");
        for name in program.config.resources.keys() {
            assert_eq!(native.resource(name), resource(&mut oracle, name), "{tag} 第 {frame} 帧 {name}");
        }
        outcomes.push(expected.map_err(|fault| format!("{:?}@{}", fault.kind, fault.site)));
    }
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
    outcomes
}

/// 调用者只经入口槽进入被调者；被调者里的故障原样以被调者的位点报出。
#[test]
fn native_calls_native_through_the_entry_slot() {
    let program: Program = r#"{"session":"native.calls.slot","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region add {"signature":{"params":[["x",{"Value":"i32"}],["y",{"Value":"i32"}]],"result":"i32"},"slots":{"s":{"Value":"i32"}},"owner":null,"lower":null}
a:0 ! Numeric ["s","Add","x","y"]
a:1 - Return "s"
region main {"signature":{"params":[],"result":"unit"},"slots":{"a":{"Value":"i32"},"b":{"Value":"i32"},"r":{"Value":"i32"},"op":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Resource ["op","out"]
m:1 ! Read ["a","op"]
m:2 - Int ["b",2000000000]
m:3 ! Call ["r","add",{"x":"a","y":"b"}]
m:6 ! Write ["op","r"]
m:7 - Const ["u",{}]
m:8 - Return "u"
"#.parse().unwrap();
    let roots = ["main".to_owned()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (_, source) = image.hosted_source().unwrap();
    // 段根排第一（n6_hosted_0），被调者是后发现的调用入口（n6_hosted_1）。
    let body = source.split("uint32_t n6_hosted_0(").nth(1).unwrap().split("\nN6_EXPORT").next().unwrap();
    assert!(body.contains("->slots + 0") && !body.contains("n6_hosted_1"), "调用者经入口槽调用，不编进被调者的符号");
    let outcomes = frames_match(&program, &roots, "slot", 2, (64, 64));
    assert_eq!(outcomes, [Ok(()), Err("Overflow@a:0".into())]);
}

/// 被调者发的宿主操作按被调者自己的描述符表解析；动态文本句柄跨入口传递仍有效。
#[test]
fn callee_host_operations_use_the_callee_descriptors_and_texts_cross_entries() {
    let program: Program = r#"{"session":"native.calls.text","entry":"main","layouts":{"bool":"Bool","i32":"I32","text":"Text","unit":{"Record":{}}},"resources":{"left":["text","L"],"right":["text","R"],"out":["text",""]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region tail {"signature":{"params":[["prefix",{"Value":"text"}]],"result":"text"},"slots":{"rp":{"Inout":"text"},"r":{"Value":"text"},"t":{"Value":"text"}},"owner":null,"lower":null}
t:0 - Resource ["rp","right"]
t:1 ! Read ["r","rp"]
t:2 ! Builtin ["t","TextConcat",["prefix","r"],false]
t:3 - Return "t"
region main {"signature":{"params":[],"result":"unit"},"slots":{"lp":{"Inout":"text"},"l":{"Value":"text"},"sep":{"Value":"text"},"mid":{"Value":"text"},"r":{"Value":"text"},"op":{"Inout":"text"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Resource ["lp","left"]
m:1 ! Read ["l","lp"]
m:2 - Const ["sep","-"]
m:3 ! Builtin ["mid","TextConcat",["l","sep"],false]
m:4 ! Call ["r","tail",{"prefix":"mid"}]
m:7 - Resource ["op","out"]
m:8 ! Write ["op","r"]
m:9 - Const ["u",{}]
m:10 - Return "u"
"#.parse().unwrap();
    let roots = ["main".to_owned()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    assert!(image.hosted_source().unwrap().1.contains("->slots + 0"));
    frames_match(&program, &roots, "text", 2, (64, 64));
}

/// 被调者用帧内动态数组且扩容；同一深度的兄弟调用复用缓冲，嵌套两层各用各的。
#[test]
fn nested_callees_keep_their_own_frame_buffers() {
    let program: Program = r#"{"session":"native.calls.buffers","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"array<i32>":{"Array":"i32"}},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":4096,"fuel":4096}
region fill {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"lv":{"Value":"array<i32>"},"arr":{"Inout":"array<i32>"},"i":{"Value":"i32"},"one":{"Value":"i32"},"ten":{"Value":"i32"},"v":{"Value":"i32"},"more":{"Value":"bool"},"pushed":{"Value":"unit"},"last":{"Value":"i32"},"el":{"Inout":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
f:0 - Const ["lv",[]]
f:1 - Local ["arr","lv"]
f:2 - Int ["i",0]
f:3 - Int ["one",1]
f:4 - Int ["ten",10]
f:5 ! Numeric ["more","Lt","i","n"]
f:6 - Branch ["more","f:7","f:20"]
f:7 ! Numeric ["v","Mul","i","ten"]
f:8 ! Builtin ["pushed","ArrayPush",["arr","v"],false]
f:9 ! Numeric ["i","Add","i","one"]
f:10 ! Back "f:5"
f:20 ! Numeric ["last","Sub","n","one"]
f:21 ! Index ["el","arr","last"]
f:22 ! Read ["r","el"]
f:23 - Return "r"
region middle {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"three":{"Value":"i32"},"m":{"Value":"i32"},"a":{"Value":"i32"},"b":{"Value":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":null}
d:0 ! Call ["a","fill",{"n":"n"}]
d:3 - Int ["three",3]
d:4 ! Numeric ["m","Add","n","three"]
d:5 ! Call ["b","fill",{"n":"m"}]
d:8 ! Numeric ["r","Add","a","b"]
d:9 - Return "r"
region main {"signature":{"params":[],"result":"unit"},"slots":{"k":{"Value":"i32"},"one":{"Value":"i32"},"five":{"Value":"i32"},"lim":{"Value":"i32"},"n":{"Value":"i32"},"r":{"Value":"i32"},"acc":{"Value":"i32"},"more":{"Value":"bool"},"op":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Int ["k",0]
m:1 - Int ["one",1]
m:2 - Int ["five",5]
m:3 - Int ["lim",3]
m:4 - Int ["acc",0]
m:5 ! Numeric ["more","Lt","k","lim"]
m:6 - Branch ["more","m:7","m:20"]
m:7 ! Numeric ["n","Add","k","five"]
m:8 ! Call ["r","middle",{"n":"n"}]
m:11 ! Numeric ["acc","Add","acc","r"]
m:12 ! Numeric ["k","Add","k","one"]
m:13 ! Back "m:5"
m:20 - Resource ["op","out"]
m:21 ! Write ["op","acc"]
m:22 - Const ["u",{}]
m:23 - Return "u"
"#.parse().unwrap();
    let roots = ["main".to_owned()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    assert!(image.hosted_source().unwrap().1.contains("->slots + 0"));
    frames_match(&program, &roots, "buffers", 2, (4096, 4096));
}

/// 调用者遍历查询时调用的被调者自己也开查询：回来后调用者的查询从原处继续。
#[test]
fn a_callee_query_does_not_disturb_the_caller_query() {
    let program: Program = r#"{"session":"native.calls.query","entry":"main","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","unit":{"Record":{}},"cell":{"Record":{"n":"i32"}}},"resources":{"out":["i32",0]},"components":{"cell":"cell"},"installed":[[3,"cell",{"n":1}],[5,"cell",{"n":10}],[9,"cell",{"n":100}]],"before_resume":null,"budget":256,"fuel":256}
region census {"signature":{"params":[],"result":"i32"},"slots":{"q":{"QueryCursor":[[["cell","Read"]],false]},"e":{"Value":"entity"},"cp":{"ReadOnly":"cell"},"count":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
c:0 - OpenQuery ["q",[["cell","Read"]],false]
c:1 - Int ["count",0]
c:2 - Int ["one",1]
c:3 - Mark
c:4 - AdvanceQuery ["q",["e","cp"],"c:10"]
c:5 ! Numeric ["count","Add","count","one"]
c:6 ! Back "c:3"
c:10 - Return "count"
region main {"signature":{"params":[],"result":"unit"},"slots":{"q":{"QueryCursor":[[["cell","Read"]],false]},"e":{"Value":"entity"},"cp":{"ReadOnly":"cell"},"np":{"ReadOnly":"i32"},"n":{"Value":"i32"},"k":{"Value":"i32"},"t":{"Value":"i32"},"total":{"Value":"i32"},"op":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - OpenQuery ["q",[["cell","Read"]],false]
m:1 - Int ["total",0]
m:2 - Mark
m:3 - AdvanceQuery ["q",["e","cp"],"m:20"]
m:4 ! Field ["np","cp","n"]
m:5 ! Read ["n","np"]
m:6 ! Call ["k","census",{}]
m:9 ! Numeric ["t","Mul","n","k"]
m:10 ! Numeric ["total","Add","total","t"]
m:11 ! Back "m:2"
m:20 - Resource ["op","out"]
m:21 ! Write ["op","total"]
m:22 - Const ["u",{}]
m:23 - Return "u"
"#.parse().unwrap();
    program.check().unwrap();
    let roots = ["main".to_owned()];
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    assert!(image.hosted_source().unwrap().1.contains("->slots + 0"));
    frames_match(&program, &roots, "query", 2, (256, 256));
    let image = lower_all_native_hosted(&program, &roots, &roots).unwrap();
    let (library, dir) = compile(&image, "query-total");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    native.step(&roots, vec![], 256, 256).unwrap();
    assert_eq!(native.resource("out"), serde_json::json!(333));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

/// 有归属的调用者调无归属的被调者：被调者的沿袭计费跟着调用者的归属计燃料。
#[test]
fn an_unowned_callee_inherits_the_owner_of_its_caller() {
    let program: Program = r#"{"session":"native.calls.owner","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region spin {"signature":{"params":[["n",{"Value":"i32"}]],"result":"i32"},"slots":{"i":{"Value":"i32"},"one":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
s:0 - Int ["i",0]
s:1 - Int ["one",1]
s:2 ! Numeric ["more","Lt","i","n"]
s:3 - Branch ["more","s:4","s:10"]
s:4 ! Numeric ["i","Add","i","one"]
s:5 ! Back "s:2"
s:10 - Return "i"
region main {"signature":{"params":[],"result":"unit"},"slots":{"n":{"Value":"i32"},"r":{"Value":"i32"},"op":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":"main","lower":null}
m:0 - Int ["n",6]
m:1 ! Call ["r","spin",{"n":"n"}]
m:4 - Resource ["op","out"]
m:5 ! Write ["op","r"]
m:6 - Const ["u",{}]
m:7 - Return "u"
"#.parse().unwrap();
    program.check().unwrap();
    let roots = ["main".to_owned()];
    // 燃料逐个扫：耗尽的位点必须与 exec 相同，够用时结果相同。
    for fuel in 0..10 {
        frames_match(&program, &roots, &format!("owner-{fuel}"), 1, (64, fuel));
    }
}
