use faux_runtime::*;
use std::collections::BTreeSet;

fn walk<S: Storage>(world: &mut World<S>, query: &Query) -> Vec<u64> {
    let mut cursor = world.open(query);
    let mut borns = vec![];
    while let Some(born) = world.next_born(&mut cursor) {
        borns.push(born);
    }
    borns
}

/// 稀疏查询按支点列枚举，稠密查询遍历全部存活实体；两种走法都要按出生顺序交出同样的命中项，
/// 包括整页实体销毁、槽位被新实体复用、排除项生效之后。
fn sparse_and_dense_scans_agree<S: Storage>() {
    let mut world = World::<S>::default();
    for id in 0..3 {
        world.declare(Kind::Component(id), &Declaration { base: Layout::Word, extensions: vec![] });
    }
    world.begin();
    let mut alive = BTreeSet::new();
    let (mut with_a, mut with_b, mut with_c) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for index in 0..400u64 {
        let born = world.spawn();
        alive.insert(born);
        world.install(born, 0, &Value::Word(born)).unwrap();
        with_a.insert(born);
        if index % 37 == 5 {
            world.install(born, 1, &Value::Word(born)).unwrap();
            with_b.insert(born);
        }
        if index % 74 == 5 {
            world.install(born, 2, &Value::Word(born)).unwrap();
            with_c.insert(born);
        }
    }
    // 销毁第二页的全部实体（含若干带 B 的），让列页被摘除，再生出新实体复用这些槽。
    for born in alive.iter().copied().filter(|born| (65..=128).contains(born)).collect::<Vec<_>>() {
        world.destroy(born).unwrap();
        alive.remove(&born);
    }
    for index in 0..80u64 {
        let born = world.spawn();
        alive.insert(born);
        world.install(born, 0, &Value::Word(born)).unwrap();
        with_a.insert(born);
        if index % 9 == 0 {
            world.install(born, 1, &Value::Word(born)).unwrap();
            with_b.insert(born);
        }
    }
    let expect = |required: &[&BTreeSet<u64>], without: &[&BTreeSet<u64>]| -> Vec<u64> {
        alive.iter().copied()
            .filter(|born| required.iter().all(|set| set.contains(born)))
            .filter(|born| without.iter().all(|set| !set.contains(born)))
            .collect()
    };
    let sparse = Query { required: vec![0, 1], without: vec![2], optional: vec![] };
    assert_eq!(walk(&mut world, &sparse), expect(&[&with_a, &with_b], &[&with_c]));
    let pivot_first = Query { required: vec![1, 0], without: vec![], optional: vec![] };
    assert_eq!(walk(&mut world, &pivot_first), expect(&[&with_a, &with_b], &[]));
    let dense = Query { required: vec![0], without: vec![], optional: vec![] };
    assert_eq!(walk(&mut world, &dense), expect(&[&with_a], &[]));
}

#[test]
fn sparse_and_dense_scans_agree_on_both_storages() {
    sparse_and_dense_scans_agree::<Packed>();
    sparse_and_dense_scans_agree::<Simple>();
}
