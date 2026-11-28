mod support;
use faux_runtime::*;
use serde_json::{Value as Json, json};
use support::TestWorld;

#[test]
fn scoped_local_rollback() {
    let mut world = Fast::default();
    world.declare(Kind::Local(1), &Declaration { base: Layout::Word, extensions: vec![] });
    let first = world.scoped_local(7, 11, 1, &Value::Word(11));
    let second = world.scoped_local(7, 12, 1, &Value::Word(12));
    let outer = world.scoped_local(8, 13, 1, &Value::Word(13));
    for rollback in [true, false] {
        world.begin();
        assert!(world.consume_local(8, &first).is_err());
        world.consume_local(7, &first).unwrap();
        assert_eq!(world.read(&second), Ok(Value::Word(12)));
        let temporary = world.scoped_local(7, 14, 1, &Value::Word(14));
        world.leave(7);
        assert!(world.read(&second).is_err());
        assert!(world.read(&temporary).is_err());
        world.finish(rollback);
        assert_eq!(world.read(&outer), Ok(Value::Word(13)));
        assert_eq!(world.read(&first).ok(), rollback.then_some(Value::Word(11)));
        assert_eq!(world.read(&second).ok(), rollback.then_some(Value::Word(12)));
    }
}

fn setup<S: TestWorld>() -> (S, Place, Cursor, Serial) {
    let mut world = S::default();
    for kind in [Kind::Component(1), Kind::Component(2), Kind::Local(1)] {
        world.declare(
            kind,
            &Declaration {
                base: Layout::Word,
                extensions: vec![],
            },
        )
    }
    world.begin();
    let born = world.spawn();
    let root = world.install(born, 1, &Value::Word(42)).unwrap();
    let place = world.place(root).unwrap();
    let cursor = world.open(&Query {
        required: vec![1],
        optional: vec![2],
        without: vec![],
    });
    let id = world.enqueue(
        9,
        Packet::Task(Continuation {
            session: "切点".into(),
            schemas: vec![],
            places: vec![place.clone()],
            cursors: vec![cursor.clone()],
            payload: vec![17],
        }),
    );
    world.publish(9);
    world.finish(false);
    (world, place, cursor, id)
}
fn inspect<S: TestWorld>(world: &mut S, place: &Place, cursor: &Cursor) -> Json {
    let all = world.open(&Query::default());
    let mut all = all;
    let mut live = vec![];
    while let Some(born) = world.next_born(&mut all) {
        let values: Vec<_> = [1, 2]
            .into_iter()
            .map(|id| {
                world
                    .component(born, id)
                    .and_then(|root| world.place(root))
                    .and_then(|p| world.read(&p))
            })
            .collect();
        live.push((born, values))
    }
    let mut cursor = cursor.clone();
    let mut rows = vec![];
    while let Some(row) = world.row(&mut cursor) {
        rows.push((row.born, row.optional))
    }
    let packets: Vec<_> = world
        .packets()
        .map(|(id, env)| (id, env.published, env.frame, env.segment))
        .collect();
    json!([
        world.frame(),
        live,
        rows,
        world.read(place),
        packets,
        world.events(8, 1).collect::<Vec<_>>()
    ])
}
fn perform<S: TestWorld>(
    world: &mut S,
    place: &Place,
    cursor: &mut Cursor,
    task: Serial,
    op: usize,
) -> Result<Json> {
    Ok(match op {
        0 => json!(world.place(world.component(1, 1)?)?.overlaps(place)),
        1 => json!(world.install(1, 2, &Value::Word(17))?),
        2 => json!(world.row(cursor).unwrap().optional),
        3 => json!(world.detach(1, 1)?),
        4 => json!(world.install(1, 1, &Value::Word(18))?),
        5 => json!(world.resume(task, "切点", &[])?.payload),
        6 => json!(world.spawn()),
        7 => json!(world.install(2, 1, &Value::Word(33))?),
        8 => json!(world.destroy(1)?),
        9 => json!(world.enqueue(7, Packet::Event(1, Value::Word(99)))),
        10 => {
            world.publish(7);
            json!(world.events(8, 1).collect::<Vec<_>>())
        }
        11 => json!(world.enqueue(
            7,
            Packet::Action {
                due: 3,
                entry: 2,
                args: vec![Value::Word(3)]
            }
        )),
        12 => json!(world.enqueue(7, Packet::Request(Value::Word(11)))),
        13 => json!([world.random(), world.next_input()]),
        14 => {
            let p = world.local(53, 1, &Value::Word(22));
            world.leave(53);
            json!(world.try_read(&p))
        }
        15 => json!(world.read(place)?),
        _ => unreachable!(),
    })
}
fn run<S: TestWorld>(cut: usize) -> Vec<Json> {
    let (mut world, place, cursor, task) = setup::<S>();
    let start = inspect(&mut world, &place, &cursor);
    let mut prefix = vec![];
    for length in [cut, 16] {
        world.begin();
        let mut active = cursor.clone();
        let mut log = vec![];
        for op in 0..length {
            let outcome = perform(&mut world, &place, &mut active, task, op);
            log.push(json!([
                world.frame(),
                0,
                ["世界/实例/补丁/层", op],
                outcome,
                inspect(&mut world, &place, &active)
            ]));
            if outcome.is_err() {
                break;
            }
        }
        world.finish(true);
        assert_eq!(start, inspect(&mut world, &place, &cursor));
        if length == 16 && !prefix.is_empty() {
            assert_eq!(prefix, log[..prefix.len()])
        }
        if length == 16 {
            return log;
        }
        prefix = log
    }
    unreachable!()
}
#[test]
fn cut_world_at_every_operation() {
    let expected = run::<Oracle>(0);
    for cut in 0..=16 {
        assert_eq!(run::<Oracle>(cut), expected);
        assert_eq!(run::<Fast>(cut), expected);
    }
}

