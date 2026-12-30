//! 与 formal/Faux/Evolution.lean 的零参计数器子集共用观察量。
//! 每次从真实编译出的版本开始，枚举采用前的短交错并逐项检查提交边界。
use faux::SourceFile;
use faux_exec::model::Fault;
use faux_pipeline::evolution::{Change, Error, Instance, Migration, Revision};
use serde_json::json;

const INITIAL: &str = "module counter : sim
var count: i32 = 0
fn amount() -> i32 { 1 }
fn tick() { count += amount() }
fn fail() { tick(); count += 2147483647 }
fn reject(value: i32) -> i32 { 1 / (value - value) }";

fn files(first: i32, second: i32) -> [SourceFile; 3] {
    let texts = [
        INITIAL.to_owned(),
        format!(
            "module extra : sim
            fn stride() -> i32 {{ {first} }}
            patch select on counter.amount {{ replace() {{ stride() }} }}"
        ),
        format!(
            "module change : sim
            patch amend on extra.stride {{ replace() {{ {second} }} }}"
        ),
    ];
    std::array::from_fn(|index| SourceFile {
        text: texts[index].clone(),
        path: format!("{index}.fox"),
        is_mod: index > 0,
    })
}

fn observe(instance: &Instance, version: &Revision, generation: u64, count: i32) {
    assert!(instance.revision().same_program(version));
    assert_eq!(instance.generation(), generation);
    assert_eq!(instance.value("counter::count"), Some(json!(count)));
}

// 两个零参函数的所有无环组合。独立沿调用边求值，超过两个函数仍未得到
// 字面量就是递归，留给递归预算测试。这个对照不依赖编译器的常量折叠。
fn increment(expr: &str, stride: &str, hop: &str) -> Option<i32> {
    let mut body = expr;
    for _ in 0..=2 {
        body = match body {
            "stride()" => stride,
            "hop()" => hop,
            number => return Some(number.parse().unwrap()),
        };
    }
    None
}

fn check_counter(
    base: &Revision,
    a: &Revision,
    b: &Revision,
    mut count: i32,
    first: i32,
    second: i32,
) -> [usize; 3] {
    let mut outcomes = [0; 3];
    let mut instance = Instance::new(base).unwrap();
    let mut tick = |i: &mut Instance, version: &Revision, generation, step: i32| {
        observe(i, version, generation, count);
        assert_eq!(i.invoke("counter::amount", &[]).unwrap(), json!(step));
        let result = i.call("counter::tick");
        let sum = i64::from(count) + i64::from(step);
        if let Ok(next) = i32::try_from(sum) {
            result.unwrap();
            count = next;
            outcomes[0] += 1;
        } else {
            assert!(matches!(result, Err(Error::Fault(e)) if e.kind == Fault::Overflow));
            outcomes[if sum < 0 { 1 } else { 2 }] += 1;
        }
        observe(i, version, generation, count);
    };
    let plan = instance.prepare(a).unwrap();
    tick(&mut instance, base, 0, 1);
    instance.adopt(&plan).unwrap();
    let plan = instance.prepare(b).unwrap();
    tick(&mut instance, a, 1, first);
    instance.adopt(&plan).unwrap();
    tick(&mut instance, b, 2, second);
    assert_eq!(instance.adopt(&plan), Err(Error::Stale));
    tick(&mut instance, b, 2, second);
    outcomes
}

#[test]
fn lexical_replacements_commit_only_representable_counter_values() {
    const NUMBERS: [&str; 5] = ["-2147483648", "-1", "0", "1", "2147483647"];
    const CALLS: [&str; 2] = ["stride()", "hop()"];
    let bodies = || NUMBERS.into_iter().chain(CALLS);
    let mut commits = 0;
    let mut underflows = 0;
    let mut overflows = 0;
    for start in NUMBERS {
        let mut source = files(0, 0);
        source[0].text = INITIAL.replace("count: i32 = 0", &format!("count: i32 = {start}"));
        let base = Revision::compile(&source[..1]).unwrap();
        for stride in bodies() {
            for hop in bodies() {
                if CALLS
                    .iter()
                    .any(|call| increment(call, stride, hop).is_none())
                {
                    continue;
                }
                for entry in CALLS {
                    source[1].text = format!(
                        "module extra : sim
                        fn stride() -> i32 {{ {stride} }}
                        fn hop() -> i32 {{ {hop} }}
                        patch select on counter.amount {{ replace() {{ {entry} }} }}"
                    );
                    let a = base
                        .derive(&Change::compile(&source[..2]).unwrap())
                        .unwrap();
                    let first = increment(entry, stride, hop).unwrap();
                    for (target, value, s, h) in NUMBERS.into_iter().flat_map(|value| {
                        [("stride", value, value, hop), ("hop", value, stride, value)]
                    }) {
                        source[2].text = format!(
                            "module change : sim
                            patch amend on extra.{target} {{ replace() {{ {value} }} }}"
                        );
                        let b = a.derive(&Change::compile(&source).unwrap()).unwrap();
                        let second = increment(entry, s, h).unwrap();
                        let [success, below, above] =
                            check_counter(&base, &a, &b, start.parse().unwrap(), first, second);
                        commits += success;
                        underflows += below;
                        overflows += above;
                    }
                }
            }
        }
    }
    assert_eq!((commits, underflows, overflows), (9892, 1516, 2592));
}

