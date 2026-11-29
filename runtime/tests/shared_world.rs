use faux_runtime::*;

fn point(word: u64) -> Value { Value::Record([(1, Value::Word(word))].into()) }

#[test]
fn resource_word_plan_checks_layout_and_shares_page_undo() {
    let declaration = Declaration {
        base: Layout::Record(vec![(10, Layout::Array(Box::new(Layout::Word))),
            (20, Layout::Word), (30, Layout::Record(vec![(1, Layout::Word)]))]),
        extensions: vec![(40, Layout::Word, Value::Word(40))],
    };
    let initial = Value::Record([(10, Value::Array(vec![Value::Word(9)])),
        (20, Value::Word(20)), (30, point(30))].into());
    let mut world = Fast::default();
    world.declare(Kind::Resource(7), &declaration);
    let scalar = world.link_resource_word(7, &[20]).unwrap();
    let nested = world.link_resource_word(7, &[30, 1]).unwrap();
    let side = world.link_resource_word(7, &[40]).unwrap();
    assert!(world.link_resource_word(7, &[10]).is_err());
    assert!(world.link_resource_word(7, &[10, 1]).is_err());
    assert_eq!(world.store_resource_word(&scalar, 0), Err(Fault::InvalidLocation));
    let root = world.resource(7, &initial);
    let scalar_place = world.project(&root, Step::Field(20)).unwrap();
    let array = world.project(&root, Step::Field(10)).unwrap();
    let element = world.project(&array, Step::Index(0)).unwrap();
    let side_place = world.project(&root, Step::Field(40)).unwrap();
    let mut other = Fast::default();
    other.declare(Kind::Resource(7), &declaration);
    other.resource(7, &initial);
    other.begin();
    assert_eq!(other.store_resource_word(&scalar, 90), Err(Fault::InvalidLocation));
    assert_eq!(other.counts().0, 0);
    other.finish(true);

    world.begin();
    world.edit(&scalar_place, &Edit::Write(Value::Word(21))).unwrap();
    world.store_resource_word(&scalar, 22).unwrap();
    world.store_resource_word(&nested, 31).unwrap();
    assert_eq!(world.counts().0, 1);
    world.store_resource_word(&side, 41).unwrap();
    assert_eq!(world.counts().0, 2);
    assert_eq!(world.load_place_word(&element), Ok(9));
    assert_eq!(world.load_place_word(&scalar_place), Ok(22));
    assert_eq!(world.load_place_word(&side_place), Ok(41));
    world.finish(true);
    assert_eq!(world.load_place_word(&scalar_place), Ok(20));
    assert_eq!(world.load_place_word(&side_place), Ok(40));
    assert_eq!(world.load_place_word(&element), Ok(9));
    world.begin();
    world.store_resource_word(&nested, 32).unwrap();
    world.finish(false);
    let record = world.project(&root, Step::Field(30)).unwrap();
    assert_eq!(world.read(&record), Ok(point(32)));
}

#[test]
fn linked_map_batch_preserves_witness_order_and_local_lifetime() {
    let setup = || {
        let mut world = Fast::default();
        world.declare(Kind::Local(7), &Declaration {
            base: Layout::Record(vec![(2, Layout::Word), (3, Layout::OrderedMap(Box::new(Layout::Word)))]),
            extensions: vec![],
        });
        let root = world.local(1, 7, &Value::Record([(2, Value::Word(999)),
            (3, Value::Map([(1.into(), Value::Word(10))].into()))].into()));
        let map = world.project(&root, Step::Field(3)).unwrap();
        (world, map)
    };
    let (mut world, map) = setup();
    let (mut reference, expected) = setup();
    let plan = world.link_word_map(Kind::Local(7), &[3]).unwrap();
    assert!(world.link_word_map(Kind::Local(7), &[2]).is_err());
    let one = world.project(&map, Step::Key(1.into())).unwrap();
    let input = [(2.into(), 20), (1.into(), 11), (2.into(), 21), (3.into(), 30)];
    let copies = world.counts().0;
    world.begin();
    reference.begin();
    assert_eq!(reference.put_map_words(expected.root, &plan, &input), Err(Fault::InvalidLocation));
    assert_eq!(reference.counts().0, copies);
    assert_eq!(world.put_map_words(Root::Local(2, 7), &plan, &input), Err(Fault::InvalidLocation));
    assert_eq!(world.put_map_words(Root::Local(2, 7), &plan, &[]), Ok(()));
    assert_eq!(world.counts().0, copies);
    world.put_map_words(map.root, &plan, &input).unwrap();
    for (key, word) in input {
        reference.edit(&expected, &Edit::Put(key, Value::Word(word))).unwrap();
    }
    for key in 1..=3 {
        assert_eq!(world.project(&map, Step::Key(key.into())), reference.project(&expected, Step::Key(key.into())));
    }
    assert_eq!(world.read(&map), reference.read(&expected));
    assert_eq!(world.load_place_word(&one), Ok(11));
    world.with_word_map_plan_mut(map.root, &plan, |mut window| {
        assert_eq!(window.with_entry_mut(&4.into(), |_| ()), Err(Fault::InvalidLocation));
        window.with_entry_mut(&1.into(), |word| *word += 1).unwrap();
        assert_eq!(window.remove(&1.into()), Some(12));
        window.put(1.into(), 13);
    }).unwrap();
    assert_eq!(world.with_word_map_entry_mut(&one, |_| ()), Err(Fault::InvalidLocation));
    let current = world.project(&map, Step::Key(1.into())).unwrap();
    world.with_word_map_entry_mut(&current, |word| *word += 1).unwrap();
    assert_eq!(world.load_place_word(&current), Ok(14));
    assert_eq!(world.counts().0, copies + 1);
    world.finish(true);
    assert_eq!(world.load_place_word(&one), Ok(10));
    assert_eq!(world.load_place_word(&current), Err(Fault::InvalidLocation));
    world.leave(1);
    assert_eq!(world.put_map_words(map.root, &plan, &[(4.into(), 40)]), Err(Fault::InvalidLocation));
}

