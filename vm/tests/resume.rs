use faux_exec::{
    ir::Program,
    reference::{FrameMeter, Session as Reference},
    resume::Saved,
};
use faux_vm::{Simulation, compile, compile_text};
use serde_json::Value;

fn meter() -> FrameMeter {
    FrameMeter { budget: 8, fuel: 4 }
}

fn save_reference(session: &mut Reference, program: &Program) -> Vec<Vec<u8>> {
    session
        .save_suspended(|task| Saved::capture(task, program)?.encode())
        .unwrap()
}

fn restore_reference(session: &mut Reference, program: &Program, saved: &[Vec<u8>]) {
    let tasks = saved
        .iter()
        .map(|bytes| Saved::decode(bytes).unwrap().restore(program).unwrap())
        .collect();
    session.restore_suspended(tasks).unwrap();
}

fn finish_reference(session: &mut Reference) {
    for _ in 0..8 {
        if session.task_count() == 0 {
            return;
        }
        session.step(&[], vec![], meter()).unwrap().unwrap();
    }
    panic!("参考执行器未在预期帧数内结束");
}

fn finish_vm(simulation: &mut Simulation<'_>) {
    for _ in 0..8 {
        if simulation.task_count() == 0 {
            return;
        }
        simulation.step::<true>(&[], vec![], meter()).unwrap().unwrap();
    }
    panic!("快速 VM 未在预期帧数内结束");
}

fn assert_same_reference(left: &Reference, right: &Reference) {
    assert_eq!(left.task_count(), right.task_count());
    assert_eq!(left.world.resource_snapshot(), right.world.resource_snapshot());
    assert_eq!(left.events, right.events);
    assert_eq!(left.output, right.output);
}

fn assert_same_vm_reference(simulation: &Simulation<'_>, reference: &Reference) {
    assert_eq!(simulation.task_count(), reference.task_count());
    assert_eq!(simulation.resources(), reference.world.resource_snapshot());
    assert_eq!(simulation.events(), reference.events);
    assert_eq!(simulation.output, reference.output);
}

#[test]
fn canonical_continuations_resume_in_both_directions() {
    let source = include_str!("../../exec/samples/default.exec");
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();
    let mut baseline_vm = code.simulation();
    baseline_vm.root::<true>("main", meter()).unwrap().unwrap();
    finish_vm(&mut baseline_vm);
    let mut baseline_reference = Reference::new(&program).unwrap();
    baseline_reference
        .root("main", 0, false, meter())
        .unwrap()
        .unwrap();
    finish_reference(&mut baseline_reference);
    assert_same_vm_reference(&baseline_vm, &baseline_reference);

    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    let vm_saved = vm.save_suspended().unwrap();
    assert_eq!(vm_saved.len(), 1);
    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    save_reference(&mut reference, &program);
    restore_reference(&mut reference, &program, &vm_saved);
    finish_reference(&mut reference);
    assert_same_reference(&reference, &baseline_reference);

    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let reference_saved = save_reference(&mut reference, &program);
    assert_eq!(reference_saved.len(), 1);
    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    vm.save_suspended().unwrap();
    vm.restore_suspended(reference_saved).unwrap();
    finish_vm(&mut vm);
    assert_same_vm_reference(&vm, &baseline_reference);
}

