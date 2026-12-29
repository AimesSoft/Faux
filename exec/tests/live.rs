//! 规范活性分析的单元测试：死槽的活衍生位置、`ProbePlace` 派生的位置、数组游标与元素、
//! 单分支局部根与被覆盖局部根、以及覆盖全仓库样例的硬约束。每组先让程序过执行形检查，确保样例本身合法。

use faux_exec::{ir::Program, live};

fn program(text: &str) -> Program {
    let program: Program = text.parse().unwrap();
    program.check().unwrap();
    program
}

fn saved(program: &Program, region: &str, site: &str) -> Vec<String> {
    let region = &program.regions[region];
    let pc = region
        .steps
        .iter()
        .position(|step| step.site.to_string() == site)
        .unwrap();
    let live = faux_exec::live::analyze(program, region);
    assert!(live.suspends(pc), "{site} 不是挂起点");
    live.saved(pc).iter().cloned().collect()
}

/// 死槽的活衍生位置：局部 `p` 在挂起点之后再也不读，但它的字段位置 `x` 还活，所以帧状态里
/// 必须有 `x`，`p` 作为 `x` 追溯到的局部根也必须进去；同时不相干的死槽 `unused` 不能进去。
#[test]
fn dead_local_with_a_live_derived_position_keeps_its_root() {
    let program = program(DEAD);
    let live = faux_exec::live::analyze(&program, &program.regions["main"]);
    assert_eq!(
        live.before(5).iter().cloned().collect::<Vec<_>>(),
        ["x"],
        "挂起点之后的活槽里只有 x"
    );
    // `x` 活，`p` 死，`unused` 也死。
    assert_eq!(saved(&program, "main", "yield:0"), ["p", "x"]);
}

/// `ProbePlace` 派生的位置：字段位置来自带第二个出口的探测，闭包要穿过它找到局部根。
#[test]
fn probe_place_derived_position_is_traced_to_its_local_root() {
    let program = program(PROBE);
    assert_eq!(saved(&program, "main", "check:0"), ["p", "x"]);
}

/// 游标：`ArrayCursor` 本身活，闭包沿 `OpenArray` 找到局部根；用户代码不再读局部数组值，
/// 但游标还指着它，帧状态里必须有根。
#[test]
fn live_array_cursor_keeps_the_root_of_its_array() {
    let program = program(CURSOR);
    assert_eq!(saved(&program, "main", "loop:0"), ["c", "p"]);
}

/// 反过来：挂起点之后不读的槽一个都不进帧状态，闭包不会把不相干的局部根拉进来。
#[test]
fn a_suspension_with_nothing_live_saves_nothing() {
    let program = program(EMPTY);
    assert!(saved(&program, "main", "yield:0").is_empty());
}

/// 可能挂起的调用也是挂起点：帧状态存调用前活着的槽，被调者的结果槽不在里面（它由
/// `FrameState.result` 单列），哪怕恢复之后马上读它。`Copy` 派生的位置同样追溯到局部根。
#[test]
fn call_that_suspends_saves_live_slots_but_not_the_result_slot() {
    let program = program(CALL);
    // 恢复点之前的活槽是 `alias`、`r`；帧状态存 `alias` 与根 `p`，结果槽 `r` 由 `FrameState.result`
    // 单列，不进 `slots`。
    let live = faux_exec::live::analyze(&program, &program.regions["main"]);
    assert_eq!(
        live.before(5).iter().cloned().collect::<Vec<_>>(),
        ["alias", "r"],
        "恢复点之后的活槽含结果槽"
    );
    assert_eq!(saved(&program, "main", "call:0"), ["alias", "p"]);
}

#[test]
fn recursion_requires_a_synchronous_path_back_to_the_caller() {
    let p = program(RECURSIVE);
    // main 只进入环。bridge 位于两个环之间。只有排队边和未执行的下层声明指向 queued。
    assert_eq!(
        live::recursive(&p),
        ["body".into(), "layer".into(), "self".into()].into()
    );
    assert!(live::suspending(&p).is_empty());
    assert!(live::suspension_path(&p, "main").is_empty());
}

