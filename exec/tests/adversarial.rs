use faux_exec::{
    abi::{
        Binding, Domain, EntryKey, EntryKind, Fact, Meter, Names, Premise, SessionPlan, Version,
    },
    ir::Program,
    model::{Fault, Place, Root},
    reference::{ExecutionFault, FrameMeter, Operand, Session, Status},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn parse_program(layouts: Value, resources: Value, regions: &str) -> Program {
    let mut layouts = layouts.as_object().unwrap().clone();
    layouts.insert("i32".into(), json!("I32"));
    layouts.insert("bool".into(), json!("Bool"));
    let config = json!({
        "session": "adversarial",
        "entry": "main",
        "layouts": Value::Object(layouts),
        "resources": resources,
        "components": {},
        "installed": [],
        "before_resume": null,
        "budget": 64,
        "fuel": 64,
    });
    let program: Program = format!("{config}\n{regions}").parse().unwrap();
    program
}

fn program(layouts: Value, resources: Value, regions: &str) -> Program {
    let program = parse_program(layouts, resources, regions);
    program.check().unwrap();
    program
}

fn plain(regions: &str) -> Program {
    program(
        json!({"i32": "I32", "bool": "Bool", "unit": {"Record": {}}}),
        json!({}),
        regions,
    )
}

fn assert_done(program: &Program, expected: Value) {
    let (_, status) = program.run().unwrap();
    assert_eq!(status, Status::Done(expected));
}

fn assert_fault(program: &Program, kind: Fault, site: &str) {
    let mut state = program.start().unwrap();
    let mut trace = vec![];
    loop {
        let mut meter = FrameMeter {
            budget: program.config.budget,
            fuel: program.config.fuel,
        };
        match state
            .advance_metered(program, &mut trace, &mut meter, 0)
            .unwrap()
        {
            Ok(Status::Suspended) => continue,
            Err(fault) => {
                assert_eq!(fault.kind, kind);
                assert_eq!(fault.site.to_string(), site);
                assert!(trace.last().unwrap().starts_with("rollback "));
                return;
            }
            Ok(status) => panic!("预期故障 {kind:?}，实际为 {status:?}"),
        }
    }
}

fn root(name: &str) -> Place {
    Place {
        root: Root::Resource(name.into()),
        path: vec![],
    }
}

#[test]
fn loop_locals_keep_old_places_distinct_from_new_ones() {
    let program = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"seed":{"Inout":"i32"},"local":{"Inout":"i32"},"previous":{"Inout":"i32"},"current":{"Inout":"i32"},"zero":{"Value":"i32"},"one":{"Value":"i32"},"two":{"Value":"i32"},"count":{"Value":"i32"},"first":{"Value":"bool"},"more":{"Value":"bool"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["value",5]
init:1 - Int ["zero",0]
init:2 - Int ["one",1]
init:3 - Int ["two",2]
init:4 - Int ["count",0]
init:5 - Local ["seed","value"]
init:6 - Copy ["previous","seed"]
loop:0 - Local ["local","value"]
loop:1 - Copy ["current","local"]
loop:2 - Equal ["first","count","zero",false]
loop:3 - Branch ["first","save:0","check:0"]
save:0 - Copy ["previous","current"]
save:1 - Jump "advance:0"
check:0 ! GuardInout [["previous","current"],false]
check:2 ! Call ["out","accept",{"first":"previous","second":"current"}]
stale:0 ! Read ["out","previous"]
stale:1 - Return "out"
advance:0 ! Add ["count","count","one"]
advance:1 - Less ["more","count","two"]
advance:2 - Branch ["more","change:0","done:0"]
change:0 - Int ["value",6]
change:1 ! Back "loop:0"
done:0 - Int ["out",0]
done:1 - Return "out"
region accept {"signature":{"params":[["first",{"Inout":"i32"}],["second",{"Inout":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"}},"owner":null,"lower":null}
accept:0 - Int ["value",9]
accept:1 ! Write ["second","value"]
accept:2 - Return "value"
"#,
    );
    assert_done(&program, json!(5));
}

#[test]
fn whole_writes_invalidate_old_member_places() {
    let fixed = program(
        json!({
            "i32": "I32",
            "Fixed": {"FixedArray": ["i32", 2]},
        }),
        json!({"items": ["Fixed", [1, 2]]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"Fixed"},"replacement":{"Value":"Fixed"},"old":{"Inout":"i32"},"zero":{"Value":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["zero",0]
init:1 - Const ["replacement",[3,4]]
init:2 - Resource ["array","items"]
init:3 ! Index ["old","array","zero"]
init:4 ! Write ["array","replacement"]
stale:0 ! Read ["out","old"]
stale:1 - Return "out"
"#,
    );
    assert_fault(&fixed, Fault::InvalidLocation, "stale:0");

    let nested = program(
        json!({"i32": "I32", "Ints": {"Array": "i32"}, "Table": {"Map": "Ints"}}),
        json!({"table": ["Table", {"1": [1, 2]}]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"table":{"Inout":"Table"},"inner":{"Inout":"Ints"},"replacement":{"Value":"Ints"},"old":{"Inout":"i32"},"key":{"Value":"i32"},"zero":{"Value":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["key",1]
init:1 - Int ["zero",0]
init:2 - Const ["replacement",[8,9]]
init:3 - Resource ["table","table"]
init:4 ! Key ["inner","table","key"]
init:5 ! Index ["old","inner","zero"]
init:6 ! Put ["table","key","replacement"]
stale:0 ! Read ["out","old"]
stale:1 - Return "out"
"#,
    );
    assert_fault(&nested, Fault::InvalidLocation, "stale:0");
}

#[test]
fn field_writes_and_array_pushes_are_visible_to_whole_value_reads() {
    let record = program(
        json!({"i32": "I32", "Pair": {"Record": {"x": "i32", "y": "i32"}}}),
        json!({"pair": ["Pair", {"x": 1, "y": 2}]}),
        r#"
region main {"signature":{"params":[],"result":"Pair"},"slots":{"pair":{"Inout":"Pair"},"whole":{"Value":"Pair"},"x":{"Inout":"i32"},"value":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["pair","pair"]
init:1 ! Field ["x","pair","x"]
init:2 - Int ["value",9]
init:3 ! Write ["x","value"]
init:4 ! Read ["whole","pair"]
init:5 - Return "whole"
"#,
    );
    assert_done(&record, json!({"x": 9, "y": 2}));

    let array = program(
        json!({"i32": "I32", "Ints": {"Array": "i32"}, "unit": {"Record": {}}}),
        json!({"items": ["Ints", [1]]}),
        r#"
region main {"signature":{"params":[],"result":"Ints"},"slots":{"array":{"Inout":"Ints"},"whole":{"Value":"Ints"},"value":{"Value":"i32"},"unit":{"Value":"unit"}},"owner":null,"lower":null}
init:0 - Resource ["array","items"]
init:1 - Int ["value",2]
init:2 ! Builtin ["unit","ArrayPush",["array","value"],false]
init:3 ! Read ["whole","array"]
init:4 - Return "whole"
"#,
    );
    assert_done(&array, json!([1, 2]));
}

#[test]
fn taking_a_local_invalidates_its_whole_place() {
    let program = parse_program(
        json!({"i32": "I32", "bool": "Bool", "unit": {"Record": {}}}),
        json!({}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"local":{"Inout":"i32"},"alias":{"ReadOnly":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["value",7]
init:1 - Local ["local","value"]
init:2 - BorrowRead ["alias","local"]
init:3 ! TakeLocal ["out","local"]
stale:0 ! Read ["out","alias"]
stale:1 - Return "out"
"#,
    );
    assert!(
        program
            .check()
            .unwrap_err()
            .contains("读取未初始化的槽 alias")
    );
}

#[test]
fn cleared_and_recreated_array_members_are_disjoint_arguments() {
    let program = program(
        json!({"i32": "I32", "Ints": {"Array": "i32"}}),
        json!({"items": ["Ints", [1]]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"Ints"},"old":{"Inout":"i32"},"fresh":{"Inout":"i32"},"zero":{"Value":"i32"},"value":{"Value":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["array","items"]
init:1 - Int ["zero",0]
init:2 ! Index ["old","array","zero"]
init:3 ! Clear "array"
init:4 - Int ["value",7]
init:5 ! Insert ["array","zero","value"]
init:6 ! Index ["fresh","array","zero"]
init:7 ! Call ["out","accept",{"first":"old","second":"fresh"}]
init:10 - Return "out"
region accept {"signature":{"params":[["first",{"Inout":"i32"}],["second",{"Inout":"i32"}]],"result":"i32"},"slots":{"value":{"Value":"i32"}},"owner":null,"lower":null}
accept:0 - Int ["value",11]
accept:1 ! Write ["second","value"]
accept:2 - Return "value"
"#,
    );
    assert_done(&program, json!(11));
}

#[test]
fn switching_a_sum_branch_twice_invalidates_the_first_branch_place() {
    let program = program(
        json!({
            "i32": "I32",
            "Choice": {"Sum": {"left": "i32", "right": "i32"}},
            "Box": {"Record": {"choice": "Choice"}},
        }),
        json!({"box": ["Box", {"choice": {"left": 1}}]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"box":{"Inout":"Box"},"choice":{"Inout":"Choice"},"old":{"Inout":"i32"},"replacement":{"Value":"Box"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["box","box"]
init:1 ! Field ["choice","box","choice"]
init:2 ! Case ["old","choice","left"]
init:3 - Const ["replacement",{"choice":{"right":2}}]
init:4 ! Write ["box","replacement"]
init:5 - Const ["replacement",{"choice":{"left":3}}]
init:6 ! Write ["box","replacement"]
stale:0 ! Read ["out","old"]
stale:1 - Return "out"
"#,
    );
    assert_fault(&program, Fault::InvalidLocation, "stale:0");
}

#[test]
fn a_snapshot_between_a_write_and_schedule_captures_the_written_world() {
    let program = program(
        json!({
            "i32": "I32",
            "text": "Text",
            "unit": {"Record": {}},
            "Ticket": "SaveTicket",
            "Snapshot": "Snapshot",
            "State": {"Record": {"score": "i32"}},
        }),
        json!({
            "state": ["State", {"score": 0}],
            "slot": ["text", "slot"],
        }),
        r#"
region main {"signature":{"params":[],"result":"unit"},"slots":{"state":{"Inout":"State"},"score":{"Inout":"i32"},"snapshot":{"Value":"Snapshot"},"ticket":{"Value":"Ticket"},"slot_place":{"Inout":"text"},"slot":{"Value":"text"},"value":{"Value":"i32"},"delay":{"Value":"i32"},"unit":{"Value":"unit"}},"owner":null,"lower":null}
init:0 - Resource ["state","state"]
init:1 ! Field ["score","state","score"]
init:2 - Int ["value",10]
init:3 ! Write ["score","value"]
init:4 ! Snapshot "snapshot"
init:5 - Int ["delay",2]
init:6 ! Schedule ["later",{},"delay"]
init:7 - Int ["value",99]
init:8 ! Write ["score","value"]
init:9 - Resource ["slot_place","slot"]
init:10 ! Read ["slot","slot_place"]
init:11 ! Builtin ["ticket","IssueTicket",["slot"],false]
init:12 ! Builtin ["unit","WriteSave",["ticket","slot","snapshot"],false]
init:13 - Return "unit"
region later {"signature":{"params":[],"result":"unit"},"slots":{"unit":{"Value":"unit"}},"owner":null,"lower":null}
later:0 - Const ["unit",{}]
later:1 - Return "unit"
"#,
    );
    let mut session = Session::new(&program).unwrap();
    session
        .root(
            "main",
            0,
            false,
            FrameMeter {
                budget: 64,
                fuel: 64,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        session.world.read(&root("state")).unwrap()["score"],
        json!(99)
    );
    assert_eq!(session.timers().len(), 1);
    let save = &session.saves[0];
    let snapshot = save.snapshot.as_ref().unwrap();
    assert_eq!(snapshot.world.resources["state"]["score"], json!(10));
    assert!(snapshot.timers.is_empty());
}

#[test]
fn fill_cell_stays_ordered_around_an_unregistered_unit_call() {
    let program = program(
        json!({
            "u32": {"Number": {"Integer": {"bits": 32, "signed": false, "overflow": "Check"}}},
            "f64": {"Number": "F64"},
            "text": "Text",
            "unit": {"Record": {}},
            "Color": {"Record": {"0": "f64", "1": "f64", "2": "f64"}},
        }),
        json!({}),
        r#"
region main {"signature":{"params":[],"result":"unit"},"slots":{"layer":{"Value":"text"},"index":{"Value":"u32"},"half":{"Value":"f64"},"color":{"Value":"Color"},"unit":{"Value":"unit"}},"owner":null,"lower":null}
init:0 - Const ["layer","grid"]
init:1 - Const ["index",0]
init:2 - Const ["half",0]
init:3 - PackRecord ["color",{"0":"half","1":"half","2":"half"}]
init:4 ! Builtin ["unit","FillCell",["layer","index","color"],false]
init:5 ! ExternCall ["unit","host.ui::missing",[],false]
init:6 ! Builtin ["unit","FillCell",["layer","index","color"],false]
init:7 - Return "unit"
"#,
    );
    let mut session = Session::new(&program).unwrap();
    session
        .root("main", 0, true, FrameMeter { budget: 0, fuel: 0 })
        .unwrap()
        .unwrap();
    let calls = session
        .overlay
        .iter()
        .map(|entry| entry["call"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 3);
    assert!(calls[0].ends_with("render.fill_cell"));
    assert_eq!(calls[1], "host.ui::missing");
    assert!(calls[2].ends_with("render.fill_cell"));
    assert_eq!(session.host_requests.len(), 1);
    assert_eq!(session.host_requests[0].call, "host.ui::missing");
}

#[test]
fn forced_charges_in_unowned_frames_exhaust_fuel_at_their_own_sites() {
    let guard = program(
        json!({"i32": "I32"}),
        json!({"left": ["i32", 1], "right": ["i32", 2]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"left":{"Inout":"i32"},"right":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["left","left"]
init:1 - Resource ["right","right"]
guard:0 ! GuardInout [["left","right"],true]
init:3 - Int ["out",0]
init:4 - Return "out"
"#,
    );
    let next = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
next:0 ! ChargeNext
next:3 - Int ["out",0]
next:4 - Return "out"
"#,
    );
    for (program, site) in [(&guard, "guard:1"), (&next, "next:1")] {
        let mut state = program.start().unwrap();
        let mut meter = FrameMeter { budget: 4, fuel: 0 };
        let fault = state
            .advance_metered(program, &mut vec![], &mut meter, 0)
            .unwrap()
            .unwrap_err();
        assert_eq!(fault.kind, Fault::FuelExhausted);
        assert_eq!(fault.site.to_string(), site);
        assert_eq!((meter.budget, meter.fuel), (4, 0));
    }
}

fn induction_loop(overflow: &str, initial: u8, expected: i32) -> Program {
    let layouts = json!({
        "i32": "I32",
        "bool": "Bool",
        "narrow": {"Number": {"Integer": {"bits": 8, "signed": false, "overflow": overflow}}},
    });
    let regions = format!(
        r#"
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"index":{{"Value":"narrow"}},"count":{{"Value":"i32"}},"one":{{"Value":"i32"}},"step_one":{{"Value":"narrow"}},"two":{{"Value":"i32"}},"more":{{"Value":"bool"}},"out":{{"Value":"i32"}}}},"owner":null,"lower":null}}
init:0 - Const ["index",{initial}]
init:1 - Int ["count",0]
init:2 - Int ["one",1]
init:3 - Int ["two",2]
init:4 - Const ["step_one",1]
loop:0 ! Numeric ["index","Add","index","step_one"]
loop:1 ! Add ["count","count","one"]
loop:2 - Less ["more","count","two"]
loop:3 - Branch ["more","again:0","done:0"]
again:0 ! Back "loop:0"
done:0 ! Convert ["out","index"]
done:1 - Return "out"
"#
    );
    let program = program(layouts, json!({}), &regions);
    assert_done(&program, json!(expected));
    program
}

#[test]
fn wrapping_and_saturating_induction_variables_keep_their_modes() {
    induction_loop("Wrap", 254, 0);
    induction_loop("Saturate", 254, 255);
}

#[test]
fn an_overflowing_trip_span_fails_on_the_first_iteration() {
    let program = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"start":{"Value":"i32"},"limit":{"Value":"i32"},"span":{"Value":"i32"},"more":{"Value":"bool"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["start",-2147483648]
init:1 - Int ["limit",2147483647]
head:0 - Less ["more","start","limit"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Arithmetic32 ["span","Sub","limit","start"]
body:1 ! Back "head:0"
done:0 - Int ["out",0]
done:1 - Return "out"
"#,
    );
    assert_fault(&program, Fault::Overflow, "body:0");
}

#[test]
fn loop_charges_follow_each_path_and_stop_one_short() {
    let regions = r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"zero":{"Value":"i32"},"one":{"Value":"i32"},"two":{"Value":"i32"},"count":{"Value":"i32"},"more":{"Value":"bool"},"extra":{"Value":"bool"}},"owner":null,"lower":null}
init:0 - Int ["zero",0]
init:1 - Int ["one",1]
init:2 - Int ["two",2]
init:3 - Int ["count",2]
head:0 - Less ["more","zero","count"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Charge {"node":"body","ordinal":0}
body:1 - Equal ["extra","count","one",false]
body:2 - Branch ["extra","extra:0","skip:0"]
extra:0 ! Charge {"node":"extra","ordinal":0}
skip:0 ! Arithmetic32 ["count","Sub","count","one"]
skip:1 ! Back "head:0"
done:0 - Return "count"
"#;
    let mut exact = plain(regions);
    exact.config.budget = 5;
    exact.config.fuel = 3;
    assert_done(&exact, json!(0));

    let mut short = exact.clone();
    short.config.budget = 4;
    assert_fault(&short, Fault::Abandoned, "skip:1");
}

#[test]
fn format_observes_the_balance_between_two_charges() {
    let mut exact = program(
        json!({"i32": "I32", "fix": {"Number": "Fix"}, "text": "Text"}),
        json!({}),
        r#"
region main {"signature":{"params":[],"result":"text"},"slots":{"value":{"Value":"fix"},"digits":{"Value":"i32"},"text":{"Value":"text"}},"owner":null,"lower":null}
init:0 - Const ["value",4294967296]
init:1 - Int ["digits",1]
first:0 ! Charge {"node":"first","ordinal":0}
format:0 ! Builtin ["text","Format",["value","digits"],false]
second:0 ! Charge {"node":"second","ordinal":0}
init:2 - Return "text"
"#,
    );
    exact.config.budget = 2;
    exact.config.fuel = 2;
    assert_done(&exact, json!("1.0"));

    let mut state = exact.start().unwrap();
    let mut meter = FrameMeter { budget: 2, fuel: 2 };
    assert_eq!(
        state
            .advance_metered(&exact, &mut vec![], &mut meter, 0)
            .unwrap(),
        Ok(Status::Done(json!("1.0")))
    );
    assert_eq!((meter.budget, meter.fuel), (0, 0));

    let mut short = exact.clone();
    short.config.budget = 1;
    assert_fault(&short, Fault::Abandoned, "format:0");
}

#[test]
fn layer_expansion_keeps_outer_locals_and_the_original_window() {
    let outer_local = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"local":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["value",5]
init:1 - Local ["local","value"]
init:2 ! Call ["out","outer",{"value":"local"}]
init:5 - Return "out"
region outer {"signature":{"params":[["value",{"Inout":"i32"}]],"result":"i32"},"slots":{"inner":{"Value":"i32"},"outer":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":"body"}
outer:0 ! Next ["inner",{}]
outer:3 ! Read ["outer","value"]
outer:4 ! Add ["sum","inner","outer"]
outer:5 - Return "sum"
region body {"signature":{"params":[["value",{"Inout":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
body:0 ! Read ["out","value"]
body:1 - Return "out"
"#,
    );
    assert_done(&outer_local, json!(10));

    let original_window = program(
        json!({"i32": "I32"}),
        json!({"left": ["i32", 1], "right": ["i32", 2], "spare": ["i32", 3]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"left":{"Inout":"i32"},"right":{"Inout":"i32"},"spare":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["left","left"]
init:1 - Resource ["right","right"]
init:2 - Resource ["spare","spare"]
init:3 ! Call ["out","outer",{"left":"left","right":"right","spare":"spare"}]
init:7 - Return "out"
region outer {"signature":{"params":[["left",{"Inout":"i32"}],["right",{"Inout":"i32"}],["spare",{"Inout":"i32"}]],"result":"i32"},"slots":{"replacement_value":{"Value":"i32"},"replacement":{"Inout":"i32"},"first":{"Value":"i32"},"second":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":"body"}
outer:0 - Int ["replacement_value",3]
outer:1 - Local ["replacement","replacement_value"]
outer:2 ! Next ["first",{"left":"replacement"}]
outer:5 ! Next ["second",{}]
outer:8 ! Add ["sum","first","second"]
outer:9 - Return "sum"
region body {"signature":{"params":[["left",{"Inout":"i32"}],["right",{"Inout":"i32"}],["spare",{"Inout":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
body:0 ! Read ["out","left"]
body:1 - Return "out"
"#,
    );
    assert_done(&original_window, json!(4));
}

#[test]
fn suspended_frames_keep_live_roots_cursors_and_layer_windows() {
    let derived_local = program(
        json!({"i32": "I32", "Pair": {"Record": {"x": "i32", "y": "i32"}}}),
        json!({}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"Pair"},"local":{"Inout":"Pair"},"x":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["value",{"x":4,"y":5}]
init:1 - Local ["local","value"]
init:2 ! Field ["x","local","x"]
pause:0 - Yield
pause:1 ! Read ["out","x"]
pause:2 - Return "out"
"#,
    );
    let mut state = derived_local.start().unwrap();
    assert_eq!(
        state.advance(&derived_local, &mut vec![]).unwrap(),
        Status::Suspended
    );
    let segment = state.task.segments.last().unwrap();
    assert!(segment.slots.contains_key("local"));
    assert!(segment.slots.contains_key("x"));
    assert_eq!(
        state.advance(&derived_local, &mut vec![]).unwrap(),
        Status::Done(json!(4))
    );

    let array_cursor = program(
        json!({"i32": "I32", "Ints": {"Array": "i32"}}),
        json!({}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"Ints"},"local":{"Inout":"Ints"},"cursor":{"ArrayCursor":["i32",false]},"item":{"ReadOnly":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Const ["value",[4,5]]
init:1 - Local ["local","value"]
init:2 ! OpenArray ["cursor","local",false]
pause:0 - Yield
pause:1 ! AdvanceArray ["cursor","item","done:0"]
pause:2 ! Read ["out","item"]
pause:3 - Return "out"
done:0 - Int ["out",0]
done:1 - Return "out"
"#,
    );
    let mut state = array_cursor.start().unwrap();
    assert_eq!(
        state.advance(&array_cursor, &mut vec![]).unwrap(),
        Status::Suspended
    );
    let segment = state.task.segments.last().unwrap();
    assert!(segment.slots.contains_key("local"));
    assert!(matches!(
        segment.slots["cursor"],
        Operand::ArrayCursor { index: 0, .. }
    ));
    assert_eq!(
        state.advance(&array_cursor, &mut vec![]).unwrap(),
        Status::Done(json!(4))
    );

    let layer_window = program(
        json!({"i32": "I32"}),
        json!({"value": ["i32", 6]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["value","value"]
init:1 ! Call ["out","outer",{"value":"value"}]
init:4 - Return "out"
region outer {"signature":{"params":[["value",{"Inout":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":"body"}
pause:0 - Yield
pause:1 ! Next ["out",{}]
pause:4 - Return "out"
region body {"signature":{"params":[["value",{"Inout":"i32"}]],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
body:0 ! Read ["out","value"]
body:1 - Return "out"
"#,
    );
    let mut state = layer_window.start().unwrap();
    assert_eq!(
        state.advance(&layer_window, &mut vec![]).unwrap(),
        Status::Suspended
    );
    let segment = state.task.segments.last().unwrap();
    assert!(segment.window.contains_key("value"));
    assert_eq!(
        state.advance(&layer_window, &mut vec![]).unwrap(),
        Status::Done(json!(6))
    );
}

#[test]
fn a_scalar_write_is_visible_when_the_containing_array_is_read_again() {
    let program = program(
        json!({
            "i32": "I32",
            "Ints": {"Array": "i32"},
            "Cell": {"Record": {"value": "i32", "items": "Ints"}},
            "Row": {"FixedArray": ["Cell", 1]},
            "unit": {"Record": {}},
        }),
        json!({
            "row": ["Row", [{"value": 1, "items": [2, 3]}]],
            "observed": ["Ints", [0]],
        }),
        r#"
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
"#,
    );
    let mut session = Session::new(&program).unwrap();
    session
        .root(
            "main",
            0,
            false,
            FrameMeter {
                budget: 64,
                fuel: 64,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        session.world.read(&root("row")).unwrap(),
        json!([{"value": 9, "items": [2, 3]}])
    );
    assert_eq!(
        session.world.read(&root("observed")).unwrap(),
        json!([2, 3])
    );
}

#[test]
fn extended_records_and_wider_sum_branches_keep_their_values() {
    let record = program(
        json!({"i32": "I32", "Extended": {"Record": {"a_extension": "i32", "z_value": "i32"}}}),
        json!({"record": ["Extended", {"a_extension": 100, "z_value": 7}]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"record":{"Inout":"Extended"},"value":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["record","record"]
init:1 ! Field ["value","record","z_value"]
init:2 ! Read ["out","value"]
init:3 - Return "out"
"#,
    );
    assert_done(&record, json!(7));

    let sum = program(
        json!({
            "i32": "I32",
            "i64": "I64",
            "Choice": {"Sum": {"narrow": "i32", "wide": "i64"}},
        }),
        json!({"choice": ["Choice", {"wide": 4294967296i64}]}),
        r#"
region main {"signature":{"params":[],"result":"i64"},"slots":{"choice":{"Inout":"Choice"},"wide":{"Inout":"i64"},"out":{"Value":"i64"}},"owner":null,"lower":null}
init:0 - Resource ["choice","choice"]
init:1 ! Case ["wide","choice","wide"]
init:2 ! Read ["out","wide"]
init:3 - Return "out"
"#,
    );
    assert_done(&sum, json!(4294967296i64));
}

#[test]
fn version_premises_reject_extended_records_and_wider_sum_branches() {
    let layouts = json!({
        "i32": "I32",
        "i64": "I64",
        "Extended": {"Record": {"z_value": "i32"}},
        "Choice": {"Sum": {"narrow": "i32"}},
    });
    let whole = |name: &str| serde_json::to_string(&layouts[name]).unwrap();
    let entry = EntryKey {
        region: "main".into(),
        instance: vec![],
        domain: Domain::Sim,
        meter: Meter::Base,
        kind: EntryKind::Root,
    };
    let version = Version {
        symbol: "optimized".into(),
        entry: entry.clone(),
        requires: vec![
            Premise::with_causes(
                Fact::Whole("Extended".into()),
                whole("Extended"),
                vec![Fact::Layout("Extended".into())],
            ),
            Premise::with_causes(
                Fact::Whole("Choice".into()),
                whole("Choice"),
                vec![Fact::Variants("Choice".into())],
            ),
        ],
        direct_edges: vec![],
    };
    let plan = SessionPlan {
        session: "adversarial".into(),
        entries: vec![(entry, Binding::Signed("optimized".into()))],
    };
    let versions = Names::from([("optimized".into(), version)]);
    let facts = BTreeMap::from([
        (Fact::Whole("Extended".into()), whole("Extended")),
        (Fact::Whole("Choice".into()), whole("Choice")),
    ]);
    assert!(plan.check(&facts, &versions).is_ok());

    let mut extended = layouts.clone();
    extended["Extended"]["Record"]["a_extension"] = json!("i32");
    let mut widened = layouts.clone();
    widened["Choice"]["Sum"]["wide"] = json!("i64");
    for changed in [extended, widened] {
        let changed_facts = BTreeMap::from([
            (
                Fact::Whole("Extended".into()),
                serde_json::to_string(&changed["Extended"]).unwrap(),
            ),
            (
                Fact::Whole("Choice".into()),
                serde_json::to_string(&changed["Choice"]).unwrap(),
            ),
        ]);
        assert!(plan.check(&changed_facts, &versions).is_err());
    }
}

#[test]
fn fault_order_and_rollback_match_the_original_cases() {
    let zero_loop = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"zero":{"Value":"i32"},"more":{"Value":"bool"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["zero",0]
head:0 - Less ["more","zero","zero"]
head:1 - Branch ["more","body:0","done:0"]
body:0 ! Charge {"node":"body","ordinal":0}
body:1 ! Back "head:0"
done:0 - Int ["out",42]
done:1 - Return "out"
"#,
    );
    assert_done(&zero_loop, json!(42));

    let bounds_first = program(
        json!({"i32": "I32", "Ints": {"Array": "i32"}}),
        json!({"items": ["Ints", [1]]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"items":{"Inout":"Ints"},"index":{"Value":"i32"},"one":{"Value":"i32"},"zero":{"Value":"i32"},"value":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["items","items"]
init:1 - Int ["index",1]
init:2 ! Index ["value","items","index"]
init:3 - Int ["one",1]
init:4 - Int ["zero",0]
init:5 ! Arithmetic32 ["out","Div","one","zero"]
init:6 - Return "out"
"#,
    );
    assert_fault(&bounds_first, Fault::OutOfBounds, "init:2");

    let write_then_fault = program(
        json!({"i32": "I32"}),
        json!({"out": ["i32", 0]}),
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Inout":"i32"},"one":{"Value":"i32"},"max":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Resource ["out","out"]
init:1 - Int ["one",1]
init:2 ! Write ["out","one"]
init:3 - Int ["max",2147483647]
init:4 ! Add ["result","max","one"]
init:5 - Return "result"
"#,
    );
    let mut session = Session::new(&write_then_fault).unwrap();
    let fault = session
        .root(
            "main",
            0,
            false,
            FrameMeter {
                budget: 64,
                fuel: 64,
            },
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(fault.kind, Fault::Overflow);
    assert_eq!(session.world.read(&root("out")).unwrap(), json!(0));

    let extern_first = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"one":{"Value":"i32"},"max":{"Value":"i32"},"external":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["one",1]
init:1 - Int ["max",2147483647]
init:2 ! ExternCall ["external","host.missing",[],false]
init:3 ! Add ["result","max","one"]
init:4 - Return "result"
"#,
    );
    assert_fault(&extern_first, Fault::HostError, "init:2");

    let across_yield = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"one":{"Value":"i32"},"max":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["one",1]
init:1 - Int ["max",2147483647]
pause:0 - Yield
pause:1 ! Add ["result","max","one"]
pause:2 - Return "result"
"#,
    );
    let mut state = across_yield.start().unwrap();
    assert_eq!(
        state.advance(&across_yield, &mut vec![]).unwrap(),
        Status::Suspended
    );
    assert_fault(&across_yield, Fault::Overflow, "pause:1");
}

#[test]
fn exact_and_short_balances_and_call_local_take_have_fixed_outcomes() {
    let regions = r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
charge:0 ! Charge {"node":"charge","ordinal":0}
main:1 ! Call ["out","take",{}]
main:4 - Return "out"
region take {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"local":{"Inout":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
take:0 - Int ["value",8]
take:1 - Local ["local","value"]
take:2 ! TakeLocal ["out","local"]
take:3 - Return "out"
"#;
    let mut exact = plain(regions);
    exact.config.budget = 2;
    exact.config.fuel = 2;
    assert_done(&exact, json!(8));

    let mut short = exact.clone();
    short.config.budget = 1;
    assert_fault(&short, Fault::Abandoned, "main:2");
}

#[test]
fn canonical_suspended_tasks_serialize_before_finishing() {
    let program = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"value":{"Value":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["value",12]
pause:0 - Yield
pause:1 - Return "value"
"#,
    );
    let mut state = program.start().unwrap();
    assert_eq!(
        state.advance(&program, &mut vec![]).unwrap(),
        Status::Suspended
    );
    let saved = state.task.clone();
    let bytes = serde_json::to_vec(&saved).unwrap();
    let restored: faux_exec::reference::Task = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored, saved);
    state.task = restored;
    assert_eq!(
        state.advance(&program, &mut vec![]).unwrap(),
        Status::Done(json!(12))
    );
}

#[test]
fn ledger_boundaries_report_the_failing_site() {
    let program = plain(
        r#"
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}},"owner":null,"lower":null}
charge:0 ! Charge {"node":"charge","ordinal":0}
main:1 - Int ["out",1]
main:2 - Return "out"
"#,
    );
    for (meter, kind) in [
        (FrameMeter { budget: 1, fuel: 1 }, None),
        (FrameMeter { budget: 0, fuel: 1 }, Some(Fault::Abandoned)),
        (
            FrameMeter { budget: 1, fuel: 0 },
            Some(Fault::FuelExhausted),
        ),
    ] {
        let mut state = program.start().unwrap();
        let mut trace = vec![];
        let mut meter = meter;
        let result = state
            .advance_metered(&program, &mut trace, &mut meter, 0)
            .unwrap();
        match kind {
            None => assert_eq!(result, Ok(Status::Done(json!(1)))),
            Some(kind) => {
                let fault: ExecutionFault = result.unwrap_err();
                assert_eq!(fault.kind, kind);
                assert_eq!(fault.site.to_string(), "charge:0");
            }
        }
    }
}