#[test]
fn word_store_checks_container_witnesses_before_page_backup() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(1), &Declaration {
        base: Layout::Map(Box::new(Layout::Array(Box::new(Layout::Sum(vec![(1, Layout::Word)]))))),
        extensions: vec![],
    });
    let map = world.resource(1, &Value::Map([(7.into(), Value::Array(vec![Value::Case(1, Box::new(Value::Word(10)))]))].into()));
    let array = world.project(&map, Step::Key(7.into())).unwrap();
    let element = world.project(&array, Step::Index(0)).unwrap();
    let word = world.project(&element, Step::Case(1)).unwrap();
    let mut stale = word.clone();
    stale.path[1].1.1 += 1;

    world.begin();
    let copies = world.counts().0;
    assert_eq!(world.store_place_word(&stale, 20), Err(Fault::InvalidLocation));
    assert_eq!(world.store_place_word(&array, 20), Err(Fault::InvalidLocation));
    assert_eq!(world.counts().0, copies);
    world.store_place_word(&word, 20).unwrap();
    world.store_place_word(&word, 30).unwrap();
    assert_eq!(world.counts().0, copies + 1);
    assert_eq!(world.load_place_word(&word), Ok(30));
    world.finish(true);
    assert_eq!(world.load_place_word(&word), Ok(10));
}

#[test]
fn word_map_window_matches_ordered_edits_and_rollback() {
    let setup = || {
        let mut world = Fast::default();
        world.declare(Kind::Resource(2), &Declaration {
            base: Layout::Array(Box::new(Layout::OrderedMap(Box::new(Layout::Word)))),
            extensions: vec![],
        });
        world.resource(2, &Value::Array(vec![Value::Map([(1.into(), Value::Word(10)), (2.into(), Value::Word(20))].into())]));
        world
    };
    let (mut world, mut reference) = (setup(), setup());
    let root = world.place(Root::Resource(2)).unwrap();
    let map = world.project(&root, Step::Index(0)).unwrap();
    let one = world.project(&map, Step::Key(1.into())).unwrap();
    let two = world.project(&map, Step::Key(2.into())).unwrap();
    let mut stale = map.clone();
    stale.path[0].1.1 += 1;

    world.begin();
    reference.begin();
    let copies = world.counts().0;
    assert_eq!(world.with_word_map_mut(&stale, |_| panic!("失效映射进入回调")), Err(Fault::InvalidLocation));
    assert_eq!(world.counts().0, copies);
    let result = world.with_word_map_mut(&map, |mut window| {
        window.put(2.into(), 200);
        assert_eq!(window.remove(&1.into()), Some(10));
        assert_eq!(window.remove(&1.into()), None);
        window.put(1.into(), 100);
        window.put(3.into(), 300);
        Err::<(), _>(Fault::InvalidLocation)
    });
    assert_eq!(result, Ok(Err(Fault::InvalidLocation)));
    for edit in [Edit::Put(2.into(), Value::Word(200)), Edit::Remove(1.into()),
        Edit::Put(1.into(), Value::Word(100)), Edit::Put(3.into(), Value::Word(300))] {
        reference.edit(&map, &edit).unwrap();
    }
    assert_eq!(world.counts().0, copies + 1);
    assert_eq!(world.read(&map), reference.read(&map));
    assert_eq!(world.load_place_word(&one), Err(Fault::InvalidLocation));
    assert_eq!(world.load_place_word(&two), Ok(200));
    for key in 1..=3 {
        assert_eq!(world.project(&map, Step::Key(key.into())), reference.project(&map, Step::Key(key.into())));
    }
    let three = world.project(&map, Step::Key(3.into())).unwrap();
    world.finish(true);
    assert_eq!(world.load_place_word(&one), Ok(10));
    assert_eq!(world.load_place_word(&two), Ok(20));
    assert_eq!(world.load_place_word(&three), Err(Fault::InvalidLocation));
}