#[test]
fn synchronous_continuations_save_roots_and_exclude_results_for_call_and_next() {
    let p = program(RECURSIVE);
    let targets = live::recursive(&p);
    let main = &p.regions["main"];
    let mut with_queue = targets.clone();
    with_queue.insert("queued".into());
    let calls = live::analyze_with_calls(&p, main, &with_queue);
    assert!(!calls.suspends(1)); // Start
    assert!(!calls.suspends(2)); // Schedule
    assert!(calls.suspends(3));
    assert_eq!(calls.saved(3), &["n".into()].into());
    assert!(!live::analyze(&p, main).suspends(3));

    let layer = &p.regions["layer"];
    let next = live::analyze_with_calls(&p, layer, &targets);
    assert!(next.suspends(3));
    assert_eq!(next.saved(3), &["alias".into(), "p".into()].into());
    assert_eq!(next.pinned_locals(3), &[1].into());
    assert!(!live::analyze(&p, layer).suspends(3));
    let body = live::analyze_with_calls(&p, &p.regions["body"], &targets);
    assert!(body.suspends(0));
    assert!(!body.suspends(1)); // 该调用的目的地在环外。
}

#[test]
fn explicit_targets_replace_suspending_callees_and_keep_yield() {
    let p = program(CALL);
    let none = live::recursive(&p);
    assert!(none.is_empty());
    let main = &p.regions["main"];
    assert!(!live::analyze_with_calls(&p, main, &none).suspends(4));
    assert!(live::analyze_with_calls(&p, &p.regions["pause"], &none).suspends(0));
    let calls = live::analyze_with_calls(&p, main, &live::suspending(&p));
    assert_eq!(calls.saved(4), live::analyze(&p, main).saved(4));
    assert_eq!(
        live::suspension_path(&p, "main"),
        ["main@call:0", "pause@pause:0"]
    );
}

#[test]
fn deep_call_graph_uses_an_explicit_analysis_stack() {
    let mut p = program(RECURSIVE);
    let mut link = p.regions["self"].clone();
    p.regions.clear();
    p.config.entry = "r0".into();
    for i in 0..4096 {
        let target = if i == 4095 { 2048 } else { i + 1 };
        let faux_exec::ir::Op::Call(_, name, _) = &mut link.steps[0].op else {
            unreachable!()
        };
        *name = format!("r{target}");
        for step in &mut link.steps {
            step.site.node = format!("r{i}");
        }
        p.regions.insert(format!("r{i}"), link.clone());
    }
    p.check().unwrap();
    assert_eq!(
        live::recursive(&p),
        (2048..4096).map(|i| format!("r{i}")).collect()
    );
}

/// 存档票被转交后不再在场，不能出现在帧状态里。
#[test]
fn a_handed_off_save_ticket_leaves_the_live_set() {
    let program = program(TICKET);
    assert!(saved(&program, "main", "tail:0").is_empty());
}

/// 全仓库样例上的第一条硬约束：**活槽必须处处在场**。
///
/// 帧状态只保存活槽，构形时按名字从槽表取值；活性分析要是把一个只在部分路径上写了值的槽算成
/// 活的，帧状态就会在缺值的那条路径上取不到值。所以每个程序点的活槽都必须落在"各路径都在场"
/// 的集合里。
#[test]
fn live_slots_are_always_present_on_every_path() {
    for (name, text) in fixtures() {
        let program = program(&text);
        for (id, region) in &program.regions {
            let live = faux_exec::live::analyze(&program, region);
            for pc in 0..region.steps.len() {
                for slot in live.before(pc) {
                    assert!(
                        live.always_present(pc).contains(slot),
                        "{name} 的 {id}：{} 之前 {slot} 被算作活槽却不在场",
                        region.steps[pc].site
                    );
                }
                for slot in live.saved(pc) {
                    assert!(
                        live.always_present(pc + 1).contains(slot),
                        "{name} 的 {id}：{} 的帧状态槽 {slot} 在恢复点不在场",
                        region.steps[pc].site
                    );
                    // 除恢复点活槽之外多出来的，只能是闭包加进来的局部根。
                    if !live.before(pc + 1).contains(slot) {
                        assert!(
                            region.steps.iter().any(|step| matches!(
                                &step.op,
                                faux_exec::ir::Op::Local(dst, _)
                                    | faux_exec::ir::Op::ReadOnlyLocal(dst, _)
                                    if dst == slot
                            )),
                            "{name} 的 {id}：{} 的帧状态多出非局部根槽 {slot}",
                            region.steps[pc].site
                        );
                    }
                }
            }
        }
    }
}

