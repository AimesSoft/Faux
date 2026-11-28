use faux_runtime::*;

fn point(word: u64) -> Value { Value::Record([(1, Value::Word(word))].into()) }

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