#[test]
fn root_word_map_window_rolls_back_duplicate_keys_and_replacement() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(5), &Declaration {
        base: Layout::Map(Box::new(Layout::Word)), extensions: vec![],
    });
    let key = Key::unsigned(0x1234_5678_9abc_def0);
    let initial = Value::Map([(key.clone(), Value::Word(1))].into());
    let map = world.resource(5, &initial);
    let old = world.project(&map, Step::Key(key.clone())).unwrap();

    world.begin();
    let copies = world.counts().0;
    world.with_word_map_mut(&map, |mut window| {
        window.put_all(&[(key.clone(), 2), (key.clone(), 3)]);
    }).unwrap();
    assert_eq!(world.load_place_word(&old), Ok(3));
    assert_eq!(world.counts().0, copies + 1);
    world.edit(&map, &Edit::Write(initial.clone())).unwrap();
    assert_eq!(world.store_place_word(&old, 4), Err(Fault::InvalidLocation));
    world.finish(true);
    assert_eq!(world.load_place_word(&old), Ok(1));
    assert_eq!(world.read(&map), Ok(initial));
}

#[test]
fn empty_word_map_batch_preserves_mixed_key_witness_order() {
    let initial = Value::Map(Default::default());
    let setup = || {
        let mut world = Fast::default();
        world.declare(Kind::Local(5), &Declaration {
            base: Layout::Map(Box::new(Layout::Word)), extensions: vec![],
        });
        let map = world.local(1, 5, &initial);
        (world, map)
    };
    let (mut batch, map) = setup();
    let (mut sequential, sequential_map) = setup();
    let integer = Key::Int(7);
    let encoded = Key::unsigned(7);
    let entries = [(integer.clone(), 1), (encoded.clone(), 2), (integer.clone(), 3)];

    batch.begin();
    sequential.begin();
    batch.with_word_map_mut(&map, |mut window| window.put_all(&entries)).unwrap();
    for (key, word) in &entries {
        sequential.edit(&sequential_map, &Edit::Put(key.clone(), Value::Word(*word))).unwrap();
    }
    assert_eq!(batch.read(&map), sequential.read(&sequential_map));
    for key in [integer, encoded] {
        let step = Step::Key(key);
        assert_eq!(batch.project(&map, step.clone()).unwrap(), sequential.project(&sequential_map, step).unwrap());
    }
    batch.finish(true);
    assert_eq!(batch.read(&map), Ok(initial));
}

#[test]
fn scalar_map_reuses_slots_without_reusing_witnesses() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(5), &Declaration {
        base: Layout::OrderedMap(Box::new(Layout::Word)), extensions: vec![],
    });
    let old_key = Key::Int(7);
    let new_key = Key::text("不同键");
    let other_key = Key::unsigned(u64::MAX);
    let initial = Value::Map([(old_key.clone(), Value::Word(1)), (other_key.clone(), Value::Word(2))].into());
    let map = world.resource(5, &initial);
    let old = world.project(&map, Step::Key(old_key.clone())).unwrap();
    let other = world.project(&map, Step::Key(other_key)).unwrap();
    let snapshot = world.snapshot(&map).unwrap();

    world.begin();
    assert_eq!(world.edit(&map, &Edit::Remove(old_key.clone())), Ok(Some(Value::Word(1))));
    world.with_word_map_mut(&map, |mut window| window.put(new_key.clone(), 3)).unwrap();
    let new = world.project(&map, Step::Key(new_key)).unwrap();
    assert_ne!(old.path[0].1.1, new.path[0].1.1);
    assert_eq!(world.store_place_word(&old, 4), Err(Fault::InvalidLocation));
    world.store_place_word(&new, 5).unwrap();
    assert_eq!(world.load_place_word(&other), Ok(2));
    assert_eq!(world.load_place_word(&new), Ok(5));
    assert_eq!(snapshot.value(), initial);
    world.finish(true);
    assert_eq!(world.read(&map), Ok(initial));
    assert_eq!(world.load_place_word(&old), Ok(1));
    assert_eq!(world.load_place_word(&new), Err(Fault::InvalidLocation));
}

#[test]
fn protected_root_map_word_write_keeps_witnesses_and_snapshots() {
    let mut world = Fast::default();
    world.declare(Kind::Local(5), &Declaration {
        base: Layout::Map(Box::new(Layout::Word)), extensions: vec![],
    });
    let key = Key::Int(7);
    let initial = Value::Map([(key.clone(), Value::Word(1))].into());
    let map = world.local(1, 5, &initial);
    let entry = world.project(&map, Step::Key(key.clone())).unwrap();
    let mut stale = entry.clone();
    stale.path[0].1.1 += 1;

    world.begin();
    let before = world.counts().0;
    assert_eq!(world.store_place_word(&stale, 2), Err(Fault::InvalidLocation));
    assert_eq!(world.counts().0, before);
    world.store_place_word(&entry, 2).unwrap();
    let snapshot = world.snapshot(&map).unwrap();
    let mut missing = entry.clone();
    missing.root = Root::Local(63, 5);
    assert_eq!(world.with_word_map_entry_mut(&missing, |_| panic!("空行进入回调")), Err(Fault::InvalidLocation));
    assert_eq!(world.store_place_word(&stale, 3), Err(Fault::InvalidLocation));
    world.with_word_map_entry_mut(&entry, |word| *word += 1).unwrap();
    assert_eq!(world.load_place_word(&entry), Ok(3));
    assert_eq!(snapshot.map_word(7), Ok(2));
    assert_eq!(world.counts().0, before + 1);
    world.finish(true);
    assert_eq!(world.load_place_word(&entry), Ok(1));
}