/// 全仓库样例上的第二条硬约束：**帧状态只出现在能挂起的区域里，且只出现在挂起点上**。
/// 不挂起的区域不该有任何 `saved`；挂起区域的每个 `saved` 非空点都必须是 `Yield` 或可能挂起的
/// 调用、进入下层（否则会为不存在的挂起存帧状态）。
#[test]
fn saved_slots_only_appear_at_real_suspension_points() {
    for (name, text) in fixtures() {
        let program = program(&text);
        let suspending = faux_exec::live::suspending(&program);
        for (id, region) in &program.regions {
            let live = faux_exec::live::analyze(&program, region);
            let can_suspend = suspending.contains(id);
            assert_eq!(
                can_suspend,
                (0..region.steps.len()).any(|pc| live.suspends(pc)),
                "{name} 的 {id}：区域挂起标记必须与逐指令的恢复入口完全一致"
            );
            for pc in 0..region.steps.len() {
                if live.saved(pc).is_empty() {
                    continue;
                }
                assert!(
                    can_suspend,
                    "{name} 的 {id}：不挂起的区域在 {} 有帧状态",
                    region.steps[pc].site
                );
                assert!(
                    live.suspends(pc),
                    "{name} 的 {id}：{} 不是挂起点却有帧状态",
                    region.steps[pc].site
                );
                assert!(
                    matches!(
                        region.steps[pc].op,
                        faux_exec::ir::Op::Yield
                            | faux_exec::ir::Op::Call(..)
                            | faux_exec::ir::Op::Next(..)
                    ),
                    "{name} 的 {id}：{} 不是挂起操作却有帧状态",
                    region.steps[pc].site
                );
            }
        }
    }
}

/// 样例清单：仓库自带的执行形样例，加本文件里覆盖分支、回边与挂起点的几段。
///
/// `vm/loads/` 的负载用的是旧文本方言（`MulImm`、`Literal`、`Record` 等），`exec` 的解析器不认，
/// 所以这里只收 `exec/samples/`；负载上的核对由 `mid` 那边的构形测试负责。
fn fixtures() -> Vec<(String, String)> {
    const SAMPLES: &[(&str, &str)] = &[
        ("samples/add", include_str!("../../exec/samples/add.exec")),
        ("samples/array", include_str!("../../exec/samples/array.exec")),
        ("samples/default", include_str!("../../exec/samples/default.exec")),
        ("samples/fields", include_str!("../../exec/samples/fields.exec")),
        ("samples/map", include_str!("../../exec/samples/map.exec")),
        ("samples/query", include_str!("../../exec/samples/query.exec")),
        ("samples/reinsert", include_str!("../../exec/samples/reinsert.exec")),
        ("samples/whole", include_str!("../../exec/samples/whole.exec")),
    ];
    let mut all: Vec<(String, String)> = SAMPLES
        .iter()
        .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
        .collect();
    for (name, text) in [
        ("dead", DEAD),
        ("probe", PROBE),
        ("cursor", CURSOR),
        ("empty", EMPTY),
        ("call", CALL),
        ("recursive", RECURSIVE),
        ("ticket", TICKET),
        ("branch", BRANCH),
        ("loop", LOOP),
        ("nested", NESTED),
        ("one_branch", ONE_BRANCH),
        ("overwritten", OVERWRITTEN),
        ("advance_elem", ADVANCE_ELEM),
        ("int_repr", INT_REPR),
    ] {
        all.push((name.to_owned(), text.to_owned()));
    }
    all
}

