use faux_exec::{abi::Layout, ir::{Builtin, Op, Program}, model::{Place, Root}, number::Number,
    reference::{FrameMeter, Status}};
use faux_portable::{Activation, Bindings, Coordinates, Exit, FaultAt, Image, Meter};
use faux_runtime::{Declaration, Fast, Kind, Layout as RuntimeLayout, Value as RuntimeValue};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, time::Instant};

const EXAMPLE: &str = r#"{"session":"host","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"out":["i32",0]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"input":{"Value":"i32"},"result":{"Value":"i32"},"place":{"Inout":"i32"}},"owner":null,"lower":null}
entry:0 - Int ["input",-42]
abs:0 ! Builtin ["result","Abs",["input"],true]
store:0 - Resource ["place","out"]
store:1 ! Write ["place","result"]
exit:0 - Return "result""#;

fn world(program: &Program) -> (Fast, Bindings) {
    let mut world = Fast::default();
    let mut resources = BTreeMap::new();
    for (index, (name, (shape, payload))) in program.config.resources.iter().enumerate() {
        let id = index as u32;
        let layout = &program.config.layouts[shape];
        let word = |value: &Value| RuntimeValue::Word(value.as_i64().map(|number| number as u64)
            .or_else(|| value.as_u64()).unwrap());
        let (layout, payload) = match layout {
            layout if Number::of(layout).is_some() => (RuntimeLayout::Word, word(payload)),
            Layout::Array(id) if program.config.layouts[id] == Layout::I32 => (
                RuntimeLayout::Array(Box::new(RuntimeLayout::Word)),
                RuntimeValue::Array(payload.as_array().unwrap().iter().map(word).collect())),
            _ => continue,
        };
        world.declare(Kind::Resource(id), &Declaration { base: layout, extensions: vec![] });
        resources.insert(name.clone(), world.resource(id, &payload));
    }
    (world, Bindings { resources, ..Default::default() })
}

fn execute(activation: &mut Activation<'_>, world: &mut Fast, bindings: &Bindings,
    meter: &mut Meter, coordinates: Coordinates) -> Result<Value, FaultAt>
{
    activation.start(&[], false).unwrap();
    world.begin();
    let outcome = loop {
        match activation.run(meter, coordinates).unwrap() {
            Exit::Returned(value) => break Ok(value),
            Exit::Fault(fault) => break Err(fault),
            Exit::Host { .. } => {
                if let Ok(request) = activation.request() {
                    assert!(matches!(request.op, Op::Builtin(_, Builtin::Abs, _, _)));
                    let result = Number::of(&Layout::I32).unwrap().abs(&request.args[0]);
                    if let Some(fault) = activation.complete(result, coordinates).unwrap() { break Err(fault); }
                } else if let Err(fault) = activation.service_world(world, bindings, coordinates).unwrap() {
                    break Err(fault);
                }
            }
            Exit::Yielded { .. } => panic!("此宿主不调度续体"),
        }
    };
    world.finish(outcome.is_err());
    outcome
}

fn resource(world: &Fast, bindings: &Bindings, name: &str) -> Value {
    json!(world.load_place_word(&bindings.resources[name]).unwrap() as i32)
}

fn check(program: &Program, image: &Image) {
    let mut checked = program.clone();
    let mut activation = image.activation();
    let (mut world, bindings) = world(program);
    let mut prefixes = 0;
    for frame in 0..17 {
        let mut state = checked.start().unwrap();
        let mut meter = FrameMeter { budget: program.config.budget, fuel: program.config.fuel };
        let expected = state.advance_metered(&checked, &mut Vec::new(), &mut meter, 0).unwrap().unwrap();
        let mut actual_meter = Meter { budget: program.config.budget, fuel: program.config.fuel };
        let actual = execute(&mut activation, &mut world, &bindings, &mut actual_meter, Coordinates { frame, segment: 0 }).unwrap();
        assert_eq!(Status::Done(actual), expected);
        assert_eq!((actual_meter.budget, actual_meter.fuel), (meter.budget, meter.fuel));
        for key in ["turn", "total"] {
            let value = state.world.read(&Place { root: Root::Resource(key.into()), path: vec![] }).unwrap();
            assert_eq!(resource(&world, &bindings, key), value);
            checked.config.resources.get_mut(key).unwrap().1 = value;
        }
        prefixes += 1;
    }
    let mut faults = 0;
    let edges = [(0,0),(1,0),(2,0),(3,0),(4,0),(5,0),(10000,0),(10000,1),(10000,2),
        (10000,3),(10000,1535),(510,10000),(511,10000),(512,10000),(513,10000),(514,10000),
        (585,10000),(1024,10000),(2048,10000)];
    for (budget, fuel) in edges {
        let mut state = program.start().unwrap();
        let checkpoint = state.clone();
        let mut meter = FrameMeter { budget, fuel };
        let expected = state.advance_metered(program, &mut Vec::new(), &mut meter, 0).unwrap();
        let (mut trial_world, bindings) = self::world(program);
        let mut actual_meter = Meter { budget, fuel };
        let actual = execute(&mut activation, &mut trial_world, &bindings,
            &mut actual_meter, Coordinates { frame: 0, segment: 0 });
        match (expected, actual) {
            (Ok(Status::Done(expected)), Ok(actual)) => {
                assert_eq!(actual, expected);
                assert_eq!((actual_meter.budget, actual_meter.fuel), (meter.budget, meter.fuel));
            }
            (Err(expected), Err(actual)) => {
                assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                    (expected.kind, expected.frame, expected.segment, expected.site));
                assert_eq!(state, checkpoint);
                assert_eq!((meter.budget, meter.fuel), (budget, fuel));
                faults += 1;
            }
            pair => panic!("裁判与生成核心出口不同：{pair:?}"),
        }
        for key in ["turn", "total"] {
            let value = state.world.read(&Place { root: Root::Resource(key.into()), path: vec![] }).unwrap();
            assert_eq!(resource(&trial_world, &bindings, key), value);
        }
    }
    println!("{}", json!({"case":program.config.session,"prefixes":prefixes,"meter_cases":edges.len(),
        "fault_tuples":faults,"arch":std::env::consts::ARCH}));
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [path, count] = args.as_slice() else {
        assert!(args.is_empty(), "用法：host [已校验执行形 次数]");
        let program: Program = EXAMPLE.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        let (mut world, bindings) = world(&program);
        let mut meter = Meter { budget: 4, fuel: 3 };
        let result = execute(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 0 }).unwrap();
        assert_eq!((result, meter.budget, resource(&world, &bindings, "out")), (json!(42), 3, json!(42)));
        println!("42");
        return;
    };
    let program: Program = fs::read_to_string(path).unwrap().parse().unwrap();
    let image = Image::link(&program, &program.config.entry).unwrap();
    let count: u64 = count.parse().unwrap();
    if count == 0 { check(&program, &image); return; }
    let (mut world, bindings) = world(&program);
    let mut activation = image.activation();
    let start = Instant::now();
    let mut result = Value::Null;
    for frame in 0..count {
        let mut meter = Meter { budget: program.config.budget, fuel: program.config.fuel };
        result = execute(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame, segment: 0 }).unwrap();
    }
    let ns = start.elapsed().as_nanos();
    assert_eq!(resource(&world, &bindings, "turn"), json!(count));
    assert_eq!(resource(&world, &bindings, "total"), result);
    println!("{}", json!({"ns":ns,"total":result}));
}