#[test]
fn map_indexes_preserve_key_identity_and_order() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(5), &Declaration {
        base: Layout::OrderedMap(Box::new(Layout::Word)), extensions: vec![],
    });
    let int = Key::Int(7);
    let number = Key::unsigned(7);
    let text = Key::text("文本");
    let map = world.resource(5, &Value::Map(Default::default()));
    let plan = world.link_word_map(Kind::Resource(5), &[]).unwrap();
    let mut keys = vec![int.clone(), number.clone(), text.clone()];
    keys.sort_unstable();

    world.put_map_words(map.root, &plan, &[(text.clone(), 3), (int.clone(), 1), (number.clone(), 2)]).unwrap();
    let frozen = world.snapshot(&map).unwrap();
    let int_place = world.project(&map, Step::Key(int.clone())).unwrap();
    let number_place = world.project(&map, Step::Key(number.clone())).unwrap();
    assert_eq!(frozen.ordered_keys(), keys);
    assert_eq!(frozen.map_word(7), Ok(1));
    assert_eq!(frozen.map_number(7), Ok(2));

    world.begin();
    world.with_word_map_mut(&map, |mut window| {
        assert_eq!(window.remove(&int), Some(1));
        window.with_entry_mut(&number, |word| *word += 8).unwrap();
        window.put(int.clone(), 4);
        assert_eq!(window.remove(&text), Some(3));
    }).unwrap();
    assert_eq!(world.collection_len(&map), Ok(2));
    assert_eq!(world.has_key(&map, &text), Ok(false));
    assert_eq!(world.load_place_word(&int_place), Err(Fault::InvalidLocation));
    assert_eq!(world.load_place_word(&number_place), Ok(10));
    assert_eq!(frozen.ordered_keys(), keys);
    assert_eq!(frozen.map_number(7), Ok(2));
    world.finish(true);

    assert_eq!(world.read(&map), Ok(frozen.value()));
    assert_eq!(world.load_place_word(&int_place), Ok(1));
    assert_eq!(world.load_place_word(&number_place), Ok(2));
}

#[test]
fn install_plan_resolves_offsets_and_preserves_install_serials() {
    let declaration = Declaration {
        base: Layout::Record(vec![(5, Layout::Word), (1, Layout::Record(vec![(9, Layout::Word)]))]),
        extensions: vec![],
    };
    let mut world = Fast::default();
    world.declare(Kind::Component(2), &declaration);
    let plan = world.link_install(2).unwrap();
    assert_eq!((plan.width(), plan.field_offset(&[5]), plan.field_offset(&[1, 9])), (2, Ok(0), Ok(1)));
    assert_eq!(plan.field_offset(&[1]), Err(Fault::InvalidLocation));
    let born = world.spawn();
    let mut other = Fast::default();
    other.declare(Kind::Component(2), &declaration);
    let other_born = other.spawn();
    assert_eq!(other.install_words(other_born, &plan, &[8, 2]), Err(Fault::InvalidLocation));
    world.begin();
    assert_eq!(world.install_words(born, &plan, &[8]), Err(Fault::InvalidLocation));
    let root = world.install_words(born, &plan, &[8, 2]).unwrap();
    assert_eq!(world.install_words(born, &plan, &[9, 3]), Err(Fault::AlreadyInstalled));
    let span = world.link_field_span(2, &[1, 9]).unwrap();
    assert_eq!(world.row_words(root, &span).unwrap(), &[2]);
    world.finish(true);
    assert_eq!(world.component(born, 2), Err(Fault::InvalidLocation));
    assert_eq!(world.install_words(born, &plan, &[8, 2]), Ok(root));
    world.destroy_root(root).unwrap();
    assert_eq!(world.install_words(born, &plan, &[8, 2]), Err(Fault::InvalidLocation));
}