/// 单分支建立的局部根：只有一条分支建 `Local p` 并取字段 `x`，另一分支从资源取字段 `x`。
/// 汇合处挂起时 `p` 不在所有路径上在场，不得塞进 `saved`，但 `Local p` 的步序必须记在 `pinned_locals`。
#[test]
fn one_branch_local_root_is_pinned_without_polluting_saved_slots() {
    let program = program(ONE_BRANCH);
    let region = &program.regions["main"];
    let live = faux_exec::live::analyze(&program, region);
    let yield_pc = region
        .steps
        .iter()
        .position(|step| step.site.to_string() == "join:0")
        .unwrap();
    let local_pc = region
        .steps
        .iter()
        .position(|step| step.site.to_string() == "left:0")
        .unwrap();
    assert_eq!(
        live.saved(yield_pc).iter().cloned().collect::<Vec<_>>(),
        ["x"],
        "仅在单分支初始化的局部根槽不能进入帧状态"
    );
    assert!(
        live.pinned_locals(yield_pc).contains(&local_pc),
        "单分支建立的局部仍必须被钉住不得提升"
    );
}

/// 被覆盖的局部根槽：`x` 派生自第一次 `Local p`（`init:1`），随后 `p` 被第二次 `Local p`（`init:3`）覆盖。
/// 挂起时 `p` 里已是第二个不相关的局部，不该放进 `saved`；`pinned_locals` 只钉住第一次 `Local`。
#[test]
fn overwritten_local_slot_pins_original_local_without_saving_new_root() {
    let program = program(OVERWRITTEN);
    let region = &program.regions["main"];
    let live = faux_exec::live::analyze(&program, region);
    let yield_pc = region
        .steps
        .iter()
        .position(|step| step.site.to_string() == "yield:0")
        .unwrap();
    let first_local = region
        .steps
        .iter()
        .position(|step| step.site.to_string() == "init:1")
        .unwrap();
    let second_local = region
        .steps
        .iter()
        .position(|step| step.site.to_string() == "init:4")
        .unwrap();
    assert_eq!(
        live.saved(yield_pc).iter().cloned().collect::<Vec<_>>(),
        ["x"]
    );
    assert!(live.pinned_locals(yield_pc).contains(&first_local));
    assert!(!live.pinned_locals(yield_pc).contains(&second_local));
}

/// 游标在挂起点之后已死、但 `AdvanceArray` 产出的元素位置仍活：闭包沿 `AdvanceArray -> OpenArray`
/// 找到局部数组根 `p`。
#[test]
fn live_element_from_advance_array_keeps_array_local_root() {
    let program = program(ADVANCE_ELEM);
    assert_eq!(saved(&program, "main", "pause:0"), ["item", "p"]);
}

/// `IntegerRepr` 派生的位置同样追溯到局部根。
#[test]
fn integer_repr_derived_position_keeps_its_local_root() {
    let program = program(INT_REPR);
    assert_eq!(saved(&program, "main", "yield:0"), ["p", "r"]);
}

const DEAD: &str = r#"{"session":"live.dead","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"n":{"Value":"i32"},"unused":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Local ["p","v"]
init:2 ! Field ["x","p","x"]
init:3 - Int ["unused",7]
yield:0 - Yield
yield:1 ! Read ["n","x"]
yield:2 - Return "n"
"#;

const PROBE: &str = r#"{"session":"live.probe","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"n":{"Value":"i32"},"zero":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Local ["p","v"]
init:2 - ProbePlace ["x","p",{"Field":"x"},"miss:0"]
init:3 - Jump "check:0"
check:0 - Yield
check:1 ! Read ["n","x"]
check:2 - Return "n"
miss:0 - Int ["zero",0]
miss:1 - Return "zero"
"#;

const CURSOR: &str = r#"{"session":"live.cursor","entry":"main","layouts":{"i32":"I32","bool":"Bool","Ints":{"Array":"i32"}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Ints"},"p":{"Inout":"Ints"},"c":{"ArrayCursor":["i32",false]},"item":{"ReadOnly":"i32"},"zero":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",[1,2,3]]
init:1 - Local ["p","v"]
init:2 ! OpenArray ["c","p",false]
loop:0 - Yield
loop:1 ! AdvanceArray ["c","item","end:0"]
loop:2 ! Back "loop:0"
end:0 - Int ["zero",0]
end:1 - Return "zero"
"#;

