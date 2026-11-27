mod support;
use faux_runtime::*;
use serde_json::{Value as Json, json};
use support::TestWorld;

fn array(words: &[u64]) -> Value {
    Value::Array(words.iter().copied().map(Value::Word).collect())
}
fn decl(base: Layout) -> Declaration {
    Declaration {
        base,
        extensions: vec![],
    }
}
fn init<S: TestWorld>() -> (S, Vec<Place>) {
    let mut world = S::default();
    let seq = Layout::Array(Box::new(Layout::Word));
    let table = Layout::Map(Box::new(seq.clone()));
    world.declare(
        Kind::Resource(0),
        &Declaration {
            base: Layout::Record(vec![
                (1, table),
                (2, Layout::Sum(vec![(0, Layout::Unit), (1, seq.clone())])),
            ]),
            extensions: vec![(3, seq, array(&[8, 9]))],
        },
    );
    let val = Value::Record(
        [
            (
                1,
                Value::Map([(2.into(), array(&[10, 20])), (3.into(), array(&[11]))].into()),
            ),
            (2, Value::Case(1, Box::new(array(&[12])))),
        ]
        .into(),
    );
    world.begin();
    let root = world.resource(0, &val);
    let map = world.project(&root, Step::Field(1)).unwrap();
    let item = world.project(&map, Step::Key(2.into())).unwrap();
    let index = world.project(&item, Step::Index(0)).unwrap();
    let sum = world.project(&root, Step::Field(2)).unwrap();
    let case = world.project(&sum, Step::Case(1)).unwrap();
    let ext = world.project(&root, Step::Field(3)).unwrap();
    let element = world.project(&ext, Step::Index(0)).unwrap();
    world.finish(false);
    (world, vec![root, map, item, index, sum, case, ext, element])
}
fn step<S: TestWorld>(world: &mut S, places: &mut Vec<Place>, code: u64) -> Result<Json> {
    let pick = (code as usize / 32) % places.len();
    let index = (code % 5) as i32 - 1;
    let value = Value::Word(code % 99);
    let edit = match (code / 5) % 22 {
        0 => (0, Edit::Write(world.read(&places[0])?)),
        1 => (1, Edit::Remove(2.into())),
        2 => (1, Edit::Put(2.into(), array(&[17, 29]))),
        3 => (2, Edit::Write(array(&[31]))),
        4 => (3, Edit::Write(value)),
        5 => (4, Edit::Write(Value::Case(0, Box::new(Value::Unit)))),
        6 => (4, Edit::Write(Value::Case(1, Box::new(array(&[99]))))),
        7 => (6, Edit::Sort),
        8 => (6, Edit::Clear),
        9 => (6, Edit::Erase(index)),
        10 => (6, Edit::Insert(index, value)),
        11 => (7, Edit::Write(value)),
        12 => return Ok(json!(world.read(&places[pick])?)),
        13 => return Ok(json!(world.try_read(&places[pick]))),
        14 => return Ok(json!(places[pick].overlaps(&places[0]))),
        15 => return Ok(json!(world.random())),
        16 => return Ok(json!(world.next_input())),
        17 => {
            let id = world.enqueue(2, Packet::Event(3, value));
            world.publish(2);
            return Ok(json!(id));
        }
        op => {
            let (parent, step) = match op {
                18 => (6, Step::Index(index)),
                19 => (1, Step::Key(index.into())),
                20 => (4, Step::Case((code % 2) as u32)),
                _ => (2, Step::Index(index)),
            };
            places.push(world.project(&places[parent], step)?);
            return Ok(json!(places.len()));
        }
    };
    Ok(json!(world.edit(&places[edit.0], &edit.1)?))
}
fn observe<S: TestWorld>(world: &S, places: &[Place]) -> Json {
    let values: Vec<_> = places
        .iter()
        .map(|place| json!(world.read(place)))
        .collect();
    let overlap: Vec<_> = places
        .iter()
        .flat_map(|left| places.iter().map(move |right| left.overlaps(right)))
        .collect();
    json!([
        world.frame(),
        values,
        overlap,
        world.packets().collect::<Vec<_>>(),
        world.events(3, 3).collect::<Vec<_>>()
    ])
}
fn run<S: TestWorld>(ops: &[u64], inject: usize) -> Vec<Json> {
    let (mut world, saved) = init::<S>();
    let before = observe(&world, &saved);
    world.begin();
    let mut scratch = saved.clone();
    let mut prefix = vec![];
    for (op, &code) in ops[..inject].iter().enumerate() {
        let result = step(&mut world, &mut scratch, code);
        prefix.push(json!([
            world.frame(),
            0,
            ["history<int>", op],
            result,
            observe(&world, &scratch)
        ]));
    }
    world.finish(true);
    assert_eq!(observe(&world, &saved), before);
    world.begin();
    let mut replay = saved;
    let mut trace = vec![];
    for (op, &code) in ops.iter().enumerate() {
        let result = step(&mut world, &mut replay, code);
        trace.push(json!([
            world.frame(),
            0,
            ["history<int>", op],
            result,
            observe(&world, &replay)
        ]));
    }
    assert_eq!(trace[..inject], prefix);
    world.finish(false);
    trace
}
#[test]
fn random_edits_and_fault_cuts() {
    for seed in 0..4 {
        let mut state = seed;
        let ops: Vec<_> = (0..40)
            .map(|_| {
                state = u64::wrapping_add(u64::wrapping_mul(state, 6364136223846793005), 1);
                state >> 24
            })
            .collect();
        let expected = run::<Oracle>(&ops, 0);
        for cut in 0..=ops.len() {
            assert_eq!(expected, run::<Fast>(&ops, cut));
            assert_eq!(expected, run::<Oracle>(&ops, cut));
        }
    }
}

