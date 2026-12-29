use faux_runtime::*;
use std::collections::BTreeMap;

fn reinsert<S: Storage>() {
    let program = include_str!("../../exec/samples/reinsert.exec");
    let expected = include_str!("../../exec/samples/reinsert.trace");
    let mut world = World::<S>::default();
    world.declare(
        Kind::Resource(0),
        &Declaration {
            base: Layout::Map(Box::new(Layout::Word)),
            extensions: vec![],
        },
    );
    let root = world.resource(
        0,
        &Value::Map([(2.into(), Value::Word(10)), (3.into(), Value::Word(11))].into()),
    );
    world.begin();
    let mut places = BTreeMap::new();
    let mut ints = BTreeMap::new();
    let mut trace = vec![];
    for line in program.lines().skip(2) {
        let mut parts = line.splitn(4, ' ');
        let site = parts.next().unwrap();
        parts.next();
        let op = parts.next().unwrap();
        let args: serde_json::Value = serde_json::from_str(parts.next().unwrap()).unwrap();
        let arg = |index: usize| args[index].as_str().unwrap().to_owned();
        let mut event = format!("{}.0 {site} {op}", world.frame());
        match op {
            "Resource" => {
                places.insert(arg(0), root.clone());
            }
            "Int" => {
                let num = args[1].as_u64().unwrap();
                ints.insert(arg(0), num);
                event += &format!(" {num}")
            }
            "Key" => {
                places.insert(
                    arg(0),
                    world
                        .project(&places[&arg(1)], Step::Key((ints[&arg(2)] as i32).into()))
                        .unwrap(),
                );
            }
            "Remove" => {
                world
                    .edit(
                        &places[&arg(0)],
                        &Edit::Remove((ints[&arg(1)] as i32).into()),
                    )
                    .unwrap();
            }
            "Put" => {
                world
                    .edit(
                        &places[&arg(0)],
                        &Edit::Put((ints[&arg(1)] as i32).into(), Value::Word(ints[&arg(2)])),
                    )
                    .unwrap();
            }
            "Read" => match world.read(&places[&arg(1)]) {
                Ok(Value::Word(num)) => {
                    event += &format!(" {num}");
                    ints.insert(arg(0), num);
                }
                Err(fault) => {
                    let (node, ordinal) = site.split_once(':').unwrap();
                    let failure = fault.at(
                        world.frame(),
                        0,
                        Site {
                            source: node.into(),
                            path: vec![],
                            ordinal: ordinal.parse().unwrap(),
                        },
                    );
                    assert_eq!(
                        (
                            failure.kind,
                            failure.frame,
                            failure.segment,
                            failure.site.source.as_str(),
                            failure.site.ordinal
                        ),
                        (Fault::InvalidLocation, 1, 0, "table", 9)
                    );
                    trace.push(format!("{event} ! {:?}", failure.kind));
                    world.finish(true);
                    trace.push(format!("rollback {}", world.frame()));
                    break;
                }
                _ => unreachable!(),
            },
            _ => unreachable!(),
        }
        trace.push(event)
    }
    let oracle: Vec<_> = expected
        .lines()
        .map(|line| line.split(" owner=").next().unwrap())
        .collect();
    assert_eq!(trace, oracle);
}
#[test]
fn exec_trace() {
    reinsert::<Packed>();
    reinsert::<Simple>()
}

#[test]
fn snapshot_assignment_validates_full_layout_before_writing_any_column() {
    let mut world = Fast::default();
    for (id, scalar) in [(1, Scalar::I32), (2, Scalar::F32)] {
        world.declare(Kind::Resource(id), &Declaration {
            base: Layout::Record(vec![(0, Layout::Word)]),
            extensions: vec![(1, Layout::Scalar(scalar), Value::Word(11))],
        });
    }
    let value = |word| Value::Record([(0, Value::Word(word))].into());
    let from = world.resource(1, &value(7));
    let to = world.resource(2, &value(42));
    let snapshot = world.snapshot(&from).unwrap();
    let original = world.read(&to).unwrap();
    world.begin();
    let before = world.counts().0;
    assert_eq!(world.write_snapshot(&to, &snapshot), Err(Fault::InvalidLocation));
    assert_eq!(world.counts().0, before);
    assert_eq!(world.read(&to).unwrap(), original);
    world.finish(false);
}

#[test]
fn snapshot_assignment_rechecks_reinserted_positions_before_copying_a_page() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(0), &Declaration {
        base: Layout::Array(Box::new(Layout::Word)),
        extensions: vec![],
    });
    let array = world.resource(0, &Value::Array(vec![Value::Word(7)]));
    let old = world.project(&array, Step::Index(0)).unwrap();
    let snapshot = world.snapshot(&old).unwrap();
    world.edit(&array, &Edit::Erase(0)).unwrap();
    world.edit(&array, &Edit::Insert(0, Value::Word(42))).unwrap();
    let current = world.project(&array, Step::Index(0)).unwrap();
    world.begin();
    let before = world.counts().0;
    assert_eq!(world.write_snapshot(&old, &snapshot), Err(Fault::InvalidLocation));
    assert_eq!(world.counts().0, before);
    assert_eq!(world.read(&current), Ok(Value::Word(42)));
    world.write_snapshot(&current, &snapshot).unwrap();
    assert_eq!(world.read(&current), Ok(Value::Word(7)));
    world.finish(true);
    assert_eq!(world.read(&current), Ok(Value::Word(42)));
}

#[test]
fn merged_snapshot_and_keys() {
    let mut world = Fast::default();
    let decl = Declaration {
        base: Layout::Record(vec![(9, Layout::Word)]),
        extensions: vec![
            (3, Layout::Text, Value::Text("旧".into())),
            (
                1,
                Layout::Map(Box::new(Layout::Word)),
                Value::Map([(Key::text("键"), Value::Word(7))].into()),
            ),
        ],
    };
    world.declare(Kind::Resource(1), &decl);
    let root = world.resource(1, &Value::Record([(9, Value::Word(12))].into()));
    let key = world
        .project(
            &world.project(&root, Step::Field(1)).unwrap(),
            Step::Key(Key::text("键")),
        )
        .unwrap();
    let saved = world.snapshot(&root).unwrap();
    world.begin();
    world.edit(&key, &Edit::Write(Value::Word(9))).unwrap();
    world.write_snapshot(&root, &saved).unwrap();
    assert_eq!(world.read(&root).unwrap(), saved.value());
    assert_eq!(world.read(&key), Err(Fault::InvalidLocation));
    world.finish(true);
    assert_eq!(world.read(&key), Ok(Value::Word(7)));
    let value = saved.value();
    assert_eq!(
        serde_json::from_slice::<Value>(&serde_json::to_vec(&value).unwrap()).unwrap(),
        value
    );
    let shape = Layout::OrderedMap(Box::new(Layout::Unit)).compile();
    let keys = [Key::float(-0.0), Key::float(0.0), Key::float(f64::NAN)];
    let table = Packed::make(
        &shape,
        &Value::Map(keys.iter().cloned().map(|key| (key, Value::Unit)).collect()),
        &mut 0,
    );
    assert_eq!(table.ordered_keys(), keys);
}