const EMPTY: &str = r#"{"session":"live.empty","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Local ["p","v"]
init:2 ! Field ["x","p","x"]
yield:0 - Yield
yield:1 - Int ["n",0]
yield:2 - Return "n"
"#;

const CALL: &str = r#"{"session":"live.call","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"alias":{"Inout":"i32"},"v2":{"Value":"i32"},"r":{"Value":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Local ["p","v"]
init:2 ! Field ["x","p","x"]
init:3 - Copy ["alias","x"]
call:0 ! Call ["r","pause",{}]
call:3 ! Read ["v2","alias"]
call:4 ! Add ["n","v2","r"]
call:5 - Return "n"
region pause {"signature":{"params":[],"result":"i32"},"slots":{"k":{"Value":"i32"}},"owner":null,"lower":null}
pause:0 - Yield
pause:1 - Int ["k",3]
pause:2 - Return "k"
"#;

const RECURSIVE: &str = r#"{"session":"live.recursive","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":"queued"}
main:0 - Int ["n",1]
main:1 ! Start ["queued",{}]
main:3 ! Schedule ["queued",{},"n"]
main:4 ! Call ["r","layer",{}]
main:7 ! Add ["r","n","r"]
main:8 - Return "r"
region queued {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Value":"i32"}},"owner":null,"lower":null}
queued:0 ! Call ["r","main",{}]
queued:3 - Return "r"
region layer {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"},"p":{"Inout":"i32"},"alias":{"Inout":"i32"},"r":{"Value":"i32"}},"owner":null,"lower":"body"}
layer:0 - Int ["n",7]
layer:1 - Local ["p","n"]
layer:2 - Copy ["alias","p"]
layer:3 ! Next ["r",{}]
layer:6 ! Read ["n","alias"]
layer:7 ! Add ["r","n","r"]
layer:8 - Return "r"
region body {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Value":"i32"}},"owner":null,"lower":null}
body:0 ! Call ["r","layer",{}]
body:3 ! Call ["r","bridge",{}]
body:6 - Return "r"
region bridge {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Value":"i32"}},"owner":null,"lower":null}
bridge:0 ! Call ["r","self",{}]
bridge:3 - Return "r"
region self {"signature":{"params":[],"result":"i32"},"slots":{"r":{"Value":"i32"}},"owner":null,"lower":null}
self:0 ! Call ["r","self",{}]
self:3 - Return "r"
"#;

const TICKET: &str = r#"{"session":"live.ticket","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"text":"Text","ticket":"SaveTicket"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"slot":{"Value":"text"},"t":{"Value":"ticket"},"r":{"Value":"unit"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["slot","a"]
init:1 ! Builtin ["t","IssueTicket",["slot"],false]
handoff:0 ! Call ["r","take",{"ticket":"t"}]
bridge:0 - Jump "tail:0"
tail:0 - Yield
tail:1 - Int ["n",0]
tail:2 - Return "n"
region take {"signature":{"params":[["ticket",{"Value":"ticket"}]],"result":"unit"},"slots":{"u":{"Value":"unit"}},"owner":null,"lower":null}
take:0 - Yield
take:1 - Const ["u",{}]
take:2 - Return "u"
"#;

/// 分支汇合：两条路径各建一个局部根和一个字段位置，汇合处都在场，闭包在两个来源上都追溯。
const BRANCH: &str = r#"{"session":"live.branch","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"flag":{"Value":"bool"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Int ["n",0]
init:2 - Less ["flag","n","n"]
init:3 - Branch ["flag","left:0","right:0"]
left:0 - Local ["p","v"]
left:1 ! Field ["x","p","x"]
left:2 - Jump "join:0"
right:0 - Local ["p","v"]
right:1 ! Field ["x","p","x"]
right:2 - Jump "join:0"
join:0 - Yield
join:1 ! Read ["n","x"]
join:2 - Return "n"
"#;

/// 回边：循环里的局部根每圈新建一次，帧状态里必须有当前圈的根和活着的衍生位置。
const LOOP: &str = r#"{"session":"live.loop","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"n":{"Value":"i32"},"one":{"Value":"i32"},"more":{"Value":"bool"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Int ["n",0]
init:2 - Int ["one",1]
loop:0 - Local ["p","v"]
loop:1 ! Field ["x","p","x"]
loop:2 - Yield
loop:3 ! Read ["n","x"]
loop:4 ! Add ["n","n","one"]
loop:5 - Less ["more","n","one"]
loop:6 - Branch ["more","again:0","end:0"]
again:0 ! Back "loop:0"
end:0 - Return "n"
"#;

/// 两层：外层在挂起点前建局部根，内层再建一个，内外两个根都要能追溯到。
const NESTED: &str = r#"{"session":"live.nested","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"outer":{"Inout":"Pair"},"ox":{"Inout":"i32"},"inner":{"Inout":"Pair"},"ix":{"Inout":"i32"},"n":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Local ["outer","v"]
init:2 ! Field ["ox","outer","x"]
init:3 - Local ["inner","v"]
init:4 ! Field ["ix","inner","x"]
init:5 - Yield
init:6 ! Read ["n","ox"]
init:7 ! Read ["sum","ix"]
init:8 ! Add ["sum","n","sum"]
init:9 - Return "sum"
"#;

const ONE_BRANCH: &str = r#"{"session":"live.one_branch","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{"shared":["Pair",{"x":3,"y":4}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"r":{"Inout":"Pair"},"x":{"Inout":"i32"},"flag":{"Value":"bool"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",{"x":1,"y":2}]
init:1 - Int ["n",0]
init:2 - Less ["flag","n","n"]
init:3 - Branch ["flag","left:0","right:0"]
left:0 - Local ["p","v"]
left:1 ! Field ["x","p","x"]
left:2 - Jump "join:0"
right:0 - Resource ["r","shared"]
right:1 ! Field ["x","r","x"]
right:2 - Jump "join:0"
join:0 - Yield
join:1 ! Read ["n","x"]
join:2 - Return "n"
"#;

const OVERWRITTEN: &str = r#"{"session":"live.overwritten","entry":"main","layouts":{"i32":"I32","bool":"Bool","Pair":{"Record":{"x":"i32","y":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v1":{"Value":"Pair"},"v2":{"Value":"Pair"},"p":{"Inout":"Pair"},"x":{"Inout":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v1",{"x":1,"y":2}]
init:1 - Local ["p","v1"]
init:2 ! Field ["x","p","x"]
init:3 - Const ["v2",{"x":9,"y":10}]
init:4 - Local ["p","v2"]
yield:0 - Yield
yield:1 ! Read ["n","x"]
yield:2 - Return "n"
"#;

const ADVANCE_ELEM: &str = r#"{"session":"live.advance_elem","entry":"main","layouts":{"i32":"I32","bool":"Bool","Ints":{"Array":"i32"}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Ints"},"p":{"Inout":"Ints"},"c":{"ArrayCursor":["i32",false]},"item":{"ReadOnly":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",[1,2,3]]
init:1 - Local ["p","v"]
init:2 ! OpenArray ["c","p",false]
init:3 ! AdvanceArray ["c","item","end:0"]
pause:0 - Yield
pause:1 ! Read ["n","item"]
pause:2 - Return "n"
end:0 - Int ["n",0]
end:1 - Return "n"
"#;

const INT_REPR: &str = r#"{"session":"live.int_repr","entry":"main","layouts":{"i32":"I32","bool":"Bool","wrap32":{"Number":{"Integer":{"bits":32,"signed":true,"overflow":"Wrap"}}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"wrap32"},"p":{"Inout":"wrap32"},"r":{"ReadOnly":"i32"},"n":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["v",7]
init:1 - Local ["p","v"]
init:2 - IntegerRepr ["r","p"]
yield:0 - Yield
yield:1 ! Read ["n","r"]
yield:2 - Return "n"
"#;