fn invariants<S: TestWorld>() {
    let (mut world, places) = init::<S>();
    world.begin();
    let old = places[2].clone();
    let sibling = world.project(&places[1], Step::Key(3.into())).unwrap();
    let value = world
        .edit(&places[1], &Edit::Remove(2.into()))
        .unwrap()
        .unwrap();
    world.edit(&places[1], &Edit::Put(2.into(), value)).unwrap();
    let new = world.project(&places[1], Step::Key(2.into())).unwrap();
    assert!(!new.overlaps(&old));
    assert!(old.overlaps(&old));
    assert!(places[1].overlaps(&old));
    assert!(world.try_read(&old).is_none());
    assert_eq!(world.read(&sibling), Ok(array(&[11])));
    assert_eq!(
        world.project(&old, Step::Index(0)),
        Err(Fault::InvalidLocation)
    );
    world
        .edit(&places[0], &Edit::Write(world.read(&places[0]).unwrap()))
        .unwrap();
    assert_eq!(world.read(&places[6]), Ok(array(&[8, 9])));
    assert!(world.try_read(&places[7]).is_none());
    assert!(world.try_read(&places[5]).is_some());
    world.finish(true);
    assert!(world.try_read(&old).is_some());
}
#[test]
fn continuous_existence() {
    invariants::<Oracle>();
    invariants::<Fast>()
}

fn rows<S: Storage>(world: &World<S>, cursor: &Cursor) -> Vec<u64> {
    let mut cursor = cursor.clone();
    std::iter::from_fn(|| world.next_born(&mut cursor)).collect()
}
fn world_history<S: Storage>() {
    let mut world = World::<S>::default();
    for id in 0..3 {
        world.declare(Kind::Component(id), &decl(Layout::Word))
    }
    let query = Query {
        required: vec![0],
        without: vec![1],
        optional: vec![2],
    };
    world.begin();
    for _ in 0..68 {
        let born = world.spawn();
        world.install(born, 0, &Value::Word(born)).unwrap();
    }
    let mut cursor = world.open(&query);
    assert_eq!(world.row(&mut cursor).unwrap().born, 1);
    let place = world.place(world.component(2, 0).unwrap()).unwrap();
    let task = Continuation {
        session: "会话".into(),
        schemas: vec![ResumeKey {
            region: "任务".into(),
            point: "读".into(),
            execution: "函数内容".into(),
            lowering: "规则一".into(),
        }],
        payload: vec![1, 2],
        places: vec![place.clone()],
        cursors: vec![cursor.clone()],
    };
    let id = world.enqueue(1, Packet::Task(task.clone()));
    world.publish(1);
    world.finish(false);
    let copies = world.counts().0;
    world.begin();
    world.finish(false);
    assert_eq!(copies, world.counts().0);
    let mut branches = vec![];
    for rollback in [true, false] {
        world.begin();
        world.detach(2, 0).unwrap();
        let new = world.install(2, 0, &Value::Word(2)).unwrap();
        world.install(3, 1, &Value::Word(0)).unwrap();
        world.install(4, 2, &Value::Word(999)).unwrap();
        world.destroy(65).unwrap();
        let extra = world.spawn();
        world.install(extra, 0, &Value::Word(0)).unwrap();
        assert_eq!(world.resume(id, "会话", &[]), Err(Fault::ResumeMismatch));
        let recovered = world.resume(id, "会话", &task.schemas).unwrap();
        assert_eq!(
            world.read(&recovered.places[0]),
            Err(Fault::InvalidLocation)
        );
        let mut restored = recovered.cursors[0].clone();
        let row = world.row(&mut restored).unwrap();
        assert_eq!(row.born, 4);
        assert_eq!(row.optional, [Some(Value::Word(999))]);
        assert!(!rows(&world, &restored).contains(&extra));
        assert!(!rows(&world, &restored).contains(&65));
        let follow = world.open(&query);
        let builds = world.counts().1;
        world.open(&query);
        assert_eq!(builds, world.counts().1);
        let serial = world.enqueue(
            2,
            Packet::Action {
                due: 7,
                entry: 0,
                args: vec![],
            },
        );
        branches.push((
            new,
            extra,
            serial,
            world.random(),
            world.next_input(),
            rows(&world, &follow),
        ));
        world.finish(rollback);
        if rollback {
            assert_eq!(world.read(&place), Ok(Value::Word(2)));
            assert_eq!(rows(&world, &cursor).len(), 67);
            assert_eq!(world.packets().count(), 1)
        }
    }
    assert_eq!(branches[0], branches[1]);
}
#[test]
fn rollback_frozen_rows_and_continuations() {
    world_history::<Packed>();
    world_history::<Simple>()
}

#[test]
fn nested_copy_on_write() {
    let shape = Layout::Large(Box::new(Layout::Array(Box::new(Layout::Map(Box::new(
        Layout::Array(Box::new(Layout::Word)),
    ))))))
    .compile();
    let mut clock = 0;
    let original = Packed::make(
        &shape,
        &Value::Array(vec![Value::Map([(1.into(), array(&[12]))].into())]),
        &mut clock,
    );
    let mut changed = original.clone();
    let mut path = vec![];
    for step in [Step::Index(0), Step::Key(1.into()), Step::Index(0)] {
        path.push((step.clone(), original.witness(&path, step).unwrap()))
    }
    changed
        .edit(&path, &Edit::Write(Value::Word(13)), &mut clock)
        .unwrap();
    assert_eq!(original.read(&path), Ok(Value::Word(12)));
    assert_eq!(changed.read(&path), Ok(Value::Word(13)));
    assert!(!original.semantic_eq(&changed));
    assert_eq!(original.semantic_hash(), original.clone().semantic_hash());
}
