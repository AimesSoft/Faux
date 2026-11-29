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
    drive(activation, world, bindings, meter, coordinates, |activation, _, meter, at| activation.run(meter, at))
}

fn execute_words(activation: &mut Activation<'_>, world: &mut Fast, bindings: &Bindings,
    meter: &mut Meter, coordinates: Coordinates) -> Result<u64, FaultAt>
{
    unsafe { activation.start_words(&[], false) }.unwrap();
    drive(activation, world, bindings, meter, coordinates, |activation, _, meter, at| activation.run_words_compact(meter, at))
}

fn drive<'image, T, H>(activation: &mut Activation<'image>, world: &mut Fast, bindings: &Bindings,
    meter: &mut Meter, coordinates: Coordinates,
    mut run: impl FnMut(&mut Activation<'image>, &mut Fast, &mut Meter, Coordinates) -> Result<Exit<T, H>, faux_portable::HostError>,
) -> Result<T, FaultAt>
{
    world.begin();
    let outcome = loop {
        match run(activation, world, meter, coordinates).unwrap() {
            Exit::Returned(value) => break Ok(value),
            Exit::Fault(fault) => break Err(fault),
            Exit::Host { .. } => {
                if let Ok(request) = activation.request_words() {
                    assert!(matches!(request.op, Op::Builtin(_, Builtin::Abs, _, _)));
                    let (layout, word) = request.args().next().unwrap();
                    assert_eq!(layout, &Layout::I32);
                    assert_eq!(request.result, &Layout::I32);
                    let result = (word as i32).checked_abs().map(|value| value as u64).ok_or(faux_exec::model::Fault::Overflow);
                    if let Some(fault) = unsafe { activation.complete_words(result, coordinates) }.unwrap() { break Err(fault); }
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
        let actual = execute_words(&mut activation, &mut world, &bindings, &mut actual_meter, Coordinates { frame, segment: 0 }).unwrap();
        assert_eq!(Status::Done(json!(actual as i32)), expected);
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
        let actual = execute_words(&mut activation, &mut trial_world, &bindings,
            &mut actual_meter, Coordinates { frame: 0, segment: 0 });
        match (expected, actual) {
            (Ok(Status::Done(expected)), Ok(actual)) => {
                assert_eq!(json!(actual as i32), expected);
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
    #[cfg(feature = "region-v2")]
    let mut region = image.bind_resource_region(&world, &bindings);
    let start = Instant::now();
    let mut result = 0;
    for frame in 0..count {
        let mut meter = Meter { budget: program.config.budget, fuel: program.config.fuel };
        #[cfg(feature = "region-v2")]
        if let Some(region) = &mut region {
            unsafe { activation.start_words(&[], false) }.unwrap();
            result = drive(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame, segment: 0 },
                |activation, world, meter, at| activation.run_words_in_hosted_region(world, region, &bindings, meter, at)).unwrap() as i32;
            continue;
        }
        result = execute_words(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame, segment: 0 }).unwrap() as i32;
    }
    let ns = start.elapsed().as_nanos();
    assert_eq!(resource(&world, &bindings, "turn"), json!(count));
    assert_eq!(resource(&world, &bindings, "total"), json!(result));
    println!("{}", json!({"ns":ns,"total":result}));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_unit_pair_checks_original_read_point() {
        let program: Program = r#"{"session":"unit","entry":"main","layouts":{"unit":{"Record":{}},"i32":"I32","bool":"Bool"},"resources":{"unit":["unit",{}]},"components":{},"installed":[],"before_resume":null,"budget":5,"fuel":7}
region main {"signature":{"params":[],"result":"i32"},"slots":{"place":{"Inout":"unit"},"empty":{"Value":"unit"},"out":{"Value":"i32"}},"owner":null,"lower":null}
bind:0 - Resource ["place","unit"]
read:0 ! Read ["empty","place"]
value:0 - Int ["out",1]
done:0 - Return "out""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        let mut world = Fast::default();
        let root = faux_runtime::Root::Resource(0);
        let bindings = Bindings { resources: BTreeMap::from([("unit".into(), faux_runtime::Place { root, path: vec![] })]),
            ..Default::default() };
        world.declare(Kind::Resource(0), &Declaration { base: RuntimeLayout::Unit, extensions: vec![] });
        let coordinates = Coordinates { frame: 9, segment: 2 };
        let mut meter = Meter { budget: 5, fuel: 7 };
        let fault = execute_words(&mut activation, &mut world, &bindings, &mut meter, coordinates).unwrap_err();
        assert_eq!((fault.kind, fault.coordinates.frame, fault.coordinates.segment, fault.site),
            (faux_exec::model::Fault::InvalidLocation, 9, 2, "read:0".parse().unwrap()));
        assert_eq!((meter.budget, meter.fuel), (5, 7));

        world.resource(0, &RuntimeValue::Unit);
        let mut reference = program.start().unwrap();
        let mut expected = FrameMeter { budget: 5, fuel: 7 };
        let value = reference.advance_metered(&program, &mut vec![], &mut expected, 2).unwrap().unwrap();
        let actual = execute_words(&mut activation, &mut world, &bindings, &mut meter, coordinates).unwrap();
        assert_eq!(value, Status::Done(json!(actual)));
        assert_eq!((meter.budget, meter.fuel), (expected.budget, expected.fuel));
    }
    use faux_exec::model::Fault;

    #[test]
    fn word_boundary_matches_reference_with_host_exit() {
        use faux_exec::reference::Operand;
        use faux_portable::HostError;

        let program: Program = r#"{"session":"word-boundary","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"out":{"Value":"i32"}}}
main:0 - Int ["out",0]
main:1 - Return "out"
region leaf {"signature":{"params":[["empty",{"Value":"unit"}],["left",{"Value":"i32"}],["right",{"Value":"i32"}]],"result":"i32"},"slots":{"sum":{"Value":"i32"},"out":{"Value":"i32"}}}
pay:0 ! Charge {"node":"pay","ordinal":0}
add:0 ! Add ["sum","left","right"]
abs:0 ! Builtin ["out","Abs",["sum"],true]
done:0 - Return "out""#.parse().unwrap();
        let image = Image::link(&program, "leaf").unwrap();
        assert_eq!(image.parameter_words().collect::<Vec<_>>(), [(0, 0), (1, 1), (2, 1)]);
        assert_eq!(image.argument_word_len(), 3);
        assert_eq!(image.return_layout(), Some(&Layout::I32));
        let mut activation = image.activation();
        assert_eq!(unsafe { activation.start_words(&[], false) }, Err(HostError::Arguments));
        let (mut world, bindings) = world(&program);
        let coordinates = Coordinates { frame: 0, segment: 4 };
        for (left, right, budget, fuel) in [(-40, -2, 4, 3), (i32::MIN, 0, 4, 3),
            (i32::MAX, 1, 4, 3), (-40, -2, 0, 3), (-40, -2, 4, 0)] {
            let mut reference = program.start().unwrap();
            let segment = &mut reference.task.segments[0];
            segment.region = "leaf".into();
            segment.point = "pay:0".parse().unwrap();
            segment.slots = [("empty", json!({})), ("left", json!(left)), ("right", json!(right))]
                .into_iter().map(|(slot, value)| (slot.into(), Operand::Data(value))).collect();
            let mut books = FrameMeter { budget, fuel };
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, coordinates.segment).unwrap();
            let mut meter = Meter { budget, fuel };
            unsafe { activation.start_words(&[0, left as u64, right as u64], false) }.unwrap();
            let actual = drive(&mut activation, &mut world, &bindings, &mut meter, coordinates,
                |activation, _, meter, at| activation.run_words(meter, at));
            match (actual, expected) {
                (Ok(word), Ok(Status::Done(expected))) => {
                    assert_eq!(json!(word as i32), expected);
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    assert_eq!((books.budget, books.fuel), (budget, fuel));
                }
                pair => panic!("字槽入口与裁判不同：{pair:?}"),
            }
        }
    }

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
        suspended_query(false);
    }

    #[cfg(feature = "region-v2")]
    #[test]
    fn region_query_skips_reinstalled_candidate() {
        suspended_query(true);
    }

    #[cfg(feature = "region-v2")]
    #[test]
    fn region_component_keeps_installation_and_fault_site() {
        let source = r#"{"session":"component-region","entry":"main","layouts":{"i32":"I32","bool":"Bool","row":{"Record":{"x":"i32"}}},"resources":{},"components":{"data":"row"},"installed":[[1,"data",{"x":7}]],"before_resume":null,"budget":20,"fuel":10}
region main {"signature":{"params":[],"result":"i32"},"slots":{"root":{"Inout":"row"},"field":{"Inout":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
bind:0 ! Component ["root",1,"data"]
before:0 - BEFORE
project:0 ! Field ["field","root","x"]
after:0 - AFTER
pay:0 ! Charge {"node":"pay","ordinal":0}
read:0 ! Read ["result","field"]
return:0 - Return "result""#;
        for (before, reinstall) in [(false, false), (false, true), (true, true)] {
            let program: Program = source.replace("BEFORE", if before { "Yield" } else { "Mark" })
                .replace("AFTER", if before { "Mark" } else { "Yield" }).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut world = Fast::default();
            world.declare(Kind::Component(5), &Declaration {
                base: RuntimeLayout::Record(vec![(7, RuntimeLayout::Word)]), extensions: vec![],
            });
            let born = world.spawn();
            let record = |value| RuntimeValue::Record([(7, RuntimeValue::Word(value))].into());
            world.install(born, 5, &record(7)).unwrap();
            let bindings = Bindings { components: [("data".into(), 5)].into(),
                fields: [("x".into(), 7)].into(), ..Default::default() };
            let mut region = image.bind_resource_region(&world, &bindings).unwrap();
            let mut activation = image.activation();
            activation.start(&[], false).unwrap();
            let mut meter = Meter { budget: 20, fuel: 10 };
            let mut books = FrameMeter { budget: 20, fuel: 10 };
            let mut reference = program.start().unwrap();
            world.begin();
            assert!(matches!(activation.run_words_in_region(&mut world, &mut region, &mut meter,
                Coordinates { frame: 0, segment: 0 }).unwrap(), Exit::Yielded { .. }));
            world.finish(false);
            assert_eq!(reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap(), Ok(Status::Suspended));
            if reinstall {
                world.detach(born, 5).unwrap();
                world.install(born, 5, &record(42)).unwrap();
                reference.world.detach(born, "data").unwrap();
                reference.world.install(born, "data", &json!({"x":42}), &program.config).unwrap();
            }
            activation.resume_yield().unwrap();
            world.begin();
            let actual = activation.run_words_in_region(&mut world, &mut region, &mut meter,
                Coordinates { frame: 1, segment: 0 }).unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap();
            if reinstall {
                let Exit::Fault(actual) = actual else { panic!("旧安装号未在区域内报错：{actual:?}"); };
                let expected = expected.unwrap_err();
                assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                    (expected.kind, expected.frame, expected.segment, expected.site));
                assert_eq!((meter.budget, meter.fuel), if before { (20, 10) } else { (19, 9) });
                world.finish(true);
            } else {
                assert!(matches!(actual, Exit::Returned(7)));
                assert_eq!(expected, Ok(Status::Done(json!(7))));
                assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                world.finish(false);
            }
        }
    }

    fn suspended_query(in_region: bool) {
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
        #[cfg(feature = "region-v2")]
        let mut region = in_region.then(|| image.bind_resource_region(&world, &bindings).unwrap());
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
        let value = if in_region {
            #[cfg(feature = "region-v2")]
            {
                let Exit::Returned(born) = activation.run_words_in_region(&mut world, region.as_mut().unwrap(), &mut meter, coordinates).unwrap()
                    else { panic!("区域查询没有直接返回存活候选"); };
                json!(born)
            }
            #[cfg(not(feature = "region-v2"))]
            unreachable!()
        } else {
            assert!(matches!(activation.run(&mut meter, coordinates).unwrap(), Exit::Host { .. }));
            activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
            let Exit::Returned(value) = activation.run(&mut meter, coordinates).unwrap() else { panic!("查询没有找到存活候选"); };
            value
        };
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
    fn frozen_rows_keep_order_and_metered_backedge() {
        let program: Program = r#"{"session":"frozen","entry":"main","layouts":{"bool":"Bool","i32":"I32","pair":{"Record":{"limit":"i32","value":"i32"}},"label":"Text"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"labels":{"FrozenCursor":"label"},"pairs":{"FrozenCursor":"pair"},"row":{"Value":"pair"},"local":{"ReadOnly":"pair"},"field":{"ReadOnly":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
start:0 - OpenFrozen ["labels","label",["unused"]]
start:1 - OpenFrozen ["pairs","pair",[{"limit":100,"value":7},{"limit":200,"value":-9}]]
start:2 - AdvanceFrozen ["pairs",null,"done:0"]
start:3 - Yield
start:4 - AdvanceFrozen ["pairs","row","done:0"]
start:5 - AdvanceFrozen ["pairs","row","discard:0"]
start:6 - Jump "done:0"
discard:0 - AdvanceFrozen ["labels",null,"check:0"]
discard:1 ! Back "discard:0"
check:0 - OpenFrozen ["pairs","pair",[]]
check:1 - AdvanceFrozen ["pairs",null,"take:0"]
check:2 - Jump "done:0"
take:0 - ReadOnlyLocal ["local","row"]
take:1 ! Field ["field","local","value"]
take:2 ! Read ["result","field"]
take:3 - Return "result"
done:0 - Int ["result",999]
done:1 - Return "result""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        for budget in [0, 4] {
            let mut activation = image.activation();
            let mut meter = Meter { budget, fuel: 3 };
            let mut books = FrameMeter { budget, fuel: 3 };
            let mut reference = program.start().unwrap();
            activation.start(&[], false).unwrap();
            assert!(matches!(activation.run(&mut meter, Coordinates { frame: 0, segment: 5 }), Ok(Exit::Yielded { .. })));
            assert!(matches!(reference.advance_metered(&program, &mut vec![], &mut books, 5).unwrap(), Ok(Status::Suspended)));
            assert_eq!((meter.budget, meter.fuel), (budget, 3));
            activation.resume_yield().unwrap();
            let actual = activation.run(&mut meter, Coordinates { frame: 1, segment: 5 }).unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 5).unwrap();
            assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
            match (actual, expected) {
                (Exit::Returned(actual), Ok(Status::Done(expected))) if budget != 0 => {
                    assert_eq!(actual, expected);
                    assert_eq!(actual, json!(-9));
                    assert_eq!(meter.budget, budget - 1);
                }
                (Exit::Fault(actual), Err(expected)) if budget == 0 => {
                    assert_eq!(actual.kind, Fault::Abandoned);
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                }
                pair => panic!("冻结游标出口与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn integer_repr_reads_same_local_after_branch_and_write() {
        use faux_exec::number::Overflow;
        let source = r#"{"session":"integer-repr","entry":"main","layouts":{"i32":"I32","bool":"Bool"},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"checked"},"slots":{"integer":{"Value":"i32"},"initial":{"Value":"wrapped"},"replacement":{"Value":"wrapped"},"local":{"Inout":"wrapped"},"alias":{"ReadOnly":"checked"},"value":{"Value":"checked"}},"owner":null,"lower":null}
start:0 - Int ["integer",7]
start:1 ! Convert ["initial","integer"]
start:2 - Local ["local","initial"]
start:3 - IntegerRepr ["alias","local"]
start:4 - Jump "next:0"
next:0 - Int ["integer",9]
next:1 ! Convert ["replacement","integer"]
next:2 ! Write ["local","replacement"]
next:3 ! Read ["value","alias"]
next:4 - Return "value""#;
        for boundary in [false, true] {
            let text = if boundary { source.to_owned() } else { source.replace("start:4 - Jump \"next:0\"", "start:4 - Mark") };
            let (config, rest) = text.split_once('\n').unwrap();
            let mut config: Value = config.parse().unwrap();
            config["layouts"]["wrapped"] = json!(Layout::Number(Number::integer(64, false, Overflow::Wrap)));
            config["layouts"]["checked"] = json!(Layout::Number(Number::integer(64, false, Overflow::Check)));
            let program: Program = format!("{config}\n{rest}").parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut activation = image.activation();
            activation.start(&[], false).unwrap();
            let mut reference = program.start().unwrap();
            let mut books = FrameMeter { budget: 4, fuel: 3 };
            let mut meter = Meter { budget: 4, fuel: 3 };
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 5).unwrap().unwrap();
            let Exit::Returned(word) = activation.run_words_compact(&mut meter, Coordinates { frame: 0, segment: 5 }).unwrap()
                else { panic!("整数表示别名没有返回"); };
            assert_eq!(expected, Status::Done(json!(9)));
            assert_eq!(json!(word), json!(9));
            assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
        }
    }

    #[test]
    fn loop_local_reuse_does_not_retarget_previous_projection() {
        let source = r#"{"session":"loop-local","entry":"main","layouts":{"bool":"Bool","i32":"I32","row":{"Record":{"value":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"FrozenCursor":"row"},"row":{"Value":"row"},"seed":{"ReadOnly":"row"},"local":{"ReadOnly":"row"},"retained":{"ReadOnly":"i32"},"field":{"ReadOnly":"i32"},"value":{"Value":"i32"},"limit":{"Value":"i32"},"test":{"Value":"bool"}},"owner":null,"lower":null}
start:0 - Int ["value",0]
start:1 - PackRecord ["row",{"value":"value"}]
start:2 - ReadOnlyLocal ["seed","row"]
start:3 ! Field ["retained","seed","value"]
start:4 - Int ["limit",8]
start:5 - OpenFrozen ["cursor","row",[{"value":7},{"value":9}]]
loop:0 - AdvanceFrozen ["cursor","row","end:0"]
loop:1 - ReadOnlyLocal ["local","row"]
loop:2 ! Field ["field","local","value"]
loop:3 ! Read ["value","field"]
loop:4 - Less ["test","value","limit"]
loop:5 - Branch ["test","again:0","last:0"]
again:0 ! Field ["retained","local","value"]
again:1 ! Back "loop:0"
last:0 ! Field ["retained","local","value"]
last:1 ! Read ["value","retained"]
last:2 - Return "value"
end:0 ! Todo"#;
        for stale in [false, true] {
            let text = if stale { source.replace(r#"last:0 ! Field ["retained","local","value"]"#, "last:0 - Mark") }
                else { source.to_owned() };
            let program: Program = text.parse().unwrap();
            let image = Image::link(&program, "main");
            if stale {
                assert_eq!(image.err().unwrap().0, "不能固定重复创建的局部位置");
                let mut reference = program.start().unwrap();
                assert_eq!(reference.advance(&program, &mut vec![]).unwrap(), Status::Done(json!(7)));
                continue;
            }
            let image = image.unwrap();
            for budget in [0, 4] {
                let mut reference = program.start().unwrap();
                let mut books = FrameMeter { budget, fuel: 3 };
                let expected = reference.advance_metered(&program, &mut vec![], &mut books, 5).unwrap();
                let mut activation = image.activation();
                activation.start(&[], false).unwrap();
                let mut meter = Meter { budget, fuel: 3 };
                let actual = activation.run(&mut meter, Coordinates { frame: 0, segment: 5 }).unwrap();
                assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                match (actual, expected) {
                    (Exit::Returned(actual), Ok(Status::Done(expected))) if budget != 0 => {
                        assert_eq!(actual, expected);
                        assert_eq!(actual, json!(9));
                    }
                    (Exit::Fault(actual), Err(expected)) if budget == 0 => {
                        assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                            (expected.kind, expected.frame, expected.segment, expected.site));
                    }
                    pair => panic!("循环局部位置出口与裁判不同：{pair:?}"),
                }
            }
        }
    }

    #[test]
    fn frozen_nested_text_matches_reference() {
        let program: Program = r#"{"session":"frozen-text","entry":"main","layouts":{"bool":"Bool","i32":"I32","text":"Text","data":{"Record":{"count":"i32","name":"text"}},"row":{"Record":{"a":"data","b":"data"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"text"},"slots":{"cursor":{"FrozenCursor":"row"},"row":{"Value":"row"},"local":{"ReadOnly":"row"},"first":{"ReadOnly":"data"},"second":{"ReadOnly":"data"},"tmp":{"Value":"data"},"inner":{"ReadOnly":"data"},"name":{"ReadOnly":"text"},"result":{"Value":"text"}},"owner":null,"lower":null}
start:0 - OpenFrozen ["cursor","row",[{"a":{"count":1,"name":"萤藻"},"b":{"count":2,"name":"暖砂"}}]]
start:1 - AdvanceFrozen ["cursor","row","end:0"]
start:2 - ReadOnlyLocal ["local","row"]
start:3 ! Field ["first","local","a"]
start:4 ! Field ["second","local","b"]
start:5 ! Read ["tmp","second"]
start:6 - ReadOnlyLocal ["inner","tmp"]
start:7 ! Field ["name","inner","name"]
start:8 ! Read ["result","name"]
start:9 - Return "result"
end:0 ! Todo"#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut activation = image.activation();
        let (mut world, bindings) = world(&program);
        let mut meter = Meter { budget: 4, fuel: 3 };
        let mut books = FrameMeter { budget: 4, fuel: 3 };
        let mut reference = program.start().unwrap();
        let expected = reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap().unwrap();
        let actual = execute(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 0 }).unwrap();
        assert_eq!(expected, Status::Done(json!("暖砂")));
        assert_eq!(actual, json!("暖砂"));
        assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
    }

    #[test]
    fn world_registry_map_matches_reference() {
        use faux_runtime::Step;

        let template = r#"{"session":"registry-map","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"key":{"RegistryId":["items::z","items::a"]},"other":{"RegistryId":["else::x"]},"map":{"RegistryMap":["key","i32"]},"maybe":{"Sum":{"none":"unit","some":"i32"}}},"resources":{"stock":["map",INITIAL],"id":["key","items::z"]},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":1}
region main {"signature":{"params":[],"result":"i32"},"slots":{"stock":{"Inout":"map"},"id":{"Inout":"key"},"key":{"Value":"key"},"previous":{"Value":"maybe"},"local":{"ReadOnly":"maybe"},"payload":{"ReadOnly":"i32"},"delta":{"Value":"i32"},"old":{"Value":"i32"},"out":{"Value":"i32"},"has":{"Value":"bool"}}}
start:0 - Resource ["stock","stock"]
start:1 - Resource ["id","id"]
start:2 ! Read ["key","id"]
start:3 - ProbeIndex ["previous","stock","key"]
start:4 - IsCase ["has","previous","some"]
start:5 - Branch ["has","hit:0","miss:0"]
hit:0 - ReadOnlyLocal ["local","previous"]
hit:1 ! Case ["payload","local","some"]
hit:2 ! Read ["old","payload"]
hit:3 - Jump "join:0"
miss:0 - Int ["old",0]
join:0 - Int ["delta",-3]
join:1 ! Add ["out","old","delta"]
join:2 ! Put ["stock","key","out"]
join:3 ! Charge {"node":"join","ordinal":3}
join:4 - Return "out""#;
        for (initial, budget, fuel) in [(None, 1, 1), (Some(-5), 1, 1), (None, 0, 1), (Some(-5), 1, 0)] {
            let data = initial.map_or_else(|| json!({}), |word| json!({"items::z": word}));
            let program: Program = template.replace("INITIAL", &data.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let key = image.registry_ids().resolve("items::z").unwrap();
            let runtime_key = faux_runtime::Key::registry(key);
            let mut world = Fast::default();
            world.declare(Kind::Resource(0), &Declaration { base: RuntimeLayout::Map(Box::new(RuntimeLayout::Word)), extensions: vec![] });
            world.declare(Kind::Resource(1), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
            let stock = world.resource(0, &RuntimeValue::Map(initial.into_iter().map(|word| (runtime_key.clone(), RuntimeValue::Word(word as i64 as u64))).collect()));
            let id = world.resource(1, &RuntimeValue::Word(key.into()));
            let old = world.project(&stock, Step::Key(runtime_key.clone())).ok();
            let bindings = Bindings { resources: BTreeMap::from([("stock".into(), stock.clone()), ("id".into(), id)]), ..Default::default() };
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 7 });
            let mut reference = program.start().unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            let word = match (actual, expected) {
                (Ok(actual), Ok(Status::Done(expected))) => {
                    let word = initial.unwrap_or(0) - 3;
                    assert_eq!(actual, expected);
                    assert_eq!(actual, json!(word));
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    Some(word)
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    assert_eq!((books.budget, books.fuel), (budget, fuel));
                    assert_eq!((meter.budget, meter.fuel), (0, fuel));
                    initial
                }
                pair => panic!("注册表映射出口与裁判不同：{pair:?}"),
            };
            let current = world.project(&stock, Step::Key(runtime_key)).ok();
            if let Some(old) = old { assert_eq!(Some(old), current); }
            assert_eq!(current.map(|place| world.load_place_word(&place).unwrap() as i32), word);
        }
    }

    #[test]
    fn frozen_registry_lookup_matches_reference() {
        let program: Program = r#"{"session":"registry-lookup","entry":"main","layouts":{"bool":"Bool","i32":"I32","row":{"Record":{"value":"i32","other":"i32"}},"Id<items>":{"RegistryId":["z","a","k"]},"Id<colors>":{"RegistryId":["f","t"]}},"resources":{"key":["Id<items>","a"]},"components":{},"installed":[],"before_resume":null,"budget":1,"fuel":0}
region main {"signature":{"params":[],"result":"i32"},"slots":{"place":{"Inout":"Id<items>"},"key":{"Value":"Id<items>"},"row":{"Value":"row"},"local":{"ReadOnly":"row"},"field":{"ReadOnly":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
start:0 - Resource ["place","key"]
start:1 ! Read ["key","place"]
start:2 - RegistryLookup ["row","key",{"a":{"value":7,"other":99},"k":{"value":0,"other":31},"z":{"value":-9,"other":21}}]
start:3 - ReadOnlyLocal ["local","row"]
start:4 ! Field ["field","local","value"]
start:5 ! Read ["result","field"]
start:6 - Return "result""#.parse().unwrap();
        for (key, value) in [("a", 7), ("k", 0), ("z", -9)] {
            let mut program = program.clone();
            program.config.resources.get_mut("key").unwrap().1 = json!(key);
            let image = Image::link(&program, "main").unwrap();
            let mut activation = image.activation();
            let ids: faux_runtime::DenseIds = ["z", "a", "k", "f", "t"].into_iter().map(str::to_owned).collect();
            let mut world = Fast::default();
            world.declare(Kind::Resource(0), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
            let place = world.resource(0, &RuntimeValue::Word(ids.resolve(key).unwrap().into()));
            let bindings = Bindings { resources: BTreeMap::from([("key".into(), place)]), ..Default::default() };
            let mut meter = Meter { budget: 1, fuel: 0 };
            let mut books = FrameMeter { budget: 1, fuel: 0 };
            let mut reference = program.start().unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 0).unwrap().unwrap();
            let actual = execute(&mut activation, &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 0 }).unwrap();
            assert_eq!(expected, Status::Done(json!(value)));
            assert_eq!(actual, json!(value));
            assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
        }
    }

    #[test]
    fn registry_ids_in_paired_query_match_reference() {
        let program: Program = r#"{"session":"registry-pair","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"Id<items>":{"RegistryId":["items::z","items::a"]},"Id<colors>":{"RegistryId":["colors::z"]},"optional<Id<items>>":{"Sum":{"none":"unit","some":"Id<items>"}}},"resources":{"out":["Id<items>","items::a"],"expect":["Id<items>","items::z"]},"components":{"item":"Id<items>","extra":"Id<items>"},"installed":[[1,"item","items::z"],[2,"item","items::a"],[2,"extra","items::z"]],"before_resume":null,"budget":4,"fuel":3}
region echo {"signature":{"params":[["value",{"Value":"Id<items>"}]],"result":"Id<items>"},"slots":{},"owner":null,"lower":null}
echo:0 - Return "value"
region main {"signature":{"params":[],"result":"Id<items>"},"slots":{"cursor":{"QueryCursor":[[["item","Read"],["extra","Optional"]],true]},"left":{"ReadOnly":"Id<items>"},"left_value":{"Value":"Id<items>"},"right":{"Value":"optional<Id<items>>"},"local":{"ReadOnly":"optional<Id<items>>"},"payload":{"ReadOnly":"Id<items>"},"right_value":{"Value":"Id<items>"},"expected_place":{"Inout":"Id<items>"},"expected":{"Value":"Id<items>"},"same":{"Value":"bool"},"result":{"Value":"Id<items>"},"out":{"Inout":"Id<items>"}},"owner":null,"lower":null}
init:0 - OpenQuery ["cursor",[["item","Read"],["extra","Optional"]],true]
row:0 - AdvanceQuery ["cursor",[null,"left",null,null,null,"right"],"empty:0"]
row:1 ! Read ["left_value","left"]
row:2 - ReadOnlyLocal ["local","right"]
row:3 ! Case ["payload","local","some"]
row:4 ! Read ["right_value","payload"]
row:5 - Equal ["same","left_value","right_value",false]
row:6 - Branch ["same","check:0","empty:0"]
check:0 - Resource ["expected_place","expect"]
check:1 ! Read ["expected","expected_place"]
check:2 - Equal ["same","right_value","expected",false]
check:3 - Branch ["same","store:0","empty:0"]
store:0 ! Call ["result","echo",{"value":"right_value"}]
store:3 - Resource ["out","out"]
store:4 ! Write ["out","result"]
store:5 - Return "result"
empty:0 - Resource ["out","out"]
empty:1 ! Read ["result","out"]
empty:2 - Return "result""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let mut world = Fast::default();
        let declaration = Declaration { base: RuntimeLayout::Scalar(faux_runtime::Scalar::Registry), extensions: vec![] };
        for id in [3, 5] { world.declare(Kind::Component(id), &declaration); }
        for id in [8, 9] { world.declare(Kind::Resource(id), &declaration); }
        let left = world.spawn();
        let right = world.spawn();
        world.install(left, 3, &RuntimeValue::Word(2)).unwrap();
        world.install(right, 3, &RuntimeValue::Word(1)).unwrap();
        world.install(right, 5, &RuntimeValue::Word(2)).unwrap();
        let bindings = Bindings { components: BTreeMap::from([("item".into(), 3), ("extra".into(), 5)]),
            resources: BTreeMap::from([("expect".into(), world.resource(8, &RuntimeValue::Word(2))),
                ("out".into(), world.resource(9, &RuntimeValue::Word(1)))]), ..Default::default() };
        let mut reference = program.start().unwrap();
        let mut books = FrameMeter { budget: 4, fuel: 3 };
        let expected = reference.advance_metered(&program, &mut vec![], &mut books, 6).unwrap().unwrap();
        let mut meter = Meter { budget: 4, fuel: 3 };
        let coordinates = Coordinates { frame: 0, segment: 6 };
        let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter, coordinates).unwrap();
        assert_eq!(expected, Status::Done(actual.clone()));
        assert_eq!(actual, json!("items::z"));
        assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
        assert_eq!(world.load_place_word(&bindings.resources["out"]), Ok(2));

        let echo = Image::link(&program, "echo").unwrap();
        let mut activation = echo.activation();
        assert_eq!(activation.start(&[json!("colors::z")], false), Err(faux_portable::HostError::Arguments));
        assert_eq!(activation.start(&[json!(2)], false), Err(faux_portable::HostError::Arguments));
        activation.start(&[json!("items::a")], false).unwrap();
        assert!(matches!(activation.run(&mut meter, coordinates), Ok(Exit::Returned(value)) if value == json!("items::a")));
    }

    #[test]
    fn optional_queries_read_current_values_and_keep_row_snapshots() {
        let template = r#"{"session":"optional-query","entry":"main","layouts":{"i32":"I32","bool":"Bool","entity":"Entity","unit":{"Record":{}},"optional<i32>":{"Sum":{"none":"unit","some":"i32"}}},"resources":{},"components":{"data":"i32","discard":"i32","sample":"i32"},"installed":[[1,"data",1],[2,"data",2],[1,"discard",99],[2,"discard",99]],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"cursor":{"QueryCursor":[[["discard","Optional"],["data","Read"],["sample","Optional"]],PAIRS]},"row":{"Value":"optional<i32>"},"data":{"ReadOnly":"i32"},"local":{"ReadOnly":"optional<i32>"},"payload":{"ReadOnly":"i32"},"result":{"Value":"i32"},"base":{"Value":"i32"}},"owner":null,"lower":null}
init:0 - OpenQuery ["cursor",[["discard","Optional"],["data","Read"],["sample","Optional"]],PAIRS]
init:1 - Yield
row:0 - AdvanceQuery ["cursor",BINDINGS,"empty:0"]
row:1 ! Read ["base","data"]
row:2 - ReadOnlyLocal ["local","row"]
row:3 - Yield
row:4 ! Case ["payload","local","some"]
row:5 ! Read ["result","payload"]
row:6 ! Add ["result","result","base"]
row:7 - Return "result"
empty:0 - Int ["result",0]
empty:1 - Return "result""#;
        for pairs in [false, true] {
            let row = if pairs { "[null,null,null,null,null,null,\"data\",\"row\"]" } else { "[null,null,\"data\",\"row\"]" };
            let program: Program = template.replace("PAIRS", if pairs { "true" } else { "false" })
                .replace("BINDINGS", row).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let selected = if pairs { 2 } else { 1 };
            for present in [false, true] {
                let (mut world, mut bindings) = (Fast::default(), Bindings::default());
                for (name, id) in [("data", 3), ("discard", 5), ("sample", 8)] {
                    world.declare(Kind::Component(id), &Declaration { base: RuntimeLayout::Word, extensions: vec![] });
                    bindings.components.insert(name.into(), id);
                }
                for word in 1..=2 {
                    let born = world.spawn();
                    world.install(born, 3, &RuntimeValue::Word(word)).unwrap();
                    world.install(born, 5, &RuntimeValue::Word(99)).unwrap();
                }
                let mut reference = program.start().unwrap();
                let mut books = FrameMeter { budget: 4, fuel: 3 };
                let mut meter = Meter { budget: 4, fuel: 3 };
                let mut activation = image.activation();
                activation.start(&[], false).unwrap();
                for frame in 0..=2 {
                    if frame == 1 && present {
                        world.install(selected, 8, &RuntimeValue::Word((-7i64) as u64)).unwrap();
                        reference.world.install(selected, "sample", &json!(-7), &program.config).unwrap();
                    } else if frame == 2 && present {
                        world.detach(selected, 8).unwrap();
                        reference.world.detach(selected, "sample").unwrap();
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
                    let expected = reference.advance_metered(&program, &mut vec![], &mut books, 6).unwrap();
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    assert_eq!((meter.budget, meter.fuel), (4, 3));
                    match (exit, expected) {
                        (Exit::Yielded { .. }, Ok(Status::Suspended)) if frame < 2 => (),
                        (Exit::Returned(actual), Ok(Status::Done(expected))) if present => {
                            assert_eq!(actual, expected);
                            assert_eq!(actual, json!(selected as i64 - 7));
                        }
                        (Exit::Fault(actual), Err(expected)) if !present => {
                            assert_eq!(actual.kind, Fault::InvalidLocation);
                            assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                                (expected.kind, expected.frame, expected.segment, expected.site));
                        }
                        pair => panic!("查询可选项出口与裁判不同：{pair:?}"),
                    }
                }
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
        use faux_exec::number::Overflow;
        let template = r#"{"session":"pages","entry":"main","layouts":{"i32":"I32","bool":"Bool","items":{"Array":"i32"},"subscript":INDEX_LAYOUT},"resources":{"items":["items",ITEMS],"subscript":["subscript",INDEX_VALUE]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"array":{"Inout":"items"},"item":{"Inout":"i32"},"index":{"Value":"i32"},"subscript_at":{"Inout":"subscript"},"subscript":{"Value":"subscript"},"value":{"Value":"i32"}},"owner":null,"lower":null}
array:0 - Resource ["array","items"]
first:0 - Int ["index",63]
first:1 ! Index ["item","array","index"]
first:2 - Int ["value",-8]
first:3 ! Write ["item","value"]
pay:0 ! Charge {"node":"pay","ordinal":0}
second:0 - Resource ["subscript_at","subscript"]
second:1 ! Read ["subscript","subscript_at"]
second:2 ! Index ["item","array","subscript"]
second:3 ! Write ["item","value"]
second:4 ! Read ["value","item"]
done:0 - Return "value""#;
        let unsigned = |bits| Layout::Number(Number::integer(bits, false, Overflow::Check));
        let signed = |bits| Layout::Number(Number::integer(bits, true, Overflow::Check));
        for (layout, index, budget, fuel) in [
            (Layout::I32, json!(64), 4, 3),
            (Layout::I32, json!(65), 0, 3),
            (unsigned(8), json!(64), 4, 3),
            (unsigned(32), json!(64), 4, 3),
            (unsigned(32), json!(65), 4, 3),
            (unsigned(32), json!(0x8000_0000u32), 4, 3),
            (unsigned(32), json!(0x8000_0000u32), 4, 0),
            (unsigned(64), json!(0x1_0000_0040u64), 4, 3),
            (unsigned(64), json!(u64::MAX), 4, 3),
            (signed(8), json!(-1), 4, 3),
            (signed(64), json!(-0xffff_ffc0i64), 4, 3),
        ] {
            let items = json!((0..65).collect::<Vec<_>>());
            let program: Program = template.replace("ITEMS", &items.to_string())
                .replace("INDEX_LAYOUT", &serde_json::to_string(&layout).unwrap())
                .replace("INDEX_VALUE", &index.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let (mut world, bindings) = world(&program);
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let mut reference = program.start().unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter,
                Coordinates { frame: 0, segment: 7 });
            assert_eq!(meter, Meter { budget: budget.saturating_sub(1),
                fuel: fuel.saturating_sub(u64::from(budget != 0)) });
            let expected_items = match (actual, expected) {
                (Ok(actual), Ok(Status::Done(expected))) => {
                    assert_eq!(actual, expected);
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    reference.world.read(&Place { root: Root::Resource("items".into()), path: vec![] }).unwrap()
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    let restored = reference.world.read(&Place { root: Root::Resource("items".into()), path: vec![] }).unwrap();
                    assert_eq!(restored, items);
                    restored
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
    #[cfg(feature = "region-v2")]
    fn resource_region_keeps_write_resume_and_first_fault() {
        let program: Program = r#"{"session":"region-field","entry":"main","layouts":{"i32":"I32","bool":"Bool","row":{"Record":{"x":"i32","y":"i32"}}},"resources":{"row":["row",{"x":5,"y":11}]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"root":{"Inout":"row"},"a":{"Inout":"i32"},"b":{"Inout":"i32"},"value":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
root:0 - Resource ["root","row"]
project:0 ! Field ["a","root","x"]
value:0 - Int ["value",42]
first:0 ! Charge {"node":"first","ordinal":0}
write:0 ! Write ["a","value"]
second:0 ! Charge {"node":"second","ordinal":0}
later:0 ! Field ["b","root","x"]
later:1 ! Read ["result","b"]
exit:0 - Return "result""#.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let coordinates = Coordinates { frame: 0, segment: 7 };
        for (budget, fuel, local_end) in [(4, 3, (2, 1)), (1, 3, (0, 2)), (4, 1, (2, 0)), (0, 0, (0, 0))] {
            let mut world = Fast::default();
            world.declare(Kind::Resource(3), &Declaration {
                base: RuntimeLayout::Record(vec![(7, RuntimeLayout::Word), (1, RuntimeLayout::Word)]), extensions: vec![],
            });
            let row = world.resource(3, &RuntimeValue::Record([(7, RuntimeValue::Word(5)), (1, RuntimeValue::Word(11))].into()));
            let bindings = Bindings { resources: [("row".into(), row.clone())].into(),
                fields: [("x".into(), 7), ("y".into(), 1)].into(), ..Default::default() };
            let mut region = image.bind_resource_region(&world, &bindings).unwrap();
            let mut activation = image.activation();
            activation.start(&[], false).unwrap();
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let mut reference = program.start().unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            world.begin();
            let mut exits = 0;
            loop {
                match activation.run_words_in_region(&mut world, &mut region, &mut meter, coordinates).unwrap() {
                    Exit::Host { .. } => {
                        exits += 1;
                        activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
                    }
                    Exit::Returned(word) => {
                        assert_eq!(expected, Ok(Status::Done(json!(word as i32))));
                        assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                        world.finish(false);
                        assert_eq!(world.read_field_word(&row, 7), Ok(42));
                        break;
                    }
                    Exit::Fault(actual) => {
                        let expected = expected.unwrap_err();
                        assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                            (expected.kind, expected.frame, expected.segment, expected.site));
                        assert_eq!((books.budget, books.fuel), (budget, fuel));
                        assert_eq!((meter.budget, meter.fuel), local_end);
                        world.finish(true);
                        assert_eq!(world.read_field_word(&row, 7), Ok(5));
                        break;
                    }
                    other => panic!("意外区域出口：{other:?}"),
                }
            }
            assert_eq!(exits, 1);
            assert_eq!(world.read_field_word(&row, 1), Ok(11));
        }
    }

    #[test]
    fn world_record_write_matches_reference_across_page_and_rollback() {
        let template = r#"{"session":"record-write","entry":"main","layouts":{"i32":"I32","bool":"Bool","row":{"Record":{"x":"i32","y":"i32"}},"rows":{"FixedArray":["row",65]}},"resources":{"rows":["rows",ROWS]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"root":{"Inout":"rows"},"at":{"Inout":"row"},"row":{"Value":"row"},"field":{"Inout":"i32"},"index":{"Value":"i32"},"x":{"Value":"i32"},"y":{"Value":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
entry:0 - Resource ["root","rows"]
entry:1 - Int ["index",64]
entry:2 ! Index ["at","root","index"]
entry:3 ! Field ["field","at","y"]
entry:4 - Int ["x",-12]
entry:5 - Int ["y",42]
entry:6 - PackRecord ["row",{"x":"x","y":"y"}]
pay:0 ! Charge {"node":"pay","ordinal":0}
write:0 ! Write ["at","row"]
next:0 - Int ["index",INDEX]
next:1 ! Index ["at","root","index"]
next:2 ! Read ["result","field"]
done:0 - Return "result""#;
        let rows = json!((0..65).map(|index| json!({"x":index,"y":-index})).collect::<Vec<_>>());
        let runtime_row = |row: &Value| RuntimeValue::Record(BTreeMap::from([
            (27, RuntimeValue::Word(row["x"].as_i64().unwrap() as u64)),
            (1, RuntimeValue::Word(row["y"].as_i64().unwrap() as u64)),
        ]));
        let runtime_rows = |rows: &Value| RuntimeValue::Array(rows.as_array().unwrap().iter().map(runtime_row).collect());
        for (index, budget, fuel) in [(64, 4, 3), (65, 4, 3), (65, 0, 3), (65, 4, 0)] {
            let program: Program = template.replace("ROWS", &rows.to_string())
                .replace("INDEX", &index.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut world = Fast::default();
            world.declare(Kind::Resource(0), &Declaration { base: RuntimeLayout::Array(Box::new(
                RuntimeLayout::Record(vec![(1, RuntimeLayout::Word), (27, RuntimeLayout::Word)]))), extensions: vec![] });
            let root = world.resource(0, &runtime_rows(&rows));
            let bindings = Bindings { resources: BTreeMap::from([("rows".into(), root.clone())]),
                fields: BTreeMap::from([("x".into(), 27), ("y".into(), 1)]), ..Default::default() };
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let mut reference = program.start().unwrap();
            let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter,
                Coordinates { frame: 0, segment: 7 });
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            match (actual, expected) {
                (Ok(actual), Ok(Status::Done(expected))) => {
                    assert_eq!(actual, expected);
                    assert_eq!(actual, json!(42));
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                }
                pair => panic!("整记录写出口与裁判不同：{pair:?}"),
            }
            assert_eq!(meter, Meter { budget: budget.saturating_sub(1),
                fuel: fuel.saturating_sub(u64::from(budget != 0)) });
            let expected = reference.world.read(&Place { root: Root::Resource("rows".into()), path: vec![] }).unwrap();
            assert_eq!(world.read(&root).unwrap(), runtime_rows(&expected));
        }
    }

    #[test]
    #[cfg(feature = "region-v2")]
    fn hosted_region_array_preserves_order_fault_and_rollback() {
        let source = r#"{"session":"region-array","entry":"main","layouts":{"i32":"I32","bool":"Bool","row":{"Record":{"x":"i32","y":"i32"}},"rows":{"FixedArray":["row",65]},"container":{"Record":{"items":"rows"}}},"resources":{"container":["container",{"items":ROWS}]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"root":{"Inout":"container"},"target":{"Inout":"rows"},"at":{"Inout":"row"},"row":{"Value":"row"},"index":{"Value":"i32"},"other":{"Inout":"row"},"items2":{"Inout":"rows"},"root2":{"Inout":"container"},"x":{"Value":"i32"},"y":{"Value":"i32"}},"owner":null,"lower":null}
bind:0 - Resource ["root","container"]
field:0 ! Field ["target","root","items"]
index:0 - Int ["index",INDEX]
index:1 ! Index ["at","target","index"]
value:0 - Int ["x",-12]
value:1 - Int ["y",42]
value:2 - PackRecord ["row",{"x":"x","y":"y"}]
pay:0 ! Charge {"node":"pay","ordinal":0}
write:0 ! Write ["at","row"]
bind:1 - Resource ["root2","container"]
field:1 ! Field ["items2","root2","items"]
index:2 - Int ["index",AFTER]
index:3 ! Index ["other","items2","index"]
done:0 - Return "y""#;
        let original = RuntimeValue::Record(BTreeMap::from([(9, RuntimeValue::Array(vec![
            RuntimeValue::Record(BTreeMap::from([(27, RuntimeValue::Word(0)), (1, RuntimeValue::Word(0))])); 65
        ]))]));
        let rows = json!(vec![json!({"x":0,"y":0}); 65]);
        for (index, after, budget, fuel) in [(63, 64, 4, 3), (64, 63, 4, 3), (64, 65, 4, 3),
            (-1, 0, 4, 3), (65, 0, 4, 3), (64, 0, 0, 3), (64, 0, 4, 0)]
        {
            let program: Program = source.replace("ROWS", &rows.to_string()).replace("INDEX", &index.to_string())
                .replace("AFTER", &after.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut world = Fast::default();
            world.declare(Kind::Resource(0), &Declaration { base: RuntimeLayout::Record(vec![(9,
                RuntimeLayout::Array(Box::new(RuntimeLayout::Record(vec![(27, RuntimeLayout::Word), (1, RuntimeLayout::Word)]))))]),
                extensions: vec![] });
            let root = world.resource(0, &original);
            let bindings = Bindings { resources: BTreeMap::from([("container".into(), root.clone())]),
                fields: BTreeMap::from([("items".into(), 9), ("x".into(), 27), ("y".into(), 1)]), ..Default::default() };
            let mut region = image.bind_resource_region(&world, &bindings).unwrap();
            let mut activation = image.activation();
            unsafe { activation.start_words(&[], false) }.unwrap();
            world.begin();
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let mut reference = program.start().unwrap();
            let actual = activation.run_words_in_hosted_region(&mut world, &mut region, &bindings, &mut meter,
                Coordinates { frame: 0, segment: 7 }).unwrap();
            let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            match (actual, expected) {
                (Exit::Returned(word), Ok(Status::Done(value))) => {
                    assert_eq!(json!(word), value);
                    let items = world.project(&root, faux_runtime::Step::Field(9)).unwrap();
                    let position = world.project(&items, faux_runtime::Step::Index(index)).unwrap();
                    assert_eq!(world.read(&position).unwrap(), RuntimeValue::Record(BTreeMap::from([
                        (27, RuntimeValue::Word(-12i64 as u64)), (1, RuntimeValue::Word(42))])));
                    world.finish(false);
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                }
                (Exit::Fault(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    world.finish(true);
                    assert_eq!(world.read(&root).unwrap(), original);
                    let reached_charge = (0..65).contains(&index);
                    assert_eq!((meter.budget, meter.fuel), (budget.saturating_sub(u64::from(reached_charge)),
                        fuel.saturating_sub(u64::from(reached_charge && budget != 0))));
                }
                pair => panic!("区域数组与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn tagged_world_value_matches_reference() {
        let source = r#"{"session":"tagged","entry":"main","layouts":{"unit":{"Record":{}},"i32":"I32","bool":"Bool","other":{"Sum":{"Aardvark":"unit"}},"item":{"Sum":{"Empty":"unit","Full":"i32"}},"opt":{"Sum":{"none":"unit","some":"item"}}},"resources":{"slot":["item",{"Empty":{}}]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"bool"},"slots":{"slot":{"Inout":"item"},"empty":{"Value":"item"},"input":{"Value":"i32"},"full":{"Value":"item"},"actual":{"Value":"item"},"result":{"Value":"bool"}},"owner":null,"lower":null}
main:0 - Resource ["slot","slot"]
main:1 ! Read ["empty","slot"]
main:2 - Int ["input",-17]
main:3 - PackSum ["full","Full","input"]
main:4 ! Write ["slot","full"]
main:5 ! Read ["actual","slot"]
main:6 - Equal ["result","actual","full",false]
main:7 - Return "result""#;
        for (left, right, negate, value) in [("actual", "full", false, true), ("actual", "empty", false, false), ("actual", "empty", true, true)] {
            let line = format!("[\"result\",\"{left}\",\"{right}\",{negate}]");
            let program: Program = source.replace("[\"result\",\"actual\",\"full\",false]", &line).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut world = Fast::default();
            world.declare(Kind::Resource(0), &Declaration { base: RuntimeLayout::Sum(vec![
                (1, RuntimeLayout::Record(vec![])), (2, RuntimeLayout::Word),
            ]), extensions: vec![] });
            let root = world.resource(0, &RuntimeValue::Case(1, Box::new(RuntimeValue::Record(BTreeMap::new()))));
            let bindings = Bindings { resources: [("slot".into(), root)].into(), ..Default::default() };
            let mut meter = Meter { budget: 4, fuel: 3 };
            let mut books = FrameMeter { budget: 4, fuel: 3 };
            let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter, Coordinates { frame: 0, segment: 7 }).unwrap();
            let expected = program.start().unwrap().advance_metered(&program, &mut vec![], &mut books, 7).unwrap().unwrap();
            assert!(matches!(expected, Status::Done(expected) if expected == actual));
            assert_eq!(actual, json!(value));
            assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
        }
    }

    #[test]
    fn internal_record_return_matches_reference() {
        let source = r#"{"session":"record-return","entry":"main","layouts":{"i32":"I32","bool":"Bool","pair":{"Record":{"first":"i32","second":"i32"}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region leaf {"signature":{"params":[["value",{"Value":"i32"}]],"result":"pair"},"slots":{"other":{"Value":"i32"},"result":{"Value":"pair"}},"owner":null,"lower":null}
leaf:0 - Int ["other",9]
leaf:1 - PackRecord ["result",{"first":"value","second":"other"}]
leaf:2 - Return "result"
region layer {"signature":{"params":[["value",{"Value":"i32"}]],"result":"pair"},"slots":{"result":{"Value":"pair"}},"owner":"mod","lower":"leaf"}
layer:0 ! Next ["result",{}]
layer:3 - Return "result"
region main {"signature":{"params":[],"result":"i32"},"slots":{"input":{"Value":"i32"},"result":{"Value":"pair"},"place":{"ReadOnly":"pair"},"left":{"ReadOnly":"i32"},"right":{"ReadOnly":"i32"},"one":{"Value":"i32"},"two":{"Value":"i32"},"out":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["input",-4]
main:1 ! Call ["result","layer",{"value":"input"}]
main:4 - ReadOnlyLocal ["place","result"]
main:5 ! Field ["left","place","first"]
main:6 ! Field ["right","place","second"]
main:7 ! Read ["one","left"]
main:8 ! Read ["two","right"]
main:9 ! Add ["out","one","two"]
main:10 - Return "out""#;
        let program: Program = source.parse().unwrap();
        let image = Image::link(&program, "main").unwrap();
        let leaf = Image::link(&program, "leaf").unwrap();
        let mut activation = leaf.activation();
        activation.start(&[json!(-4)], false).unwrap();
        let mut meter = Meter { budget: 4, fuel: 3 };
        assert!(matches!(activation.run_words(&mut meter, Coordinates { frame: 0, segment: 0 }),
            Err(faux_portable::HostError::ValueLayout)));
        let Exit::Returned(value) = activation.run(&mut meter, Coordinates { frame: 0, segment: 0 }).unwrap() else { panic!("记录根没有返回"); };
        assert_eq!(value, json!({"first":-4,"second":9}));
        for (budget, fuel) in [(4, 3), (0, 3), (1, 3), (4, 0), (1, 0)] {
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let actual = execute(&mut image.activation(), &mut Fast::default(), &Bindings::default(),
                &mut meter, Coordinates { frame: 0, segment: 7 });
            let expected = program.start().unwrap().advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            match (actual, expected) {
                (Ok(actual), Ok(Status::Done(expected))) => {
                    assert_eq!(actual, expected);
                    assert_eq!(actual, json!(5));
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                    assert_eq!((meter.budget, meter.fuel), (budget - 2, fuel - 1));
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                    assert_eq!((books.budget, books.fuel), (budget, fuel));
                    assert_eq!((meter.budget, meter.fuel), (budget.saturating_sub(2), fuel));
                }
                pair => panic!("多字调用返回与裁判不同：{pair:?}"),
            }
        }
    }

    #[test]
    fn world_optional_read_matches_reference() {
        let template = r#"{"session":"option-read","entry":"main","layouts":{"i32":"I32","bool":"Bool","unit":{"Record":{}},"maybe":{"Sum":{"none":"unit","some":"i32"}}},"resources":{"input":["maybe",INPUT]},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3}
region main {"signature":{"params":[],"result":"i32"},"slots":{"input":{"Inout":"maybe"},"value":{"Value":"maybe"},"local":{"ReadOnly":"maybe"},"payload":{"ReadOnly":"i32"},"result":{"Value":"i32"}},"owner":null,"lower":null}
entry:0 - Resource ["input","input"]
pay:0 ! Charge {"node":"pay","ordinal":0}
read:0 ! Read ["value","input"]
read:1 - ReadOnlyLocal ["local","value"]
read:2 ! Case ["payload","local","some"]
read:3 ! Read ["result","payload"]
done:0 - Return "result""#;
        for (payload, budget, fuel) in [(Some(-12), 4, 3), (None, 4, 3), (None, 0, 3), (None, 4, 0)] {
            let (input, value) = match payload {
                Some(word) => (json!({"some":word}), RuntimeValue::Case(17, Box::new(RuntimeValue::Word(word as u32 as u64)))),
                None => (json!({"none":{}}), RuntimeValue::Case(3, Box::new(RuntimeValue::Record(BTreeMap::new())))),
            };
            let program: Program = template.replace("INPUT", &input.to_string()).parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            let mut world = Fast::default();
            world.declare(Kind::Resource(0), &Declaration {
                base: RuntimeLayout::Sum(vec![(3, RuntimeLayout::Record(vec![])), (17, RuntimeLayout::Word)]),
                extensions: vec![],
            });
            let place = world.resource(0, &value);
            let bindings = Bindings { resources: BTreeMap::from([("input".into(), place)]), ..Default::default() };
            let mut meter = Meter { budget, fuel };
            let mut books = FrameMeter { budget, fuel };
            let actual = execute(&mut image.activation(), &mut world, &bindings, &mut meter,
                Coordinates { frame: 0, segment: 7 });
            let expected = program.start().unwrap().advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
            match (actual, expected) {
                (Ok(actual), Ok(Status::Done(expected))) => {
                    assert_eq!(actual, expected);
                    assert_eq!(actual, json!(-12));
                    assert_eq!((meter.budget, meter.fuel), (books.budget, books.fuel));
                }
                (Err(actual), Err(expected)) => {
                    assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                        (expected.kind, expected.frame, expected.segment, expected.site));
                }
                pair => panic!("可选值读取出口与裁判不同：{pair:?}"),
            }
            assert_eq!(meter, Meter { budget: budget.saturating_sub(1),
                fuel: fuel.saturating_sub(u64::from(budget != 0)) });
        }
    }

    #[test]
    fn charged_inline_builtin_fault_matches_reference() {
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

    #[test]
    fn inline_numeric_builtins_match_reference() {
        use faux_exec::number::Overflow;
        let fix = Number::Fix;
        let mut cases = vec![];
        for policy in [Overflow::Check, Overflow::Wrap, Overflow::Saturate] {
            for bits in [8, 16, 32, 64] {
                cases.push((Number::integer(bits, true, policy), "Abs", vec![json!((i64::MIN) >> (64 - bits))]));
                cases.push((Number::integer(bits, false, policy), "Max", vec![json!(u64::MAX >> (64 - bits)), json!(0)]));
            }
        }
        for value in [i64::MIN, i64::MAX, -1, 0, 1, (1 << 30) - 1, 1 << 30, (1 << 30) + 1, 1 << 31, 3 << 30] {
            for name in ["SinTurns", "CosTurns", "Floor", "Abs"] {
                cases.push((fix, name, vec![json!(value)]));
            }
        }
        for (name, args) in [("Min", vec![json!(-10), json!(5)]), ("Clamp", vec![json!(0), json!(3), json!(-2)])] {
            cases.push((fix, name, args));
        }
        for (number, words) in [
            (Number::F32, [0xff80_0001u64, 0xffc0_0001, 0xff80_0000, 0x8000_0001, 0x8000_0000, 0, 0x3f80_0000, 0x7f80_0000, 0x7f80_0001, 0x7fc0_0001]),
            (Number::F64, [0xfff0_0000_0000_0001, 0xfff8_0000_0000_0001, 0xfff0_0000_0000_0000, 0x8000_0000_0000_0001,
                0x8000_0000_0000_0000, 0, 0x3ff0_0000_0000_0000, 0x7ff0_0000_0000_0000, 0x7ff0_0000_0000_0001, 0x7ff8_0000_0000_0001]),
        ] {
            for (index, left) in words.into_iter().enumerate() {
                cases.push((number, "Abs", vec![json!(left)]));
                for (other, right) in words.into_iter().enumerate() {
                    cases.push((number, "Min", vec![json!(left), json!(right)]));
                    cases.push((number, "Max", vec![json!(left), json!(right)]));
                    cases.push((number, "Clamp", vec![json!(left), json!(right), json!(words[(index + other + 1) % words.len()])]));
                }
            }
        }
        for (number, name, values) in cases {
            let mut cfg = json!({"session":"inline","entry":"main","layouts":{"i32":"I32","bool":"Bool","num":Layout::Number(number)},
                "resources":{},"components":{},"installed":[],"before_resume":null,"budget":4,"fuel":3});
            let mut slots = json!({"out":{"Value":"num"}});
            let mut loads = String::new();
            let mut args = Vec::new();
            for (index, value) in values.iter().enumerate() {
                let place = format!("place{index}");
                let arg = format!("arg{index}");
                cfg["resources"][&place] = json!(["num",value]);
                slots[&place] = json!({"Inout":"num"});
                slots[&arg] = json!({"Value":"num"});
                loads += &format!("{place}:0 - Resource {}\n{place}:1 ! Read {}\n", json!([place,place]), json!([arg,place]));
                args.push(arg);
            }
            let header = json!({"signature":{"params":[],"result":"num"},"slots":slots,"owner":null,"lower":null});
            let op = json!(["out",name,args,true]);
            let program: Program = format!("{cfg}\nregion main {header}\n{loads}builtin:0 ! Builtin {op}\nexit:0 - Return \"out\"").parse().unwrap();
            let image = Image::link(&program, "main").unwrap();
            for budget in [0, 4] {
                let mut reference = program.start().unwrap();
                let mut books = FrameMeter { budget, fuel: 3 };
                let expected = reference.advance_metered(&program, &mut vec![], &mut books, 7).unwrap();
                let (mut world, bindings) = world(&program);
                let mut activation = image.activation();
                activation.start(&[], false).unwrap();
                let mut meter = Meter { budget, fuel: 3 };
                let coordinates = Coordinates { frame: 0, segment: 7 };
                world.begin();
                loop {
                    match activation.run_compact(&mut meter, coordinates).unwrap() {
                        Exit::Host { .. } => {
                            assert!(activation.request_words().is_err(), "{op} 不能交还宿主");
                            activation.service_world(&mut world, &bindings, coordinates).unwrap().unwrap();
                        }
                        Exit::Returned(value) => { assert_eq!(expected, Ok(Status::Done(value)), "{op}"); break; }
                        Exit::Fault(actual) => {
                            let expected = expected.unwrap_err();
                            assert_eq!((actual.kind, actual.coordinates.frame, actual.coordinates.segment, actual.site),
                                (expected.kind, expected.frame, expected.segment, expected.site), "{op}");
                            break;
                        }
                        other => panic!("意外退出：{other:?}"),
                    }
                }
                world.finish(false);
                assert_eq!(meter, Meter { budget: budget.saturating_sub(1), fuel: 3 });
            }
        }
    }
}