#[test]
fn frozen_candidate_oracle() {
    let (mut world, _, _, _) = setup::<Fast>();
    let mut model = std::collections::BTreeMap::from([(1, (Some(1u64), false))]);
    let mut serial = 1;
    let mut seed = 222u64;
    let query = Query {
        required: vec![1],
        without: vec![2],
        optional: vec![],
    };
    let mut frozen = vec![];
    for _ in 0..200 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let born = (seed >> 32) % 20 + 1;
        match seed % 6 {
            0 => {
                let new = world.spawn();
                model.insert(new, (None, false));
            }
            1 | 2 => {
                if let Some((install, _)) = model.get_mut(&born) {
                    if install.is_some() {
                        world.detach(born, 1).unwrap();
                        *install = None
                    } else {
                        world.install(born, 1, &Value::Word(born)).unwrap();
                        serial += 1;
                        *install = Some(serial)
                    }
                }
            }
            3 => {
                if let Some((_, exclude)) = model.get_mut(&born) {
                    if *exclude {
                        world.detach(born, 2).unwrap()
                    } else {
                        world.install(born, 2, &Value::Word(0)).unwrap();
                        serial += 1
                    }
                    *exclude = !*exclude
                }
            }
            4 => {
                if model.remove(&born).is_some() {
                    world.destroy(born).unwrap()
                }
            }
            _ => {
                let rows: Vec<_> = model
                    .iter()
                    .filter_map(|(&born, &(stamp, exclude))| {
                        Some((born, stamp.filter(|_| !exclude)?))
                    })
                    .collect();
                frozen.push((world.open(&query), rows));
            }
        }
        for (cursor, rows) in &frozen {
            let mut cursor = cursor.clone();
            let actual: Vec<_> = std::iter::from_fn(|| world.next_born(&mut cursor)).collect();
            let expected: Vec<_> = rows
                .iter()
                .filter_map(|&(born, stamp)| {
                    (model.get(&born) == Some(&(Some(stamp), false))).then_some(born)
                })
                .collect();
            assert_eq!(actual, expected)
        }
    }
}