#[cfg(test)]
mod tests {
    use super::*;
    use faux_exec::model::Fault;

    #[test]
    fn scalar_operations_match_reference_bits_and_meter() {
        use faux_exec::number::Overflow;
        let f32_layout = Layout::Number(Number::F32);
        let f64_layout = Layout::Number(Number::F64);
        let fixed = Layout::Number(Number::Fix);
        let checked = Layout::Number(Number::integer(8, false, Overflow::Check));
        let wrapped = Layout::Number(Number::integer(8, false, Overflow::Wrap));
        let saturated = Layout::Number(Number::integer(8, true, Overflow::Saturate));
        let cases = [
            (&f32_layout, &f32_layout, Some("Add"), json!(1.5f32.to_bits()), json!(2.5f32.to_bits())),
            (&f32_layout, &f32_layout, Some("Sub"), json!(0x7f80_0000u32), json!(0x7f80_0000u32)),
            (&f64_layout, &f64_layout, Some("Mul"), json!((-0.0f64).to_bits()), json!(2.0f64.to_bits())),
            (&f64_layout, &f64_layout, Some("Div"), json!(1.0f64.to_bits()), json!(0)),
            (&f64_layout, &f64_layout, Some("Div"), json!(0), json!(0)),
            (&f32_layout, &f32_layout, Some("Rem"), json!((-3.5f32).to_bits()), json!(2.0f32.to_bits())),
            (&f64_layout, &f64_layout, Some("Add"), json!(0xfff0_0000_0000_0042u64), json!(0x7ff8_0000_0000_0137u64)),
            (&f64_layout, &Layout::Bool, Some("Eq"), json!((-0.0f64).to_bits()), json!(0)),
            (&f32_layout, &Layout::Bool, Some("Ne"), json!(0x7fc0_0300u32), json!(0)),
            (&f64_layout, &f32_layout, None, json!(0xfff8_0000_0000_0042u64), json!(0)),
            (&f32_layout, &f64_layout, None, json!(0x7f80_0042u32), json!(0)),
            (&f64_layout, &fixed, None, json!((-1.5f64).to_bits()), json!(0)),
            (&f64_layout, &checked, None, json!(256.0f64.to_bits()), json!(0)),
            (&f64_layout, &wrapped, None, json!((-1.75f64).to_bits()), json!(0)),
            (&f64_layout, &saturated, None, json!(0xfff0_0000_0000_0000u64), json!(0)),
            (&checked, &checked, Some("Add"), json!(255), json!(1)),
            (&wrapped, &wrapped, Some("Add"), json!(255), json!(1)),
            (&saturated, &saturated, Some("Mul"), json!(-128), json!(2)),
            (&fixed, &fixed, Some("Div"), json!(1i64 << 32), json!(0)),
        ];
        for (source, result, kind, left, right) in cases {
            let dst = if result == &Layout::Bool { "bool" } else if kind.is_some() { "source" } else { "result" };
            let cfg = json!({"session":"scalar","entry":"main","layouts":{"i32":"I32","bool":"Bool","source":source,"result":result},
                "resources":{"a":["source",left],"b":["source",right]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3});
            let header = json!({"signature":{"params":[],"result":dst},"slots":{"a":{"Inout":"source"},"b":{"Inout":"source"},
                "left":{"Value":"source"},"right":{"Value":"source"},"out":{"Value":dst}},"owner":null,"lower":null});
            let operation = match kind {
                Some(kind) => format!("Numeric {}", json!(["out",kind,"left","right"])),
                None => format!("Convert {}", json!(["out","left"])),
            };
            let text = format!("{cfg}\nregion main {header}\nroot:0 - Resource [\"a\",\"a\"]\nroot:1 - Resource [\"b\",\"b\"]\nload:0 ! Read [\"left\",\"a\"]\nload:1 ! Read [\"right\",\"b\"]\npay:0 ! Charge {{\"node\":\"pay\",\"ordinal\":0}}\noperation:2 ! {operation}\ndone:0 - Return \"out\"");
            let program: Program = text.parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            for (budget, fuel) in [(4, 3), (0, 3), (4, 0)] {
                let mut activation = image.activation();
                let (mut world, bindings) = world(&program);
                let mut actual_meter = Meter { budget, fuel };
                let mut expected_meter = FrameMeter { budget, fuel };
                let actual = execute(&mut activation, &mut world, &bindings, &mut actual_meter, Coordinates { frame: 0, segment: 7 });
                let expected = program.start().unwrap().advance_metered(&program, &mut vec![], &mut expected_meter, 7).unwrap();
                match (actual, expected) {
                    (Ok(actual), Ok(Status::Done(expected))) => {
                        assert_eq!(actual, expected, "{operation}");
                        assert_eq!((actual_meter.budget, actual_meter.fuel), (expected_meter.budget, expected_meter.fuel));
                    }
                    (Err(actual), Err(expected)) => {
                        assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                            (expected.kind, expected.frame, expected.segment, expected.site), "{operation}");
                    }
                    pair => panic!("{operation} 的出口与裁判不同：{pair:?}"),
                }
            }
        }
    }