#[test]
fn direct_install_fills_recycled_rows_and_preserves_rollback() {
    let declaration = Declaration {
        base: Layout::Record(vec![(3, Layout::Word), (4, Layout::Word)]), extensions: vec![],
    };
    let mut world = Fast::default();
    world.declare(Kind::Component(2), &declaration);
    let first = world.spawn();
    let second = world.spawn();
    let third = world.spawn();
    let plan = world.link_install(2).unwrap();
    let first_root = world.install_words(first, &plan, &[3, 4]).unwrap();
    let second_root = world.install_words(second, &plan, &[5, 6]).unwrap();
    let span = world.link_field_span(2, &[]).unwrap();

    world.begin();
    assert_eq!(world.install_words_with(first, &plan, |_| panic!("重复安装不应调用回调")), Err(Fault::AlreadyInstalled));
    assert_eq!(world.install_words_with(u64::MAX, &plan, |_| panic!("无效实体不应调用回调")), Err(Fault::InvalidLocation));
    let before = world.counts().0;
    let third_root = world.install_words_with(third, &plan, |row| {
        row[0] = 7;
        row[1] = 8;
    }).unwrap();
    assert_eq!(world.counts().0, before + 1);
    world.destroy_root(second_root).unwrap();
    assert_eq!(world.counts().0, before + 1);
    assert_eq!(world.row_words(third_root, &span), Ok([7, 8].as_slice()));
    assert_eq!(world.row_words(second_root, &span), Err(Fault::InvalidLocation));
    world.finish(true);

    assert_eq!(world.row_words(first_root, &span), Ok([3, 4].as_slice()));
    assert_eq!(world.row_words(second_root, &span), Ok([5, 6].as_slice()));
    assert_eq!(world.row_words(third_root, &span), Err(Fault::InvalidLocation));
}

#[test]
fn recycled_flat_page_preserves_witnesses_and_first_backup() {
    let mut world = Fast::default();
    world.declare(Kind::Component(2), &Declaration {
        base: Layout::Record(vec![(1, Layout::Word)]), extensions: vec![],
    });
    let plan = world.link_install(2).unwrap();
    let field = world.link_field_span(2, &[1]).unwrap();
    let first = world.spawn();
    let second = (0..64).map(|_| world.spawn()).last().unwrap();

    let old = world.install_words(first, &plan, &[11]).unwrap();
    world.begin();
    world.detach_root(old).unwrap();
    world.finish(false);

    world.begin();
    let moved = world.install_words(second, &plan, &[22]).unwrap();
    assert_eq!(world.row_words(old, &field), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(moved, &field).unwrap(), &[22]);
    world.finish(true);
    assert_eq!(world.row_words(moved, &field), Err(Fault::InvalidLocation));

    let live = world.install_words(first, &plan, &[33]).unwrap();
    assert_eq!(world.row_words(old, &field), Err(Fault::InvalidLocation));
    world.begin();
    world.detach_root(live).unwrap();
    let replacement = world.install_words(first, &plan, &[44]).unwrap();
    world.finish(true);
    assert_eq!(world.row_words(replacement, &field), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(live, &field).unwrap(), &[33]);
}

#[test]
fn witnessed_destruction_restores_sides_and_other_components() {
    let mut world = Fast::default();
    world.declare(Kind::Component(0), &Declaration {
        base: Layout::Record(vec![(1, Layout::Word)]),
        extensions: vec![(2, Layout::Word, Value::Word(13))],
    });
    world.declare(Kind::Component(1), &Declaration { base: Layout::Word, extensions: vec![] });
    assert!(world.link_install(0).is_err());
    let born = world.spawn();
    let stale = world.install(born, 0, &point(5)).unwrap();
    world.detach_root(stale).unwrap();
    let root = world.install(born, 0, &point(7)).unwrap();
    let other = world.install(born, 1, &Value::Word(11)).unwrap();
    let side = world.project(&world.place(root).unwrap(), Step::Field(2)).unwrap();
    world.begin();
    let copies = world.counts().0;
    assert_eq!(world.destroy_root(stale), Err(Fault::InvalidLocation));
    assert_eq!(world.detach_root(stale), Err(Fault::InvalidLocation));
    assert_eq!(world.counts().0, copies);
    world.destroy_root(root).unwrap();
    assert!(world.entity_slot(born).is_err());
    assert!(world.place(other).is_err());
    assert_eq!(world.read(&side), Err(Fault::InvalidLocation));
    world.finish(true);
    assert_eq!(world.component(born, 0), Ok(root));
    assert_eq!(world.component(born, 1), Ok(other));
    assert_eq!(world.read(&side), Ok(Value::Word(13)));
}