#[test]
fn resource_positions_resume_in_both_directions() {
    let config = include_str!("../../exec/samples/default.exec")
        .lines()
        .next()
        .unwrap()
        .replace(
            "\"layouts\":{\"i32\":\"I32\",\"bool\":\"Bool\"}",
            "\"layouts\":{\"i32\":\"I32\",\"bool\":\"Bool\",\"Pair\":{\"Record\":{\"x\":\"i32\",\"y\":\"i32\"}},\"Ints\":{\"Array\":\"i32\"}}",
        );
    let source = format!(r#"{config}
region main {{"signature":{{"params":[],"result":"i32"}},"slots":{{"out":{{"Inout":"i32"}},"n":{{"Value":"i32"}},"m":{{"Value":"i32"}},"one":{{"Value":"i32"}},"v":{{"Value":"Pair"}},"p":{{"Inout":"Pair"}},"x":{{"Inout":"i32"}},"arr":{{"Value":"Ints"}},"pa":{{"Inout":"Ints"}},"idx":{{"Value":"i32"}},"elem":{{"Inout":"i32"}}}},"owner":null,"lower":null}}
main:0 - Resource ["out","count"]
main:1 ! Read ["n","out"]
main:2 - Int ["one",7]
main:3 ! Add ["n","n","one"]
main:4 - Const ["v",{{"x":9,"y":10}}]
main:5 - Local ["p","v"]
main:6 ! Field ["x","p","x"]
main:7 - Const ["arr",[1,2,3]]
main:8 - Local ["pa","arr"]
main:9 - Int ["idx",0]
main:10 ! Index ["elem","pa","idx"]
main:11 - Yield
main:12 ! Read ["n","x"]
main:13 ! Read ["m","elem"]
main:14 ! Add ["n","n","m"]
main:15 ! Add ["n","n","one"]
main:16 ! Write ["out","n"]
main:17 - Return "n"
"#);
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();

    let mut baseline_vm = code.simulation();
    baseline_vm.root::<true>("main", meter()).unwrap().unwrap();
    finish_vm(&mut baseline_vm);
    let mut baseline_reference = Reference::new(&program).unwrap();
    baseline_reference
        .root("main", 0, false, meter())
        .unwrap()
        .unwrap();
    finish_reference(&mut baseline_reference);
    assert_same_vm_reference(&baseline_vm, &baseline_reference);
    assert_eq!(baseline_reference.world.resource_snapshot()["count"], 17);

    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    let vm_saved = vm.save_suspended().unwrap();
    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    save_reference(&mut reference, &program);
    restore_reference(&mut reference, &program, &vm_saved);
    finish_reference(&mut reference);
    assert_same_reference(&reference, &baseline_reference);

    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let reference_saved = save_reference(&mut reference, &program);
    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    vm.save_suspended().unwrap();
    vm.restore_suspended(reference_saved).unwrap();
    finish_vm(&mut vm);
    assert_same_vm_reference(&vm, &baseline_reference);
}

#[test]
fn component_positions_and_cursors_resume_in_both_directions() {
    let source = r#"{"session":"component-resume","entry":"main","layouts":{"i32":"I32","bool":"Bool","Motion":{"Record":{"pos":"i32","speed":"i32"}}},"resources":{"total":["i32",0],"unused":["i32",0]},"components":{"Motion":"Motion"},"installed":[[7,"Motion",{"pos":4,"speed":5}]],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Inout":"i32"},"cursor":{"Cursor":"Motion"},"row":{"Inout":"Motion"},"dead":{"Inout":"Motion"},"pos":{"Inout":"i32"},"value":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["out","total"]
main:1 - Int ["value",0]
main:2 - Open ["cursor","Motion"]
main:3 - Row ["row","cursor","main:14"]
main:4 ! Field ["pos","row","pos"]
main:5 ! Read ["value","pos"]
main:6 - Int ["one",1]
main:7 ! Add ["value","value","one"]
main:8 ! Write ["pos","value"]
main:9 - Yield
main:10 - Int ["value",0]
main:11 - Row ["dead","cursor","main:14"]
main:12 ! Read ["value","pos"]
main:13 ! Write ["out","value"]
main:14 - Return "value"
"#;
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();

    let mut baseline_vm = code.simulation();
    baseline_vm.root::<true>("main", meter()).unwrap().unwrap();
    finish_vm(&mut baseline_vm);
    let mut baseline_reference = Reference::new(&program).unwrap();
    baseline_reference
        .root("main", 0, false, meter())
        .unwrap()
        .unwrap();
    finish_reference(&mut baseline_reference);
    assert_same_vm_reference(&baseline_vm, &baseline_reference);
    assert_eq!(baseline_reference.world.resource_snapshot()["total"], 0);
    assert_eq!(baseline_reference.world.entity_snapshot()[&7]["Motion"]["pos"], 5);

    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    let vm_saved = vm.save_suspended().unwrap();
    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    save_reference(&mut reference, &program);
    restore_reference(&mut reference, &program, &vm_saved);
    finish_reference(&mut reference);
    assert_same_reference(&reference, &baseline_reference);

    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let reference_saved = save_reference(&mut reference, &program);
    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    vm.save_suspended().unwrap();
    vm.restore_suspended(reference_saved).unwrap();
    finish_vm(&mut vm);
    assert_same_vm_reference(&vm, &baseline_reference);
}

#[test]
fn array_mutations_before_yield_preserve_resume_witnesses() {
    let source = r#"{"session":"array-resume","entry":"main","layouts":{"i32":"I32","bool":"Bool","Ints":{"Array":"i32"}},"resources":{"total":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Inout":"i32"},"items":{"Value":"Ints"},"array":{"Inout":"Ints"},"index":{"Value":"i32"},"value":{"Value":"i32"},"elem":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["out","total"]
main:1 - Const ["items",[1,2,3]]
main:2 - Local ["array","items"]
main:3 - Int ["index",1]
main:4 - Int ["value",9]
main:5 ! Insert ["array","index","value"]
main:6 - Int ["index",0]
main:7 ! Index ["elem","array","index"]
main:8 - Yield
main:9 ! Read ["result","elem"]
main:10 ! Write ["out","result"]
main:11 - Return "result"
"#;
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();

    let mut baseline_vm = code.simulation();
    baseline_vm.root::<true>("main", meter()).unwrap().unwrap();
    finish_vm(&mut baseline_vm);
    let mut baseline_reference = Reference::new(&program).unwrap();
    baseline_reference.root("main", 0, false, meter()).unwrap().unwrap();
    finish_reference(&mut baseline_reference);
    assert_same_vm_reference(&baseline_vm, &baseline_reference);
    assert_eq!(baseline_reference.world.resource_snapshot()["total"], 1);

    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    let vm_saved = vm.save_suspended().unwrap();
    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    save_reference(&mut reference, &program);
    restore_reference(&mut reference, &program, &vm_saved);
    finish_reference(&mut reference);
    assert_same_reference(&reference, &baseline_reference);

    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let reference_saved = save_reference(&mut reference, &program);
    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    vm.save_suspended().unwrap();
    vm.restore_suspended(reference_saved).unwrap();
    finish_vm(&mut vm);
    assert_same_vm_reference(&vm, &baseline_reference);
}

#[test]
fn column_updates_before_yield_advance_the_canonical_clock() {
    let source = r#"{"session":"column-resume","entry":"main","layouts":{"i32":"I32","bool":"Bool","Motion":{"Record":{"pos":"i32","speed":"i32"}},"Ints":{"Array":"i32"}},"resources":{"out":["i32",0]},"components":{"Motion":"Motion"},"installed":[[7,"Motion",{"pos":1,"speed":2}]],"before_resume":null,"budget":100,"fuel":100}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Inout":"i32"},"total":{"Value":"i32"},"cursor":{"Cursor":"Motion"},"row":{"Inout":"Motion"},"x":{"Inout":"i32"},"y":{"Inout":"i32"},"lhs":{"Value":"i32"},"rhs":{"Value":"i32"},"sum":{"Value":"i32"},"items":{"Value":"Ints"},"array":{"Inout":"Ints"},"index":{"Value":"i32"},"elem":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["out","out"]
main:1 - Int ["total",0]
main:2 - Open ["cursor","Motion"]
main:3 - Row ["row","cursor","main:15"]
main:4 ! Field ["x","row","pos"]
main:5 ! Read ["lhs","x"]
main:6 ! Field ["y","row","speed"]
main:7 ! Read ["rhs","y"]
main:8 ! Add ["sum","lhs","rhs"]
main:9 ! Write ["x","sum"]
main:10 ! Field ["x","row","pos"]
main:11 ! Read ["lhs","x"]
main:12 ! Add ["total","total","lhs"]
main:13 ! Back "main:3"
main:15 - Const ["items",[4,5]]
main:16 - Local ["array","items"]
main:17 - Int ["index",0]
main:18 ! Index ["elem","array","index"]
main:19 - Yield
main:20 ! Read ["result","elem"]
main:21 ! Write ["out","result"]
main:22 - Return "result"
"#;
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();

    let mut baseline_vm = code.simulation();
    baseline_vm.root::<true>("main", meter()).unwrap().unwrap();
    finish_vm(&mut baseline_vm);
    let mut baseline_reference = Reference::new(&program).unwrap();
    baseline_reference.root("main", 0, false, meter()).unwrap().unwrap();
    finish_reference(&mut baseline_reference);
    assert_same_vm_reference(&baseline_vm, &baseline_reference);
    assert_eq!(baseline_reference.world.resource_snapshot()["out"], 4);

    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    let vm_saved = vm.save_suspended().unwrap();
    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    save_reference(&mut reference, &program);
    restore_reference(&mut reference, &program, &vm_saved);
    finish_reference(&mut reference);
    assert_same_reference(&reference, &baseline_reference);

    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let reference_saved = save_reference(&mut reference, &program);
    let mut vm = code.simulation();
    vm.root::<true>("main", meter()).unwrap().unwrap();
    vm.save_suspended().unwrap();
    vm.restore_suspended(reference_saved).unwrap();
    finish_vm(&mut vm);
    assert_same_vm_reference(&vm, &baseline_reference);
}

#[test]
fn restored_reference_tasks_allocate_fresh_activations() {
    let source = include_str!("../../exec/samples/default.exec").to_owned();
    let program: Program = source.parse().unwrap();
    let mut reference = Reference::new(&program).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let saved = save_reference(&mut reference, &program);

    let mut reference = Reference::new(&program).unwrap();
    let tasks = saved
        .iter()
        .map(|bytes| Saved::decode(bytes).unwrap().restore(&program).unwrap())
        .collect();
    reference.restore_suspended(tasks).unwrap();
    reference.root("main", 0, false, meter()).unwrap().unwrap();
    let activations: Vec<_> = reference
        .tasks()
        .iter()
        .flat_map(|task| &task.segments)
        .filter(|segment| !segment.layer)
        .map(|segment| segment.activation)
        .collect();
    let unique: std::collections::BTreeSet<_> = activations.iter().copied().collect();
    assert_eq!(activations.len(), unique.len());
}

#[test]
fn continuation_schema_is_scoped_to_suspended_regions() {
    let source = include_str!("../../exec/samples/default.exec");
    let program: Program = source.parse().unwrap();
    let code = compile(&program).unwrap();
    let mut simulation = code.simulation();
    simulation.root::<true>("main", meter()).unwrap().unwrap();
    let saved = simulation.save_suspended().unwrap();
    let encoded: Value = serde_json::from_slice(&saved[0]).unwrap();
    for segment in encoded["task"]["segments"].as_array().unwrap() {
        let region = segment["region"].as_str().unwrap();
        assert_eq!(
            encoded["schemas"][region],
            faux_exec::resume::region_schema(&program.regions[region])
        );
    }

    let unrelated: Program = source
        .replace("effect:2 - Int [\"one\",1]", "effect:2 - Int [\"one\",2]")
        .parse()
        .unwrap();
    let unrelated_code = compile(&unrelated).unwrap();
    let mut unrelated = unrelated_code.simulation();
    unrelated.restore_suspended(saved.clone()).unwrap();

    let related: Program = source
        .replace(
            "body:1 ! Add [\"x\",\"x\",\"y\"]",
            "body:1 ! Add [\"x\",\"y\",\"x\"]",
        )
        .parse()
        .unwrap();
    let related_code = compile(&related).unwrap();
    let mut related = related_code.simulation();
    assert!(related.restore_suspended(saved).is_err());
}

#[test]
fn legacy_task_load_saves_canonical_segments() {
    let code = compile_text(include_str!("../../vm/loads/tasks.exec")).unwrap();
    let mut simulation = code.simulation();
    simulation
        .step::<true>(
            &["tick".into()],
            vec![],
            FrameMeter { budget: 100000, fuel: 100000 },
        )
        .unwrap()
        .unwrap();
    assert_eq!(simulation.task_count(), 64);
    let saved = simulation.save_suspended().unwrap();
    assert_eq!(saved.len(), 64);
    let encoded: Value = serde_json::from_slice(&saved[0]).unwrap();
    assert_eq!(encoded["task"]["schema"], "exec.1");
    assert!(encoded["schemas"].is_object());
    assert!(encoded.get("head").is_none());
    let segment = &encoded["task"]["segments"][0];
    assert!(segment["slots"].is_object());
    assert!(segment["window"].is_object());
    assert!(segment.get("pc").is_none());
    assert!(segment.get("regs").is_none());
}

#[test]
fn dynamic_spawn_positions_save_canonically() {
    let source = r#"{"session":"dynamic-spawn","entry":"main","layouts":{"i32":"I32","bool":"Bool","Motion":{"Record":{"pos":"i32","speed":"i32"}}},"resources":{"motion":["Motion",{"pos":0,"speed":0}]},"components":{"Motion":"Motion"},"installed":[],"before_resume":null,"budget":8,"fuel":4}
region main {"signature":{"params":[],"result":"i32"},"slots":{"motion":{"Value":"Motion"},"cursor":{"Cursor":"Motion"},"row":{"Inout":"Motion"},"pos":{"Inout":"i32"},"value":{"Value":"i32"}},"owner":null,"lower":null}
main.0:0 - Int ["value",0]
main.1:0 - Record ["motion","motion",{"pos":"value","speed":"value"}]
main.2:0 ! Spawn ["Motion","motion"]
main.3:0 - Open ["cursor","Motion"]
main.4:0 - Row ["row","cursor","main.8:0"]
main.5:0 ! Field ["pos","row","pos"]
main.6:0 - Yield
main.7:0 ! Read ["value","pos"]
main.8:0 - Return "value"
"#;
    let code = compile_text(source).unwrap();
    let mut simulation = code.simulation();
    simulation.root::<true>("main", meter()).unwrap().unwrap();
    let saved = simulation.save_suspended().unwrap();
    let encoded: Value = serde_json::from_slice(&saved[0]).unwrap();
    let position = &encoded["task"]["segments"][0]["slots"]["pos"]["Place"];
    assert_eq!(position["root"]["Component"][0], 3);
    simulation.restore_suspended(saved).unwrap();
    finish_vm(&mut simulation);
}