#[test]
fn accepted_changes_remain_addressable_and_require_their_exact_origin() {
    let mut accepted = 0;
    for x in [2, 4] {
        for y in [5, 7] {
            let source = files(x, y);
            let p = Revision::compile(&source[..1]).unwrap();
            let a = Change::compile(&source[..2]).unwrap();
            let b = Change::compile(&source).unwrap();
            let pa = p.derive(&a).unwrap();
            let pab = pa.derive(&b).unwrap();
            assert!(pab.same_program(&p.derive(&Change::compose(&source, 2).unwrap()).unwrap()));
            for (revision, expected) in [(&pa, x), (&pab, y)] {
                let mut instance = Instance::new(revision).unwrap();
                for id in ["counter::amount", "extra::stride"] {
                    assert_eq!(instance.invoke(id, &[]).unwrap(), expected);
                }
                accepted += 1;
            }
            assert!(matches!(pa.derive(&a), Err(Error::Conflict(_))));
            assert!(matches!(p.derive(&b), Err(Error::Conflict(_))));
            for alt in [2, 4] {
                let different = p
                    .derive(&Change::compile(&files(alt, y)[..2]).unwrap())
                    .unwrap();
                assert_eq!(different.derive(&b).is_ok(), alt == x);
            }
            for bad in [
                source[1].text.replace("stride() }", "missing() }"),
                source[1].text.replace("counter.amount", "counter.unknown"),
                source[1].text.replace("patch select", "patch stride"),
                source[1].text.replace("stride() }", "false }"),
            ] {
                let mut invalid = source.clone();
                invalid[1].text = bad;
                assert!(
                    matches!(Change::compile(&invalid[..2]), Err(Error::Conflict(_))),
                    "{}",
                    invalid[1].text
                );
            }
        }
    }
    assert_eq!(accepted, 8);
}

#[test]
fn all_short_counter_interleavings_preserve_the_latest_commit_and_work_version() {
    let mut outcomes = [0usize; 5];
    for x in [2, 4] {
        for y in [5, 7] {
            let source = files(x, y);
            let p = Revision::compile(&source[..1]).unwrap();
            let pa = p.derive(&Change::compile(&source[..2]).unwrap()).unwrap();
            let pab = pa.derive(&Change::compile(&source).unwrap()).unwrap();
            for (old, next, amount, changed) in [(&p, &pa, 1, x), (&pa, &pab, x, y)] {
                // 四个位分别代表异实例、ABA、活工作和迁移失败。
                for flags in 0..16 {
                    let (foreign, aba, active, failed) = (
                        flags & 1 != 0,
                        flags & 2 != 0,
                        flags & 4 != 0,
                        flags & 8 != 0,
                    );
                    for commits in 0..=2 {
                        for fault in [false, true] {
                            let mut i = Instance::new(old).unwrap();
                            let other = Instance::new(old).unwrap();
                            let migration = if failed {
                                Migration::default().convert(
                                    "counter::count",
                                    "counter::count",
                                    "counter::reject",
                                )
                            } else {
                                Migration::default()
                            };
                            let plan = if foreign { &other } else { &i }
                                .prepare_with(next, migration)
                                .unwrap();
                            if aba {
                                i.adopt(&i.prepare(next).unwrap()).unwrap();
                                i.adopt(&i.prepare_rollback(old, Migration::default()).unwrap())
                                    .unwrap();
                            }
                            let generation = if aba { 2 } else { 0 };
                            let work = active.then(|| i.begin("tick").unwrap());
                            let mut count = 0;
                            for _ in 0..commits {
                                i.call("counter::tick").unwrap();
                                count += amount;
                                observe(&i, old, generation, count);
                            }
                            let result = i.adopt(&plan);
                            let mut expected = (old, generation);
                            let outcome = if foreign {
                                assert_eq!(result, Err(Error::Invalid));
                                0
                            } else if aba {
                                assert_eq!(result, Err(Error::Stale));
                                1
                            } else if active {
                                assert!(matches!(result, Err(Error::Blocked(_))));
                                2
                            } else if failed {
                                assert!(matches!(result, Err(Error::Failed(_))), "{result:?}");
                                3
                            } else {
                                result.unwrap();
                                expected = (next, generation + 1);
                                4
                            };
                            outcomes[outcome] += 1;
                            observe(&i, expected.0, expected.1, count);
                            observe(&other, old, 0, 0);
                            let entry = if fault {
                                "counter::fail"
                            } else {
                                "counter::tick"
                            };
                            let result = if let Some(w) = work {
                                assert!(w.revision().same_program(old));
                                assert_eq!(w.generation(), generation);
                                i.resume(&w, entry, &[]).map(drop)
                            } else {
                                i.call(entry)
                            };
                            if fault {
                                assert!(
                                    matches!(result,Err(Error::Fault(ref e)) if e.kind==Fault::Overflow),
                                    "{result:?}"
                                );
                            } else {
                                result.unwrap();
                                count += if outcome == 4 { changed } else { amount };
                            }
                            observe(&i, expected.0, expected.1, count);
                            if active && !foreign && !aba && !failed {
                                i.adopt(&plan).unwrap();
                                observe(&i, next, generation + 1, count);
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(outcomes, [384, 192, 96, 48, 48]);
}