#[test]
fn element_page_checks_the_parent_and_element_before_backup() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(0), &Declaration {
        base: Layout::Array(Box::new(Layout::Array(Box::new(Layout::Word)))), extensions: vec![],
    });
    let values = Value::Array((0..66).map(Value::Word).collect());
    let outer = world.resource(0, &Value::Array(vec![values.clone()]));
    let array = world.project(&outer, Step::Index(0)).unwrap();
    let element = world.project(&array, Step::Index(65)).unwrap();
    let read = |world: &Fast| world.with_array_element_page(&element, |page, row| {
        (page.first, row, page.backup, page.words[row * page.width])
    });
    assert_eq!(read(&world), Ok((64, 1, ArrayBackup::OutsideFrame, 65)));
    world.begin();
    let before = world.counts().0;
    assert_eq!(read(&world), Ok((64, 1, ArrayBackup::Pending, 65)));
    for (step, witness) in [
        (Step::Index(-1), element.path[1].1),
        (Step::Index(66), element.path[1].1),
        (Step::Index(65), (0, element.path[1].1.1)),
        (Step::Index(65), (element.path[1].1.0, 0)),
    ] {
        let mut invalid = element.clone();
        invalid.path[1] = (step, witness);
        assert_eq!(world.with_array_element_page(&invalid, |_, _| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
        assert_eq!(world.with_array_element_page_mut(&invalid, |_, _| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    }
    let mut invalid_parent = element.clone();
    invalid_parent.path[0].1.1 = 0;
    assert_eq!(world.with_array_element_page(&invalid_parent, |_, _| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.with_array_element_page_mut(&invalid_parent, |_, _| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.counts().0, before);
    world.with_array_element_page_mut(&element, |page, row| {
        assert_eq!((page.first, row, page.backup), (64, 1, ArrayBackup::Protected));
        assert_eq!(page.words[row * page.width], 65);
        page.words[row * page.width] = 999;
    }).unwrap();
    assert_eq!(world.counts().0, before + 1);
    assert_eq!(read(&world), Ok((64, 1, ArrayBackup::Protected, 999)));
    assert_eq!(world.read(&element), Ok(Value::Word(999)));
    world.finish(true);
    assert_eq!(read(&world), Ok((64, 1, ArrayBackup::OutsideFrame, 65)));
    assert_eq!(world.read(&element), Ok(Value::Word(65)));
}

#[test]
fn array_page_writes_share_the_world_checkpoint() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(0), &Declaration {
        base: Layout::Array(Box::new(Layout::Record(vec![(1, Layout::Word), (2, Layout::Word)]))),
        extensions: vec![],
    });
    let values = Value::Array((0..65).map(|word|
        Value::Record([(1, Value::Word(word)), (2, Value::Word(100))].into())).collect());
    let array = world.resource(0, &values);
    let element = world.project(&array, Step::Index(64)).unwrap();
    let field = world.project(&element, Step::Field(2)).unwrap();
    world.with_array_page(&array, 0, |page| {
        assert_eq!(page.backup, ArrayBackup::OutsideFrame);
        assert_eq!((page.first, page.width, page.witnesses.len(), page.words.len()), (0, 2, 64, 128));
    }).unwrap();
    world.begin();
    let before = world.counts().0;
    world.with_array_page(&array, 1, |page| assert_eq!(page.backup, ArrayBackup::Pending)).unwrap();
    assert_eq!(world.with_array_page_mut(&array, 2, |_| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.counts().0, before);
    world.with_array_page_mut(&array, 1, |page| {
        assert_eq!((page.first, page.width, page.words.len()), (64, 2, 2));
        assert_eq!((page.epoch, page.witnesses[0]), element.path[0].1);
        assert_eq!(page.backup, ArrayBackup::Protected);
        page.words[1] = 1234;
    }).unwrap();
    assert_eq!(world.load_place_word(&field), Ok(1234));
    world.with_array_page_mut(&array, 0, |page| page.words[0] = 999).unwrap();
    assert_eq!(world.counts().0, before + 1);
    world.finish(true);
    assert_eq!(world.read(&array), Ok(values));
    assert_eq!(world.load_place_word(&field), Ok(100));
}

#[test]
fn array_page_checks_nested_witness_and_reacquires_after_edit() {
    let mut world = Fast::default();
    let array_layout = Layout::Array(Box::new(Layout::Word));
    world.declare(Kind::Resource(0), &Declaration {
        base: Layout::Array(Box::new(Layout::Large(Box::new(Layout::Record(vec![(1, array_layout)]))))),
        extensions: vec![],
    });
    let row = Value::Record([(1, Value::Array(vec![Value::Word(10)]))].into());
    let outer = world.resource(0, &Value::Array(vec![row.clone()]));
    let element = world.project(&outer, Step::Index(0)).unwrap();
    let array = world.project(&element, Step::Field(1)).unwrap();
    world.begin();
    world.with_array_page_mut(&array, 0, |page| page.words[0] = 20).unwrap();
    world.edit(&outer, &Edit::Insert(0, row)).unwrap();
    assert_eq!(world.with_array_page_mut(&array, 0, |_| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    let current = world.project(&outer, Step::Index(1)).unwrap();
    let current = world.project(&current, Step::Field(1)).unwrap();
    assert_eq!(world.with_array_page(&current, 0, |page| page.words[0]), Ok(20));
    world.finish(true);
    assert_eq!(world.with_array_page(&array, 0, |page| page.words[0]), Ok(10));
}

#[test]
fn array_page_rejects_elements_with_heap_handles() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(0), &Declaration {
        base: Layout::Array(Box::new(Layout::Array(Box::new(Layout::Word)))), extensions: vec![],
    });
    let array = world.resource(0, &Value::Array(vec![Value::Array(vec![Value::Word(1)])]));
    world.begin();
    let before = world.counts().0;
    assert_eq!(world.with_array_page(&array, 0, |_| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.with_array_page_mut(&array, 0, |_| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.counts().0, before);
    world.finish(true);
}

#[test]
fn linked_domains_are_dense_and_independent() {
    let ids = RuntimeIds {
        components: ["mod.B", "base.A", "mod.B"].map(str::to_owned).into_iter().collect(),
        entries: ["base.items/sand".into()].into_iter().collect(), ..Default::default()
    };
    assert_eq!(ids.components.resolve("base.A"), Some(0));
    assert_eq!(ids.components.identity(1), Some("mod.B"));
    assert_eq!(ids.entries.resolve("base.items/sand"), Some(0));
    assert_eq!(ids.entries.resolve("base.A"), None);
}

#[test]
fn contiguous_borrow_keeps_paged_witnesses() {
    let mut clock = 0;
    let ty = Layout::Array(Box::new(Layout::Word)).compile();
    let mut array = Packed::make(&ty, &Value::Array((0..70).map(Value::Word).collect()), &mut clock);
    let step = Step::Index(65);
    let path = [(step.clone(), array.witness(&[], step).unwrap())];
    let snapshot = array.clone();
    array.array_words_mut()[65] = 12;
    assert_eq!(array.read(&path), Ok(Value::Word(12)));
    assert_eq!(snapshot.read(&path), Ok(Value::Word(65)));
    array.edit(&[], &Edit::Erase(64), &mut clock).unwrap();
    assert_eq!(array.read(&path), Err(Fault::InvalidLocation));
}

#[test]
fn array_page_does_not_repage_the_legacy_contiguous_borrow() {
    let mut world = Fast::default();
    world.declare(Kind::Resource(0), &Declaration {
        base: Layout::Array(Box::new(Layout::Word)), extensions: vec![],
    });
    let array = world.resource(0, &Value::Array(vec![Value::Word(1)]));
    let element = world.project(&array, Step::Index(0)).unwrap();
    world.direct(array.root, None).unwrap().array_words_mut()[0] = 2;
    assert_eq!(world.with_array_page(&array, 0, |_| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.with_array_page_mut(&array, 0, |_| unreachable!()), Err::<(), _>(Fault::InvalidLocation));
    assert_eq!(world.read(&element), Ok(Value::Word(2)));
}

#[test]
fn shared_edits_across_record_pages() {
    let mut world = Fast::default();
    let element = Layout::Record(vec![(1, Layout::Word)]);
    let array = Layout::Array(Box::new(element));
    let optional = Layout::Sum(vec![(0, Layout::Unit), (1, array)]);
    world.declare(Kind::Resource(0), &Declaration { base: Layout::Map(Box::new(optional)), extensions: vec![] });
    let table = world.resource(0, &Value::Map(Default::default()));
    let values = Value::Array((0..130).map(point).collect());
    let some = Value::Case(1, Box::new(values.clone()));
    world.edit(&table, &Edit::Put(7.into(), some.clone())).unwrap();
    let key = world.project(&table, Step::Key(7.into())).unwrap();
    let items = world.project(&key, Step::Case(1)).unwrap();
    let left = world.project(&items, Step::Index(63)).unwrap();
    let right = world.project(&items, Step::Index(64)).unwrap();
    let field = world.project(&left, Step::Field(1)).unwrap();
    world.begin();
    world.edit(&field, &Edit::Write(Value::Word(900))).unwrap();
    world.edit(&items, &Edit::Insert(64, point(800))).unwrap();
    assert_eq!(world.load_place_word(&field), Ok(900));
    assert_eq!(world.read(&right), Err(Fault::InvalidLocation));
    world.array_push(&items, point(700)).unwrap();
    assert_eq!(world.array_pop(&items), Ok(Some(point(700))));
    world.edit(&items, &Edit::Erase(64)).unwrap();
    assert_eq!(world.read(&right), Err(Fault::InvalidLocation));
    world.edit(&table, &Edit::Put(7.into(), some.clone())).unwrap();
    assert_eq!(world.read(&items), Ok(values.clone()));
    assert_eq!(world.read(&left), Err(Fault::InvalidLocation));
    assert_eq!(world.edit(&table, &Edit::Remove(7.into())), Ok(Some(some.clone())));
    world.edit(&table, &Edit::Put(7.into(), some)).unwrap();
    assert_eq!(world.read(&key), Err(Fault::InvalidLocation));
    world.finish(true);
    assert_eq!(world.load_place_word(&field), Ok(63));
    assert_eq!(world.read(&right), Ok(point(64)));
    assert_eq!(world.read(&items), Ok(values));
}

#[test]
fn recycled_slots_keep_logical_order_and_rollback() {
    let mut world = Fast::default();
    world.declare(Kind::Component(8), &Declaration { base: Layout::Word, extensions: vec![] });
    let mut roots = Vec::new();
    for word in 0..3 {
        let born = world.spawn();
        roots.push((born, world.install(born, 8, &Value::Word(word)).unwrap()));
    }
    let old = world.entity_slot(roots[0].0).unwrap();
    let field = world.link_field_span(8, &[]).unwrap();
    world.begin();
    world.destroy(old.generation).unwrap();
    let born = world.spawn();
    let new = world.entity_slot(born).unwrap();
    assert_eq!(new.slot, old.slot);
    assert_ne!(new.generation, old.generation);
    let root = world.install(born, 8, &Value::Word(10)).unwrap();
    assert_eq!(world.component_at_slot(new, 8), Ok(root));
    assert_eq!(world.component_at_slot(old, 8), Err(Fault::InvalidLocation));
    assert_eq!(world.component_at_slot(new, 999), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(roots[0].1, &field), Err(Fault::InvalidLocation));
    let query = Query { required: vec![8], ..Default::default() };
    let mut order = Vec::new();
    world.visit_column(&query, 0, None, |entity, _| order.push(entity));
    assert_eq!(order, [roots[1].0, roots[2].0, born]);
    world.finish(true);
    assert_eq!(world.entity_slot(old.generation), Ok(old));
    assert_eq!(world.component_at_slot(old, 8), Ok(roots[0].1));
    assert_eq!(world.component_at_slot(new, 8), Err(Fault::InvalidLocation));
    assert_eq!(world.entity_slot(born), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(roots[0].1, &field), Ok(&[0][..]));
    assert_eq!(world.row_words(root, &field), Err(Fault::InvalidLocation));
}

#[test]
fn frozen_queries_survive_multiple_topologies_and_retry() {
    let mut world = Fast::default();
    for component in [1, 2] {
        world.declare(Kind::Component(component), &Declaration { base: Layout::Word, extensions: vec![] });
    }
    let born = world.spawn();
    world.install(born, 1, &Value::Word(1)).unwrap();
    let query = Query { required: vec![1], without: vec![2], ..Default::default() };
    let mut initial = world.open(&query);
    world.begin();
    let mut aborted = world.open(&query);
    let excluded = world.install(born, 2, &Value::Word(2)).unwrap();
    let mut empty = world.open(&query);
    world.detach_root(excluded).unwrap();
    let mut intermediate = world.open(&query);
    world.finish(true);
    world.begin();
    world.install(born, 2, &Value::Word(3)).unwrap();
    assert_eq!(world.next_born(&mut aborted), None);
    assert_eq!(world.next_born(&mut intermediate), None);
    assert_eq!(world.next_born(&mut empty), None);
    world.finish(true);
    assert_eq!(world.next_born(&mut initial), Some(born));
    let mut retry = world.open(&query);
    assert_eq!(world.next_born(&mut retry), Some(born));
}

#[test]
fn recycled_query_buffers_do_not_change_frozen_cursors() {
    let mut world = Fast::default();
    world.declare(Kind::Component(8), &Declaration { base: Layout::Word, extensions: vec![] });
    let first = world.spawn();
    let root = world.install(first, 8, &Value::Word(1)).unwrap();
    let query = Query { required: vec![8], ..Default::default() };
    let mut visited = Vec::new();
    world.visit_query_roots(&query, |born, roots| visited.push((born, roots[0])));
    assert_eq!(visited, [(first, root)]);
    assert_eq!(world.counts().1, 0);
    let mut original = world.open(&query);
    world.begin();
    world.detach_root(root).unwrap();
    assert_eq!(world.flat_undo_bytes(), 2 * 64 * 8);
    let second = world.spawn();
    world.install(second, 8, &Value::Word(2)).unwrap();
    let mut discarded = world.open(&query);
    world.finish(true);
    assert_eq!(world.flat_undo_bytes(), 0);
    assert_eq!(world.next_born(&mut original), Some(first));
    assert_eq!(world.next_born(&mut discarded), None);

    world.begin();
    let second = world.spawn();
    world.install(second, 8, &Value::Word(3)).unwrap();
    drop(world.open(&query));
    world.finish(false);
    world.begin();
    world.destroy(first).unwrap();
    let mut current = world.open(&query);
    assert_eq!(world.next_born(&mut current), Some(second));
    assert_eq!(world.next_born(&mut current), None);
    world.finish(true);
}

#[test]
fn rollback_restores_component_membership_after_recycling() {
    let mut world = Fast::default();
    for id in 0..6 {
        world.declare(Kind::Component(id), &Declaration { base: Layout::Word, extensions: vec![] });
    }
    let born = world.spawn();
    let roots: Vec<_> = (0..5).map(|id| world.install(born, id, &Value::Word(id.into())).unwrap()).collect();
    let other = world.spawn();
    let other_root = world.install(other, 5, &Value::Word(5)).unwrap();
    world.begin();
    world.detach(born, 1).unwrap();
    world.install(born, 5, &Value::Word(7)).unwrap();
    world.destroy(born).unwrap();
    let reused = world.spawn();
    world.install(reused, 2, &Value::Word(8)).unwrap();
    world.finish(true);
    for (id, root) in roots.into_iter().enumerate() {
        assert_eq!(world.component(born, id as Id), Ok(root));
    }
    assert_eq!(world.component(born, 5), Err(Fault::InvalidLocation));
    world.destroy(born).unwrap();
    let reused = world.spawn();
    for id in 0..6 {
        assert_eq!(world.component(reused, id), Err(Fault::InvalidLocation));
        world.install(reused, id, &Value::Word(9)).unwrap();
    }
    assert_eq!(world.component(other, 5), Ok(other_root));
}