    #[test]
    fn linked_leaf_keeps_each_overflow_site() {
        let template = r#"{"session":"leaf","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region leaf {"signature":{"params":[["value",{"Value":"i32"}]],"result":"i32"},"slots":{"literal":{"Value":"i32"}},"owner":null,"lower":null}
mul_lit:0 - Int ["literal",2]
mul:0 ! Arithmetic32 ["value","Mul","value","literal"]
add_lit:0 - Int ["literal",2]
add:0 ! Add ["value","value","literal"]
rem_lit:0 - Int ["literal",17]
rem:0 ! Arithmetic32 ["value","Rem","value","literal"]
leaf_exit:0 - Return "value"
region main {"signature":{"params":[],"result":"i32"},"slots":{"input":{"Value":"i32"},"output":{"Value":"i32"}},"owner":null,"lower":null}
entry:0 - Int ["input",INPUT]
enter:0 ! Call ["output","leaf",{"value":"input"}]
exit:0 - Return "output""#;
        for (input, site) in [(1073741824, "mul:0"), (1073741823, "add:0")] {
            let program: Program = template.replace("INPUT", &input.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut activation = image.activation();
            let (mut world, bindings) = world(&program);
            let mut meter = Meter { budget: 4, fuel: 3 };
            let actual = execute(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 7 }).unwrap_err();
            let expected = program.start().unwrap().advance_metered(&program, &mut vec![],
                &mut FrameMeter { budget: 4, fuel: 3 }, 7).unwrap().unwrap_err();
            assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site.clone()),
                (expected.kind, expected.frame, expected.segment, expected.site));
            assert_eq!(actual.site, site.parse().unwrap());
            assert_eq!(meter, Meter { budget: 3, fuel: 3 });
        }
    }

    #[test]
    fn component_fields_and_sent_events_match_reference() {
        let template = r#"{"session":"events","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"row":{"Record":{"value":"i32","mark":"bool"}}},"resources":{},"components":{"data":"row"},"installed":[[1,"data",{"value":7,"mark":true}]],"before_resume":null,"budget":20,"fuel":10}
region send {"signature":{"params":[["payload",{"Value":"row"}]],"result":"unit"},"slots":{"empty":{"Value":"unit"}},"owner":null,"lower":null}
send:0 - Emit ["row","payload"]
send:1 - PackRecord ["empty",{}]
send:2 - Return "empty"
region main {"signature":{"params":[],"result":"unit"},"slots":{"position":{"Inout":"row"},"field":{"Inout":"i32"},"mark_at":{"Inout":"bool"},"mark":{"Value":"bool"},"value":{"Value":"i32"},"payload":{"Value":"row"},"result":{"Value":"unit"}},"owner":null,"lower":null}
open:0 ! Component ["position",1,"data"]
field:0 ! Field ["field","position","value"]
field:1 ! Field ["mark_at","position","mark"]
field:2 ! Read ["mark","mark_at"]
field:3 - Int ["value",-9]
field:4 ! Write ["field","value"]
field:5 ! Read ["value","field"]
record:0 - PackRecord ["payload",{"value":"value","mark":"mark"}]
notify:0 ! Call ["result","send",{"payload":"payload"}]
LATE
done:0 - Return "result""#;
        for (late_fault, budget) in [(false, 20), (true, 20), (false, 0)] {
            let late = if late_fault { "late:0 ! Component [\"position\",2,\"data\"]" } else { "" };
            let program: Program = template.replace("LATE", late).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut world = Fast::default();
            let fields = BTreeMap::from([("value".into(), 11), ("mark".into(), 7)]);
            world.declare(Kind::Component(5), &Declaration { base: RuntimeLayout::Record(vec![
                (11, RuntimeLayout::Word), (7, RuntimeLayout::Word)]), extensions: vec![] });
            let born = world.spawn();
            let packet = |value: i32| RuntimeValue::Record(BTreeMap::from([(7, RuntimeValue::Word(1)),
                (11, RuntimeValue::Word(value as u64))]));
            let root = world.install(born, 5, &packet(7)).unwrap();
            let place = world.place(root).unwrap();
            let bindings = Bindings { fields, components: BTreeMap::from([("data".into(), 5)]),
                events: BTreeMap::from([("row".into(), 17)]), ..Default::default() };
            let mut reference = faux_exec::reference::Session::new(&program).unwrap();
            let expected = reference.root("main", 7, false, FrameMeter { budget, fuel: 10 }).unwrap();
            let mut books = FrameMeter { budget, fuel: 10 };
            let mut state = program.start().unwrap();
            let reference_status = state.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            let mut meter = Meter { budget, fuel: 10 };
            let coordinates = Coordinates { frame: 0, segment: 7 };
            let mut activation = image.activation();
            activation.start(&[], false).unwrap();
            world.begin();
            let actual = loop {
                match activation.run(&mut meter, coordinates).unwrap() {
                    Exit::Returned(value) => break Ok(value),
                    Exit::Fault(fault) => break Err(fault),
                    Exit::Host { .. } => if let Err(fault) = activation.service_world(&mut world, &bindings, coordinates).unwrap() {
                        break Err(fault);
                    },
                    Exit::Yielded { .. } => panic!("事件测试不让出"),
                }
            };
            if actual.is_ok() {
                assert_eq!(world.events(8, 17).count(), 0);
                world.publish(7);
                assert_eq!(world.events(7, 17).count(), 0);
                assert_eq!(world.events(8, 17).cloned().collect::<Vec<_>>(), [packet(-9)]);
            }
            world.finish(actual.is_err());
            match (actual, expected, reference_status) {
                (Ok(value), Ok(()), Ok(Status::Done(expected))) => {
                    assert_eq!(value, expected);
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    assert_eq!(reference.events.len(), 1);
                    assert_eq!(reference.events[0].layout, "row");
                    assert_eq!(reference.events[0].value, json!({"mark":true,"value":-9}));
                    assert_eq!(world.read(&place), Ok(packet(-9)));
                }
                (Err(actual), Err(_), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    assert!(reference.events.is_empty());
                    assert_eq!(world.packets().count(), 0);
                    assert_eq!(world.read(&place), Ok(packet(7)));
                }
                pair => panic!("组件及事件出口与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn query_rows_match_reference_order_meter_and_rollback() {
        let program: Program = r#"{"session":"query","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity"},"resources":{},"components":{"data":"i32","skip":"i32"},"installed":[[1,"data",3],[2,"data",90],[2,"skip",0],[3,"data",7]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"QueryCursor":[[["data","Write"],["skip","Without"]],false]},"place":{"Inout":"i32"},"value":{"Value":"i32"},"sum":{"Value":"i32"},"ten":{"Value":"i32"},"one":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["sum",0]
init:1 - Int ["ten",10]
init:2 - Int ["one",1]
query:0 - OpenQuery ["cursor",[["data","Write"],["skip","Without"]],false]
query:1 - AdvanceQuery ["cursor",[null,"place"],"done:0"]
row:0 ! Read ["value","place"]
row:1 ! Arithmetic32 ["sum","Mul","sum","ten"]
row:2 ! Add ["sum","sum","value"]
row:3 ! Add ["value","value","one"]
row:4 ! Write ["place","value"]
row:5 ! Back "query:1"
done:0 - Return "sum""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        for (budget, fuel) in [(20, 10), (20, 1), (0, 10)] {
            let mut world = Fast::default();
            let components = BTreeMap::from([("data".into(), 5), ("skip".into(), 8)]);
            for &id in components.values() {
                world.declare(Kind::Component(id), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
            }
            for _ in 0..3 { world.spawn(); }
            let roots: Vec<_> = program.config.installed.iter().map(|(born, component, value)| {
                let root = world.install(*born, components[component], &RuntimeValue::Word(value.as_u64().unwrap())).unwrap();
                world.place(root).unwrap()
            }).collect();
            let bindings = Bindings { components, ..Default::default() };
            let mut reference = program.start().unwrap();
            let mut books = FrameMeter { budget, fuel };
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            let mut meter = Meter { budget, fuel };
            let actual = execute(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 7 });
            let words = match (actual, expected) {
                (Ok(value), Ok(Status::Done(expected))) => {
                    assert_eq!(value, expected);
                    assert_eq!(value, json!(37));
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    [4, 90, 0, 8]
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    [3, 90, 0, 7]
                }
                pair => panic!("查询出口与裁判不同：{pair:?}"),
            };
            for (place, word) in roots.iter().zip(words) { assert_eq!(world.load_place_word(place), Ok(word)); }
        }
    }

    #[test]
    fn suspended_query_skips_reinstalled_candidate() {
        let program: Program = r#"{"session":"query-resume","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity"},"resources":{},"components":{"data":"i32"},"installed":[[1,"data",3],[2,"data",7]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"entity"},"slots":{"cursor":{"QueryCursor":[[["data","Read"]],false]},"entity":{"Value":"entity"}},"owner":null,"lower":null}
query:0 - OpenQuery ["cursor",[["data","Read"]],false]
query:1 - Yield
query:2 - AdvanceQuery ["cursor",["entity",null],"unexpected:0"]
done:0 - Return "entity"
unexpected:0 ! Todo"#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        let mut world = Fast::default();
        world.declare(Kind::Component(5), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
        for value in [3, 7] {
            let born = world.spawn();
            world.install(born, 5, &RuntimeValue::Word(value)).unwrap();
        }
        let bindings = Bindings { components: BTreeMap::from([("data".into(), 5)]), ..Default::default() };
        let mut reference = program.start().unwrap();
        let mut books = FrameMeter { budget: 20, fuel: 10 };
        let mut meter = Meter { budget: 20, fuel: 10 };
        activation.start(&[], false).unwrap();
        let coordinates = Coordinates { frame: 0, segment: 0 };
        world.begin();
        assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Host { .. }));
        activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
        assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Yielded { .. }));
        world.finish(false);
        assert_eq!(reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap(), Ok(Status::Suspended));
        world.detach(1, 5).unwrap();
        world.install(1, 5, &RuntimeValue::Word(90)).unwrap();
        reference.world.detach(1, "data").unwrap();
        reference.world.install(1, "data", &json!(90), &program.config).unwrap();
        activation.resume_yield().unwrap();
        let coordinates = Coordinates { frame: 1, segment: 0 };
        world.begin();
        assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Host { .. }));
        activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
        let Exit::Returned(value) = activation.run(&mut meter, coordinates).unwrap() else { panic!("查询没有找到存活候选"); };
        world.finish(false);
        assert_eq!(value, json!(2));
        assert_eq!(reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap(), Ok(Status::Done(value)));
        assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
    }

    #[test]
    fn world_call_checks_overlap_before_both_ledgers() {
        let template = r#"{"session":"world-call","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{"a":["i32",7],"b":["i32",9]},"components":{},"installed":[],"before_resume":null,"budget":20,"fuel":8}
region leaf {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":null,"lower":null}
leaf:0 ! Read ["result","a"]
leaf:1 ! Write ["b","result"]
leaf:2 - Return "result"
region layer {"signature":{"params":[["a",{"Inout":"i32"}],["b",{"Inout":"i32"}]],"result":"i32"},"slots":{"result":{"Value":"i32"}},"owner":"mod","lower":"leaf"}
layer:0 ! Next ["result",NEXT_ARGS]
layer:3 - Return "result"
region main {"signature":{"params":[],"result":"i32"},"slots":{"left":{"Inout":"i32"},"right":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["left","a"]
main:1 - Resource ["right","RIGHT_RESOURCE"]
main:2 ! Call ["result","layer",{"a":"left","b":"right"}]
main:5 - Return "result""#;
        for (right, overrides, budget, fuel, fault) in [
            ("b", "{}", 20, 8, None),
            ("a", "{}", 0, 0, Some((Fault::OverlappingInout, "main:2"))),
            ("b", r#"{"b":"a"}"#, 1, 0, Some((Fault::OverlappingInout, "layer:0"))),
            ("b", "{}", 1, 8, Some((Fault::Abandoned, "layer:1"))),
            ("b", "{}", 20, 0, Some((Fault::FuelExhausted, "layer:1"))),
        ] {
            let program: Program = template.replace("RIGHT_RESOURCE", right).replace("NEXT_ARGS", overrides).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let (mut world, bindings) = world(&program);
            let mut activation = image.activation();
            let mut meter = Meter { budget, fuel };
            let coordinates = Coordinates { frame: 0, segment: 12 };
            let actual = execute(&mut activation, &mut world, &bindings, &mut meter, coordinates);
            let mut reference = program.start().unwrap();
            let mut books = FrameMeter { budget, fuel };
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 12).unwrap();
            match (actual, expected, fault) {
                (Ok(actual), Ok(Status::Done(expected)), None) => {
                    assert_eq!(actual, expected);
                    assert_eq!((meter.budget, meter.fuel), (18, 7));
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    assert_eq!(resource(&world, &bindings, "b"), json!(7));
                }
                (Err(actual), Err(expected), Some((kind, site))) => {
                    assert_eq!((actual.kind, &actual.site), (kind, &site.parse().unwrap()));
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    let debits = if kind == Fault::FuelExhausted { 2 } else { u64::from(right == "b") };
                    assert_eq!((meter.budget, meter.fuel), (budget - debits, fuel));
                    assert_eq!((books.budget, books.fuel), (budget, fuel));
                    assert_eq!(resource(&world, &bindings, "b"), json!(9));
                }
                pair => panic!("位置实参出口与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn world_record_read_passes_flat_value_and_checks_stale_position() {
        let program: Program = r#"{"session":"record-read","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"cell":{"Record":{"x":"i32","y":"i32"}},"reef":{"Record":{"cell":"cell","unit":"unit"}}},"resources":{},"components":{"reef":"reef"},"installed":[[1,"reef",{"cell":{"x":-4,"y":9},"unit":{}}]],"before_resume":null,"budget":20,"fuel":8}
region sum {"signature":{"params":[["cell",{"Value":"cell"}]],"result":"i32"},"slots":{"local":{"ReadOnly":"cell"},"xp":{"ReadOnly":"i32"},"yp":{"ReadOnly":"i32"},"x":{"Value":"i32"},"y":{"Value":"i32"},"sum":{"Value":"i32"}},"owner":null,"lower":null}
sum:0 - ReadOnlyLocal ["local","cell"]
sum:1 ! Field ["xp","local","x"]
sum:2 ! Field ["yp","local","y"]
sum:3 ! Read ["x","xp"]
sum:4 ! Read ["y","yp"]
sum:5 ! Arithmetic32 ["sum","Sub","x","y"]
sum:6 - Return "sum"
region main {"signature":{"params":[],"result":"i32"},"slots":{"root":{"Inout":"reef"},"cell_at":{"Inout":"cell"},"unit_at":{"Inout":"unit"},"value":{"Value":"cell"},"unit":{"Value":"unit"},"result":{"Value":"i32"}},"owner":null,"lower":null}
read:0 ! Component ["root",1,"reef"]
read:1 ! Field ["cell_at","root","cell"]
read:2 ! Field ["unit_at","root","unit"]
read:3 - Yield
read:4 ! Read ["value","cell_at"]
read:5 ! Read ["unit","unit_at"]
read:6 ! Call ["result","sum",{"cell":"value"}]
read:9 - Return "result""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let record = RuntimeValue::Record(BTreeMap::from([
            (5, RuntimeValue::Record(BTreeMap::from([(27, RuntimeValue::Word(-4i64 as u64)), (1, RuntimeValue::Word(9))]))),
            (10, RuntimeValue::Record(BTreeMap::new())),
        ]));
        for reinstall in [false, true] {
            let mut world = Fast::default();
            world.declare(Kind::Component(2), &Declaration { base: RuntimeLayout::Record(vec![
                (10, RuntimeLayout::Record(vec![])),
                (5, RuntimeLayout::Record(vec![(1, RuntimeLayout::Word), (27, RuntimeLayout::Word)])),
            ]), extensions: vec![] });
            let born = world.spawn();
            world.install(born, 2, &record).unwrap();
            let bindings = Bindings { components: BTreeMap::from([("reef".into(), 2)]),
                fields: BTreeMap::from([("cell".into(), 5), ("unit".into(), 10), ("x".into(), 27), ("y".into(), 1)]),
                ..Default::default() };
            let mut reference = program.start().unwrap();
            let mut books = FrameMeter { budget: 20, fuel: 8 };
            let mut meter = Meter { budget: 20, fuel: 8 };
            let mut activation = image.activation();
            activation.start(&[], false).unwrap();
            for frame in 0..=1 {
                if frame == 1 {
                    if reinstall {
                        world.detach(born, 2).unwrap();
                        world.install(born, 2, &record).unwrap();
                        reference.world.detach(born, "reef").unwrap();
                        reference.world.install(born, "reef", &json!({"cell":{"x":-4,"y":9},"unit":{}}), &program.config).unwrap();
                    }
                    activation.resume_yield().unwrap();
                }
                let coordinates = Coordinates { frame, segment: 12 };
                world.begin();
                let exit = loop {
                    match activation.run(&mut meter, coordinates).unwrap() {
                        Exit::Host { .. } => if let Err(fault) = activation.service_world(&mut world, &bindings, coordinates).unwrap() {
                            break Exit::Fault(fault);
                        },
                        exit => break exit,
                    }
                };
                world.finish(matches!(exit, Exit::Fault(_)));
                let expected = reference.advance_metered(&program, &mut vec![], &mut books, 12).unwrap();
                assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                match (exit, expected) {
                    (Exit::Yielded { .. }, Ok(Status::Suspended)) if frame == 0 => (),
                    (Exit::Returned(actual), Ok(Status::Done(expected))) if !reinstall => {
                        assert_eq!(actual, expected);
                        assert_eq!(actual, json!(-13));
                    }
                    (Exit::Fault(actual), Err(expected)) if reinstall => {
                        assert_eq!(actual.kind, Fault::InvalidLocation);
                        assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                            (expected.kind, expected.frame, expected.segment, expected.site));
                    }
                    pair => panic!("记录读取出口与裁判不同：{pair:?}"),
                }
            }
        }
    }

    #[test]
    fn paired_query_preserves_order_and_revalidates_both_sides() {
        let program: Program = r#"{"session":"pair","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity"},"resources":{},"components":{"data":"i32","skip":"i32"},"installed":[[1,"data",1],[2,"data",2],[3,"data",3],[4,"data",4],[5,"data",5],[5,"skip",0]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"QueryCursor":[[["data","Read"],["skip","Without"]],true]},"left_entity":{"Value":"entity"},"right_entity":{"Value":"entity"},"left":{"ReadOnly":"i32"},"right":{"ReadOnly":"i32"},"lhs":{"Value":"i32"},"rhs":{"Value":"i32"},"ten":{"Value":"i32"},"hundred":{"Value":"i32"},"total":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - Int ["ten",10]
init:1 - Int ["hundred",100]
init:2 - Int ["total",0]
init:3 - OpenQuery ["cursor",[["data","Read"],["skip","Without"]],true]
row:0 - AdvanceQuery ["cursor",["left_entity","left","right_entity","right"],"done:0"]
row:1 ! Read ["lhs","left"]
row:2 ! Read ["rhs","right"]
row:3 ! Arithmetic32 ["lhs","Mul","lhs","ten"]
row:4 ! Add ["lhs","lhs","rhs"]
row:5 ! Arithmetic32 ["total","Mul","total","hundred"]
row:6 ! Add ["total","total","lhs"]
row:7 - Yield
row:8 ! Back "row:0"
done:0 - Return "total""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        for budget in [20, 0] { check_pair_query(&program, &image, budget); }
    }

    fn check_pair_query(program: &Program, image: &Image, budget: u64) {
        let mut activation = image.activation();
        let mut world = Fast::default();
        for id in [5, 8] {
            world.declare(Kind::Component(id), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
        }
        for word in 1..=5 {
            let born = world.spawn();
            world.install(born, 5, &RuntimeValue::Word(word)).unwrap();
        }
        world.install(5, 8, &RuntimeValue::Word(0)).unwrap();
        let bindings = Bindings { components: BTreeMap::from([("data".into(), 5), ("skip".into(), 8)]), ..Default::default() };
        let mut reference = program.start().unwrap();
        let mut books = FrameMeter { budget, fuel: 10 };
        let mut meter = Meter { budget, fuel: 10 };
        activation.start(&[], false).unwrap();
        for frame in 0..=3 {
            if frame == 1 {
                world.detach(1, 5).unwrap();
                world.install(1, 5, &RuntimeValue::Word(9)).unwrap();
                reference.world.detach(1, "data").unwrap();
                reference.world.install(1, "data", &json!(9), &program.config).unwrap();
                world.detach(5, 8).unwrap();
                reference.world.detach(5, "skip").unwrap();
                world.install(3, 8, &RuntimeValue::Word(0)).unwrap();
                reference.world.install(3, "skip", &json!(0), &program.config).unwrap();
            } else if frame == 2 {
                world.detach(3, 8).unwrap();
                reference.world.detach(3, "skip").unwrap();
            }
            if frame > 0 { activation.resume_yield().unwrap(); }
            let coordinates = Coordinates { frame, segment: 6 };
            world.begin();
            let exit = loop {
                match activation.run(&mut meter, coordinates).unwrap() {
                    Exit::Host { .. } => activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap(),
                    exit => break exit,
                }
            };
            world.finish(matches!(exit, Exit::Fault(_)));
            let expected = reference.advance_metered(program, &mut vec![], &mut books, 6).unwrap();
            assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
            match (exit, expected) {
                (Exit::Yielded { .. }, Ok(Status::Suspended)) if frame < 3 => (),
                (Exit::Returned(actual), Ok(Status::Done(expected))) if frame == 3 => {
                    assert_eq!(actual, expected);
                    assert_eq!(actual, json!(122434));
                }
                (Exit::Fault(actual), Err(expected)) if frame == 1 && budget == 0 => {
                    assert_eq!(actual.kind, Fault::Abandoned);
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    break;
                }
                pair => panic!("成对查询出口与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn entity_cursor_keeps_snapshot_and_case_faults() {
        let program: Program = r#"{"session":"entity-cursor","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"optional<entity>":{"Sum":{"none":"unit","some":"entity"}}},"resources":{},"components":{"data":"i32"},"installed":[[1,"data",3],[2,"data",7]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"entity"},"slots":{"cursor":{"EntityCursor":["data"]},"next":{"Value":"optional<entity>"},"local":{"ReadOnly":"optional<entity>"},"check":{"Value":"optional<entity>"},"test":{"Value":"bool"},"source":{"ReadOnly":"entity"},"result":{"Value":"entity"}},"owner":null,"lower":null}
query:0 - OpenEntities ["cursor",["data"]]
query:1 - Yield
query:2 - AdvanceEntity ["next","cursor"]
query:3 - ReadOnlyLocal ["local","next"]
query:4 ! Read ["check","local"]
query:5 - Equal ["test","next","check",false]
query:6 - Branch ["test","query:7","unexpected:0"]
query:7 ! Charge {"node":"query","ordinal":7}
query:8 ! Case ["source","local","some"]
query:9 ! Read ["result","source"]
done:0 - Return "result"
unexpected:0 ! Todo"#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        for (invalidate_second, budget, fuel) in [(false, 20, 10), (true, 20, 10), (true, 20, 0)] {
            let mut world = Fast::default();
            world.declare(Kind::Component(5), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
            for value in [3, 7] {
                let born = world.spawn();
                world.install(born, 5, &RuntimeValue::Word(value)).unwrap();
            }
            let bindings = Bindings { components: BTreeMap::from([("data".into(), 5)]), ..Default::default() };
            let mut reference = program.start().unwrap();
            let mut books = FrameMeter { budget, fuel };
            let mut meter = Meter { budget, fuel };
            let mut activation = image.activation();
            activation.start(&[], false).unwrap();
            let coordinates = Coordinates { frame: 0, segment: 0 };
            world.begin();
            assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Host { .. }));
            activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
            assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Yielded { .. }));
            world.finish(false);
            assert_eq!(reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap(), Ok(Status::Suspended));
            for born in 1..=if invalidate_second { 2 } else { 1 } {
                world.detach(born, 5).unwrap();
                world.install(born, 5, &RuntimeValue::Word(90)).unwrap();
                reference.world.detach(born, "data").unwrap();
                reference.world.install(born, "data", &json!(90), &program.config).unwrap();
            }
            activation.resume_yield().unwrap();
            let coordinates = Coordinates { frame: 1, segment: 0 };
            world.begin();
            assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Host { .. }));
            activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
            let exit = activation.run(&mut meter, coordinates).unwrap();
            world.finish(matches!(exit, Exit::Fault(_)));
            let mut trace = Vec::new();
            let expected = reference.advance_metered(&program, &mut trace, &mut books, 0).unwrap();
            match (exit, expected) {
                (Exit::Returned(value), Ok(Status::Done(expected))) if !invalidate_second => {
                    assert_eq!(value, json!(2));
                    assert_eq!(value, expected);
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                }
                (Exit::Fault(actual), Err(expected)) if invalidate_second => {
                    assert_eq!(actual.kind, if fuel == 0 { Fault::FuelExhausted } else { Fault::InvalidLocation });
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    assert_eq!(trace.last().map(String::as_str), Some("rollback 2"));
                    assert_eq!((books.budget, books.fuel), (budget, fuel));
                    assert_eq!((meter.budget, meter.fuel), (budget - 1, fuel.saturating_sub(1)));
                }
                pair => panic!("实体游标出口与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn world_array_page_boundary_and_first_fault_match_reference() {
        let template = r#"{"session":"pages","entry":"main","layouts":{"i32":"I32","bool":"Bool","items":{"Array":"i32"}},"resources":{"items":["items",ITEMS]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"items"},"item":{"Inout":"i32"},"index":{"Value":"i32"},"value":{"Value":"i32"}},"owner":null,"lower":null}
array:0 - Resource ["array","items"]
first:0 - Int ["index",63]
first:1 ! Index ["item","array","index"]
first:2 - Int ["value",-8]
first:3 ! Write ["item","value"]
pay:0 ! Charge {"node":"pay","ordinal":0}
second:0 - Int ["index",INDEX]
second:1 ! Index ["item","array","index"]
second:2 ! Write ["item","value"]
second:3 ! Read ["value","item"]
done:0 - Return "value""#;
        for (index, budget, fuel) in [(64, 4, 3), (65, 4, 3), (65, 0, 3), (65, 4, 0)] {
            let items = json!((0..65).collect::<Vec<_>>());
            let program: Program = template.replace("ITEMS", &items.to_string())
                .replace("INDEX", &index.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let (mut world, bindings) = world(&program);
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let mut reference = program.start().unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter,
                Coordinates { frame: 0, segment: 7 });
            let expected_items = match (actual, expected) {
                (Ok(actual), Ok(Status::Done(expected))) => {
                    assert_eq!(actual, expected);
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    reference.world.read(&Place { root: Root::Resource("items".into()), path: vec![] }).unwrap()
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    items
                }
                pair => panic!("动态数组出口与裁判不同：{pair:?}"),
            };
            let RuntimeValue::Array(actual_items) = world.read(&bindings.resources["items"]).unwrap() else {
                panic!("资源不是数组");
            };
            assert_eq!(actual_items, expected_items.as_array().unwrap().iter().map(|item|
                RuntimeValue::Word(item.as_i64().unwrap() as u64)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn charged_host_fault_matches_reference() {
        let program: Program = EXAMPLE.replace("-42", "-2147483648").parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        let (mut world, bindings) = world(&program);
        let mut meter = Meter { budget: 4, fuel: 3 };
        let actual = execute(&mut activation, &mut world, &bindings, &mut meter,
            Coordinates { frame: 0, segment: 6 }).unwrap_err();
        let mut reference = program.start().unwrap();
        let expected = reference.advance_metered(&program, &mut vec![],
            &mut FrameMeter { budget: 4, fuel: 3 }, 6).unwrap().unwrap_err();
        assert_eq!((actual.kind, actual.coordinates, actual.site),
            (Fault::Overflow, Coordinates { frame: expected.frame, segment: expected.segment }, expected.site));
        assert_eq!(expected.kind, Fault::Overflow);
        assert_eq!(meter, Meter { budget: 3, fuel: 3 });
        assert_eq!(resource(&world, &bindings, "out"), json!(0));
    }

    #[test]
    fn live_activation_resumes_without_recharging() {
        let program: Program = EXAMPLE.replace("exit:0 - Return", "yield:0 - Yield\nexit:0 - Return").parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        let (mut world, bindings) = world(&program);
        let mut meter = Meter { budget: 4, fuel: 3 };
        let coordinates = Coordinates { frame: 0, segment: 0 };
        activation.start(&[], false).unwrap();
        world.begin();
        loop {
            match activation.run(&mut meter, coordinates).unwrap() {
                Exit::Host { .. } if activation.request().is_ok() => {
                    assert!(activation.complete(Ok(json!(42)), coordinates).unwrap().is_none());
                }
                Exit::Host { .. } => activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap(),
                Exit::Yielded { at, next } => {
                    assert_eq!(at.site, "yield:0".parse().unwrap());
                    assert_eq!(next.site, "exit:0".parse().unwrap());
                    break;
                }
                other => panic!("意外的退出：{other:?}"),
            }
        }
        world.finish(false);
        let mut reference = program.start().unwrap();
        let mut books = FrameMeter { budget: 4, fuel: 3 };
        assert_eq!(reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap(), Ok(Status::Suspended));
        assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
        activation.resume_yield().unwrap();
        world.begin();
        let result = activation.run(&mut meter, Coordinates { frame: 1, segment: 0 }).unwrap();
        world.finish(false);
        let Exit::Returned(value) = result else { panic!("恢复没有返回：{result:?}"); };
        assert_eq!(reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap(), Ok(Status::Done(value)));
        assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
    }
}
