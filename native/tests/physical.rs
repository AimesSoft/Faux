//! 物理化：描述符的解析结果在两次回调之间复用，回调后全部重取，写屏障慢路径就地重取；
//! 检查仍在原位点。计数用 `N3_DESCRIPTOR_COUNT` 编出的库里的描述符加载计数器，确定性。
use faux_exec::{
    ir::Program,
    model::{Place, Root},
    reference::{FrameMeter, Session as Oracle},
};
use faux_native::program::{
    Image, lower_all_native_auto, lower_all_native_hosted,
    run::{Library, Session},
    without_physicalization,
};
use std::{fs, path::PathBuf, process::Command};

fn compile(image: &Image, name: &str) -> (Library, PathBuf) {
    let dir = std::env::temp_dir().join(format!("nat-physical-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let library_path = dir.join(format!("hosted.{}", std::env::consts::DLL_EXTENSION));
    fs::write(dir.join("program.ll"), &image.ll).unwrap();
    let mut clang = Command::new(faux_native::aot::find_clang().unwrap());
    clang.current_dir(&dir).args(["-O3", "-Wno-override-module", "-DN3_DESCRIPTOR_COUNT", "program.ll"]);
    if let Some((header, source)) = image.hosted_source() {
        fs::write(dir.join("n3.h"), header).unwrap();
        fs::write(dir.join("hosted.c"), source).unwrap();
        clang.arg("hosted.c");
    }
    if cfg!(target_vendor = "apple") { clang.arg("-dynamiclib"); } else { clang.arg("-shared").arg("-fPIC"); }
    clang.arg("-o").arg(&library_path);
    if cfg!(target_os = "linux") { clang.arg("-lm"); }
    assert!(clang.status().unwrap().success());
    let library = unsafe { Library::open(&library_path).unwrap() };
    (library, dir)
}

fn resource(oracle: &mut Oracle, name: &str) -> serde_json::Value {
    oracle.world.read(&Place { root: Root::Resource(name.into()), path: vec![] }).unwrap()
}

fn lower(program: &Program, roots: &[String], physical: bool) -> Image {
    let lower = || lower_all_native_hosted(program, roots, roots).unwrap();
    if physical { lower() } else { without_physicalization(lower) }
}

/// 跑一帧，返回这一帧的描述符加载数；结果资源与 exec 逐项比较。
fn loads_in_one_frame(program: &Program, root: &str, physical: bool, tag: &str, compared: &[&str]) -> u64 {
    let roots = [root.to_owned()];
    let image = lower(program, &roots, physical);
    let (library, dir) = compile(&image, tag);
    let mut native = unsafe { Session::new(program, &image, &library).unwrap() };
    let counter = library.symbol("n3_descriptor_loads").unwrap().cast::<u64>();
    unsafe { counter.write(0) };
    let got = native.step(&roots, vec![], 4096, 4096);
    let loads = unsafe { counter.read() };
    let mut oracle = Oracle::new(program).unwrap();
    let expected = oracle.step(&roots, vec![], FrameMeter { budget: 4096, fuel: 4096 }).unwrap().map(|_| ());
    assert_eq!(got, expected, "{tag}");
    for name in compared {
        assert_eq!(native.resource(name), resource(&mut oracle, name), "{tag} {name}");
    }
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
    loads
}

/// 两个圈数各跑一帧，差值除以圈数差得每圈的加载数；要求差值整除。
fn per_iteration(build: impl Fn(usize) -> Program, root: &str, physical: bool, tag: &str, compared: &[&str]) -> u64 {
    let [short, long] = [4usize, 12].map(|trips| {
        loads_in_one_frame(&build(trips), root, physical, &format!("{tag}-{}-{trips}", u8::from(physical)), compared)
    });
    assert_eq!((long - short) % 8, 0, "{tag}：每圈的加载数应是常数（{short}，{long}）");
    (long - short) / 8
}

/// 扫描循环：每圈下标取元素、读元素，对累加记录的两个字段各读改写一次。
fn scan_program(trips: usize) -> Program {
    let items = (1..=16).map(|index| index.to_string()).collect::<Vec<_>>().join(",");
    format!(r#"{{"session":"native.physical.scan","entry":"scan","layouts":{{"bool":"Bool","i32":"I32","unit":{{"Record":{{}}}},"items":{{"Array":"i32"}},"acc":{{"Record":{{"sum":"i32","count":"i32"}}}}}},"resources":{{"items":["items",[{items}]],"acc":["acc",{{"sum":0,"count":0}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":4096,"fuel":4096}}
region scan {{"signature":{{"params":[],"result":"unit"}},"slots":{{"xs":{{"Inout":"items"}},"ap":{{"Inout":"acc"}},"e":{{"Inout":"i32"}},"va":{{"Value":"i32"}},"sp":{{"Inout":"i32"}},"s":{{"Value":"i32"}},"cp":{{"Inout":"i32"}},"c":{{"Value":"i32"}},"i":{{"Value":"i32"}},"one":{{"Value":"i32"}},"limit":{{"Value":"i32"}},"cond":{{"Value":"bool"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
s:0 - Resource ["xs","items"]
s:1 - Resource ["ap","acc"]
s:2 - Int ["i",0]
s:3 - Int ["one",1]
s:4 - Int ["limit",{trips}]
s:5 ! Numeric ["cond","Lt","i","limit"]
s:6 - Branch ["cond","s:7","s:20"]
s:7 ! Index ["e","xs","i"]
s:8 ! Read ["va","e"]
s:9 ! Field ["sp","ap","sum"]
s:10 ! Read ["s","sp"]
s:11 ! Numeric ["s","Add","s","va"]
s:12 ! Write ["sp","s"]
s:13 ! Field ["cp","ap","count"]
s:14 ! Read ["c","cp"]
s:15 ! Numeric ["c","Add","c","one"]
s:16 ! Write ["cp","c"]
s:17 ! Numeric ["i","Add","i","one"]
s:18 ! Back "s:5"
s:20 - Const ["u",{{}}]
s:21 - Return "u"
"#).parse().unwrap()
}

#[test]
fn scan_loop_resolves_its_descriptors_once_before_the_loop() {
    let before = per_iteration(scan_program, "scan", false, "scan", &["acc", "items"]);
    let after = per_iteration(scan_program, "scan", true, "scan", &["acc", "items"]);
    println!("扫描循环每圈描述符加载：物理化前 {before}，物理化后 {after}");
    // 物理化前每圈 11 次：取长 2、下标投影 2、读元素 3（数组项都含父页），累加记录的两读两写各 1。
    // 已证明的有效性检查不求值，不计在内。
    assert_eq!((before, after), (11, 0));
}

/// 二维网格扫描：外层按行、内层按列，下标是 y * 宽 + x；内外两层循环都没有回调。
fn grid_program(rows: usize) -> Program {
    let cells = (0..64).map(|index| (index % 7).to_string()).collect::<Vec<_>>().join(",");
    format!(r#"{{"session":"native.physical.grid","entry":"grid","layouts":{{"bool":"Bool","i32":"I32","unit":{{"Record":{{}}}},"cells":{{"Array":"i32"}},"terrain":{{"Record":{{"cells":"cells","width":"i32","solid":"i32"}}}}}},"resources":{{"terrain":["terrain",{{"cells":[{cells}],"width":8,"solid":0}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":4096,"fuel":4096}}
region grid {{"signature":{{"params":[],"result":"unit"}},"slots":{{"t":{{"Inout":"terrain"}},"cs":{{"Inout":"cells"}},"wp":{{"Inout":"i32"}},"w":{{"Value":"i32"}},"sp":{{"Inout":"i32"}},"n":{{"Value":"i32"}},"y":{{"Value":"i32"}},"x":{{"Value":"i32"}},"rows":{{"Value":"i32"}},"at":{{"Value":"i32"}},"e":{{"Inout":"i32"}},"v":{{"Value":"i32"}},"zero":{{"Value":"i32"}},"one":{{"Value":"i32"}},"more":{{"Value":"bool"}},"hit":{{"Value":"bool"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
g:0 - Resource ["t","terrain"]
g:1 ! Field ["cs","t","cells"]
g:2 ! Field ["wp","t","width"]
g:3 ! Field ["sp","t","solid"]
g:4 - Int ["zero",0]
g:5 - Int ["one",1]
g:6 - Int ["rows",{rows}]
g:7 - Int ["n",0]
g:8 - Int ["y",0]
row:0 ! Numeric ["more","Lt","y","rows"]
row:1 - Branch ["more","row:2","end:0"]
row:2 - Int ["x",0]
col:0 ! Read ["w","wp"]
col:1 ! Numeric ["more","Lt","x","w"]
col:2 - Branch ["more","col:3","next:0"]
col:3 ! Numeric ["at","Mul","y","w"]
col:4 ! Numeric ["at","Add","at","x"]
col:5 ! Index ["e","cs","at"]
col:6 ! Read ["v","e"]
col:7 ! Numeric ["hit","Gt","v","zero"]
col:8 - Branch ["hit","col:9","col:10"]
col:9 ! Numeric ["n","Add","n","one"]
col:10 ! Numeric ["x","Add","x","one"]
col:11 ! Back "col:0"
next:0 ! Numeric ["y","Add","y","one"]
next:1 ! Back "row:0"
end:0 ! Write ["sp","n"]
end:1 - Const ["u",{{}}]
end:2 - Return "u"
"#).parse().unwrap()
}

#[test]
fn nested_grid_scan_resolves_its_descriptors_once_per_frame() {
    let loads = |rows: usize, physical: bool| loads_in_one_frame(&grid_program(rows), "grid", physical,
        &format!("grid-{}-{rows}", u8::from(physical)), &["terrain"]);
    let before = [loads(2, false), loads(6, false)];
    let after = [loads(2, true), loads(6, true)];
    println!("网格扫描每帧描述符加载（2 行，6 行）：物理化前 {before:?}，物理化后 {after:?}");
    // 物理化前每格 8 次（读宽度 1，取长 2，下标投影 2，读元素 3），每行另有一次行尾的读宽度 1；
    // 物理化后与行数无关。
    assert_eq!(before[1] - before[0], 4 * (8 * 8 + 1));
    assert_eq!(after[0], after[1]);
}

/// 循环里有一次回调（文本拼接经宿主）：回调后用到的地址每圈重取一次，循环外的不再预先解析。
fn callback_loop_program(trips: usize) -> Program {
    format!(r#"{{"session":"native.physical.callback","entry":"main","layouts":{{"bool":"Bool","i32":"I32","text":"Text","unit":{{"Record":{{}}}},"items":{{"Array":"i32"}},"acc":{{"Record":{{"sum":"i32","label":"text"}}}}}},"resources":{{"items":["items",[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16]],"acc":["acc",{{"sum":0,"label":""}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":4096,"fuel":4096}}
region main {{"signature":{{"params":[],"result":"unit"}},"slots":{{"xs":{{"Inout":"items"}},"ap":{{"Inout":"acc"}},"e":{{"Inout":"i32"}},"va":{{"Value":"i32"}},"sp":{{"Inout":"i32"}},"s":{{"Value":"i32"}},"i":{{"Value":"i32"}},"one":{{"Value":"i32"}},"limit":{{"Value":"i32"}},"cond":{{"Value":"bool"}},"a":{{"Value":"text"}},"t":{{"Value":"text"}},"u":{{"Value":"unit"}}}},"owner":null,"lower":null}}
s:0 - Resource ["xs","items"]
s:1 - Resource ["ap","acc"]
s:2 - Int ["i",0]
s:3 - Int ["one",1]
s:4 - Int ["limit",{trips}]
s:5 - Const ["a","x"]
s:6 ! Numeric ["cond","Lt","i","limit"]
s:7 - Branch ["cond","s:8","s:20"]
s:8 ! Index ["e","xs","i"]
s:9 ! Read ["va","e"]
s:10 ! Builtin ["t","TextConcat",["a","a"],false]
s:11 ! Field ["sp","ap","sum"]
s:12 ! Read ["s","sp"]
s:13 ! Numeric ["s","Add","s","va"]
s:14 ! Write ["sp","s"]
s:15 ! Numeric ["i","Add","i","one"]
s:16 ! Back "s:6"
s:20 - Const ["u",{{}}]
s:21 - Return "u"
"#).parse().unwrap()
}

#[test]
fn a_callback_in_the_loop_refetches_what_follows_it_each_iteration() {
    let before = per_iteration(callback_loop_program, "main", false, "callback", &["acc"]);
    let after = per_iteration(callback_loop_program, "main", true, "callback", &["acc"]);
    println!("含回调的循环每圈描述符加载：物理化前 {before}，物理化后 {after}");
    // 物理化后每圈恰好把循环用到的两个地址各解析一次：回调前的数组视图（2），回调后的资源根页（1）。
    assert_eq!((before, after), (9, 3));
}

/// 直线代码：同一资源的两个字段读之间有没有回调。
fn straight_program(callback: bool) -> Program {
    let middle = if callback { r#"m:3 ! Builtin ["t","TextConcat",["a","a"],false]"# } else { r#"m:3 - Const ["t","y"]"# };
    format!(r#"{{"session":"native.physical.straight","entry":"main","layouts":{{"bool":"Bool","i32":"I32","text":"Text","pair":{{"Record":{{"left":"i32","right":"i32"}}}}}},"resources":{{"pair":["pair",{{"left":20,"right":22}}]}},"components":{{}},"installed":[],"before_resume":null,"budget":64,"fuel":64}}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"p":{{"Inout":"pair"}},"lp":{{"Inout":"i32"}},"rp":{{"Inout":"i32"}},"l":{{"Value":"i32"}},"r":{{"Value":"i32"}},"sum":{{"Value":"i32"}},"a":{{"Value":"text"}},"t":{{"Value":"text"}}}},"owner":null,"lower":null}}
m:0 - Resource ["p","pair"]
m:1 ! Field ["lp","p","left"]
m:2 ! Read ["l","lp"]
m:9 - Const ["a","x"]
{middle}
m:4 ! Field ["rp","p","right"]
m:5 ! Read ["r","rp"]
m:6 ! Numeric ["sum","Add","l","r"]
m:7 - Return "sum"
"#).parse().unwrap()
}

#[test]
fn a_callback_kills_every_address_and_nothing_else_does() {
    let without = loads_in_one_frame(&straight_program(false), "main", true, "straight-0", &["pair"]);
    let with = loads_in_one_frame(&straight_program(true), "main", true, "straight-1", &["pair"]);
    assert_eq!((without, with), (1, 2));
}

/// 同列标量写触发页备份（运行时随之重描述同列的数组）之后，读写循环里缓存的数组。
fn backup_program() -> Program {
    r#"{"session":"native.physical.backup","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"ints":{"Array":"i32"},"store":{"Record":{"n":"i32","xs":"ints"}}},"resources":{"store":["store",{"n":0,"xs":[10,20,30,40]}],"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":4096,"fuel":4096}
region main {"signature":{"params":[],"result":"unit"},"slots":{"sp":{"Inout":"store"},"np":{"Inout":"i32"},"xs":{"Inout":"ints"},"e":{"Inout":"i32"},"f":{"Inout":"i32"},"v":{"Value":"i32"},"w":{"Value":"i32"},"total":{"Value":"i32"},"i":{"Value":"i32"},"zero":{"Value":"i32"},"one":{"Value":"i32"},"limit":{"Value":"i32"},"more":{"Value":"bool"},"op":{"Inout":"i32"},"u":{"Value":"unit"}},"owner":null,"lower":null}
m:0 - Resource ["sp","store"]
m:1 ! Field ["xs","sp","xs"]
m:2 ! Field ["np","sp","n"]
m:3 - Int ["zero",0]
m:4 - Int ["one",1]
m:5 - Int ["limit",4]
m:6 - Int ["i",0]
m:7 - Int ["total",0]
loop:0 ! Numeric ["more","Lt","i","limit"]
loop:1 - Branch ["more","loop:2","done:0"]
loop:2 ! Index ["e","xs","i"]
loop:3 ! Read ["v","e"]
loop:4 ! Write ["np","v"]
loop:5 ! Numeric ["w","Add","v","one"]
loop:6 ! Write ["e","w"]
loop:7 ! Index ["f","xs","zero"]
loop:8 ! Read ["w","f"]
loop:9 ! Numeric ["total","Add","total","w"]
loop:10 ! Read ["w","e"]
loop:11 ! Numeric ["total","Add","total","w"]
loop:12 ! Numeric ["i","Add","i","one"]
loop:13 ! Back "loop:0"
done:0 - Resource ["op","out"]
done:1 ! Write ["op","total"]
done:2 - Const ["u",{}]
done:3 - Return "u"
"#.parse().unwrap()
}

#[test]
fn page_backup_inside_a_loop_refetches_the_cached_array() {
    let program = backup_program();
    let roots = ["main".to_owned()];
    let image = lower(&program, &roots, true);
    let (_, source) = image.hosted_source().unwrap();
    let body = source.split("N6_EXPORT uint32_t").nth(1).unwrap();
    // 数组视图在进循环的边上解析一次；页备份和数组页备份返回后都就地重取。
    let hoisted = body.find("n6_array_ref(").unwrap();
    assert!(hoisted < body.find("n6_block_1:").unwrap(), "数组视图应在循环外解析");
    for backup in ["n6_backup_page(ctx,", "n6_backup_array(ctx,"] {
        let at = body.find(backup).unwrap();
        assert!(body[at..].split('}').next().unwrap().contains("n6_array_ref("), "{backup} 之后应重取数组视图");
    }
    let (library, dir) = compile(&image, "backup");
    // 预算与燃料逐个扫：每个故障点上世界都要和 exec 一致；够用时慢路径必然走过。
    for budget in 0..=6u64 {
        for fuel in [0u64, 4096] {
            let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
            let mut oracle = Oracle::new(&program).unwrap();
            let got = native.step(&roots, vec![], budget, fuel);
            let expected = oracle.step(&roots, vec![], FrameMeter { budget, fuel }).unwrap().map(|_| ());
            assert_eq!(got, expected, "budget={budget} fuel={fuel}");
            for name in ["store", "out"] {
                assert_eq!(native.resource(name), resource(&mut oracle, name), "budget={budget} fuel={fuel} {name}");
            }
        }
    }
    // 连续多帧：每帧开始时页是干净的，第一次写再走一遍页备份和重描述。
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    for _ in 0..3 {
        native.step(&roots, vec![], 4096, 4096).unwrap();
        oracle.step(&roots, vec![], FrameMeter { budget: 4096, fuel: 4096 }).unwrap().unwrap();
        for name in ["store", "out"] {
            assert_eq!(native.resource(name), resource(&mut oracle, name));
        }
    }
    assert!(native.region_counts().array_describes >= 3, "页备份应让运行时重描述同列的数组");
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

/// 对抗用例集里的页备份用例原样：经封闭原生镜像（能进区域就进区域）跑，与 exec 一致。
#[test]
fn the_adversarial_page_backup_case_matches_exec() {
    let program: Program = r#"{"session":"adversarial","entry":"main","layouts":{"i32":"I32","bool":"Bool","Ints":{"Array":"i32"},"Cell":{"Record":{"value":"i32","items":"Ints"}},"Row":{"FixedArray":["Cell",1]},"unit":{"Record":{}}},"resources":{"row":["Row",[{"value":1,"items":[2,3]}]],"observed":["Ints",[0]]},"components":{},"installed":[],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"unit"},"slots":{"row":{"Inout":"Row"},"whole":{"Value":"Row"},"cell":{"Inout":"Cell"},"scalar":{"Inout":"i32"},"items":{"Inout":"Ints"},"cached":{"Value":"Ints"},"observed":{"Inout":"Ints"},"zero":{"Value":"i32"},"one":{"Value":"i32"},"two":{"Value":"i32"},"count":{"Value":"i32"},"value":{"Value":"i32"},"more":{"Value":"bool"},"unit":{"Value":"unit"}},"owner":null,"lower":null}
init:0 - Resource ["row","row"]
init:1 - Int ["zero",0]
init:2 ! Index ["cell","row","zero"]
init:3 ! Field ["scalar","cell","value"]
init:4 ! Field ["items","cell","items"]
init:5 ! Read ["cached","items"]
init:6 - Int ["one",1]
init:7 - Int ["two",2]
init:8 - Int ["count",0]
loop:0 - Int ["value",9]
loop:1 ! Write ["scalar","value"]
loop:2 ! Read ["whole","row"]
loop:3 ! Add ["count","count","one"]
loop:4 - Less ["more","count","two"]
loop:5 - Branch ["more","again:0","done:0"]
again:0 ! Back "loop:0"
done:0 - Resource ["observed","observed"]
done:1 ! Write ["observed","cached"]
done:2 - Const ["unit",{}]
done:3 - Return "unit"
"#.parse().unwrap();
    program.check().unwrap();
    let roots = ["main".to_owned()];
    let (image, _) = lower_all_native_auto(&program, &roots).unwrap();
    let (library, dir) = compile(&image, "adversarial");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    for _ in 0..3 {
        let expected = oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().map(|_| ());
        assert_eq!(native.step(&roots, vec![], 64, 64), expected);
        for name in ["row", "observed"] {
            assert_eq!(native.resource(name), resource(&mut oracle, name));
        }
    }
    assert_eq!(native.resource("observed"), serde_json::json!([2, 3]));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}

/// 组件根的地址值在销毁实体（经宿主）之后失效：之后对同一位置的读在原位点报位置失效，整帧回滚。
#[test]
fn destroying_an_entity_between_cached_component_accesses_matches_exec() {
    let program: Program = r#"{"session":"native.physical.destroy","entry":"main","layouts":{"bool":"Bool","i32":"I32","entity":"Entity","pos":{"Record":{"x":"i32","y":"i32"}}},"resources":{"out":["i32",0]},"components":{"pos":"pos"},"installed":[[7,"pos",{"x":5,"y":6}]],"before_resume":null,"budget":64,"fuel":64}
region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Inout":"pos"},"xp":{"Inout":"i32"},"yp":{"Inout":"i32"},"x":{"Value":"i32"},"y":{"Value":"i32"},"sum":{"Value":"i32"},"e":{"Value":"entity"},"op":{"Inout":"i32"}},"owner":null,"lower":null}
d:0 ! Component ["p",7,"pos"]
d:1 ! Field ["xp","p","x"]
d:2 ! Read ["x","xp"]
d:3 ! Field ["yp","p","y"]
d:4 ! Read ["y","yp"]
d:5 ! Numeric ["sum","Add","x","y"]
d:6 - Resource ["op","out"]
d:7 ! Write ["op","sum"]
d:8 - Const ["e",7]
d:9 - Destroy "e"
d:10 ! Read ["y","yp"]
d:11 - Return "sum"
"#.parse().unwrap();
    program.check().unwrap();
    let roots = ["main".to_owned()];
    let image = lower(&program, &roots, true);
    let (_, source) = image.hosted_source().unwrap();
    assert!(source.contains("N6PageRef"), "组件字段读应走地址值");
    let (library, dir) = compile(&image, "destroy");
    let mut native = unsafe { Session::new(&program, &image, &library).unwrap() };
    let mut oracle = Oracle::new(&program).unwrap();
    let expected = oracle.step(&roots, vec![], FrameMeter { budget: 64, fuel: 64 }).unwrap().map(|_| ());
    assert_eq!(expected.as_ref().unwrap_err().site.to_string(), "d:10");
    assert_eq!(native.step(&roots, vec![], 64, 64), expected);
    assert_eq!(native.resource("out"), resource(&mut oracle, "out"));
    drop(native);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}
