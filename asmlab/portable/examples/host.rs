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
