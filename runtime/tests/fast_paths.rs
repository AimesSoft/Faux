use faux_runtime::*;
use std::{
    alloc::{GlobalAlloc, Layout as AllocLayout, System},
    cell::Cell,
    hint::black_box,
};
struct Meter;
thread_local! { static ALLOCS:Cell<u64>=const {Cell::new(0)}; }
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        ALLOCS.with(|count| count.set(count.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: AllocLayout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Meter = Meter;

#[test]
fn linked_columns_restore_pages_across_directory_blocks() {
    let mut world = Fast::default();
    let component = u32::MAX;
    let declaration = Declaration { base: Layout::Word, extensions: vec![] };
    world.declare(Kind::Component(component), &declaration);
    let field = world.link_field_span(component, &[]).unwrap();
    let first = world.spawn();
    let first_root = world.install(first, component, &Value::Word(11)).unwrap();
    for _ in 0..4094 { world.spawn(); }
    let far = world.spawn();
    let far_root = world.install(far, component, &Value::Word(22)).unwrap();

    world.begin();
    world.destroy(first).unwrap();
    world.row_words_mut(far_root, &field).unwrap()[0] = 33;
    world.finish(true);
    assert_eq!(world.row_words(first_root, &field), Ok(&[11][..]));
    assert_eq!(world.row_words(far_root, &field), Ok(&[22][..]));
    world.begin();
    world.destroy(far).unwrap();
    world.finish(false);
    assert_eq!(world.row_words(far_root, &field), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(first_root, &field), Ok(&[11][..]));

    let mut other = Fast::default();
    other.declare(Kind::Component(component), &declaration);
    let born = other.spawn();
    let root = other.install(born, component, &Value::Word(44)).unwrap();
    assert_eq!(other.row_words(root, &field), Err(Fault::InvalidLocation));
    assert_eq!(other.row_words_mut(root, &field), Err(Fault::InvalidLocation));
}

#[test]
fn typed_write_and_reinstall_share_one_page_checkpoint() {
    let mut world = Fast::default();
    world.declare(Kind::Component(0), &Declaration {
        base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Word)]),
        extensions: vec![],
    });
    let first = world.link_field_span(0, &[0]).unwrap();
    let second = world.link_field_span(0, &[1]).unwrap();
    let value = Value::Record([(0, Value::Word(5)), (1, Value::Word(7))].into());
    let born = world.spawn();
    let original = world.install(born, 0, &value).unwrap();
    world.begin();
    let copies = world.counts().0;
    world.row_words_mut(original, &first).unwrap()[0] = 11;
    world.row_words_mut(original, &second).unwrap()[0] = 13;
    world.detach(born, 0).unwrap();
    let replacement = world.install(born, 0, &value).unwrap();
    assert!(world.row_words_mut(original, &first).is_err());
    assert_eq!(world.counts().0 - copies, 1);
    world.finish(true);
    assert_eq!(world.row_words(original, &first).unwrap(), &[5]);
    assert_eq!(world.row_words(original, &second).unwrap(), &[7]);
    assert!(world.row_words(replacement, &first).is_err());
}

#[test]
fn flat_query_pages_stop_and_rollback() {
    let mut world = Fast::default();
    world.declare(Kind::Component(0), &Declaration {
        base: Layout::Record(vec![(0, Layout::Word), (1, Layout::Word)]),
        extensions: vec![],
    });
    let left = world.link_field_span(0, &[0]).unwrap();
    let right = world.link_field_span(0, &[1]).unwrap();
    let value = Value::Record([(0, Value::Word(5)), (1, Value::Word(7))].into());
    let born = world.spawn();
    let first = world.install(born, 0, &value).unwrap();
    for _ in 0..64 { world.spawn(); }
    let born = world.spawn();
    let second = world.install(born, 0, &value).unwrap();
    let query = Query { required: vec![0], ..Default::default() };
    world.begin();
    let mut visited = 0;
    assert!(world.visit_flat_update_pages(&query, &left, &right, |words, mask, stride, dst, src| {
        assert_eq!(mask.count_ones(), 1);
        let offset = mask.trailing_zeros() as usize * stride;
        words[offset + dst] += words[offset + src];
        visited += 1;
        false
    }));
    assert_eq!(visited, 1);
    assert_eq!(world.row_words(first, &left).unwrap(), &[12]);
    assert_eq!(world.row_words(second, &left).unwrap(), &[5]);
    world.finish(true);
    assert_eq!(world.row_words(first, &left).unwrap(), &[5]);
}

#[test]
fn narrow_pair_keeps_signed_halves() {
    let mut world = Fast::default();
    let pair = Layout::Record([(3, Layout::Scalar(Scalar::I64)), (9, Layout::Scalar(Scalar::I32))].into());
    world.declare(Kind::Local(4), &Declaration { base: pair, extensions: vec![] });
    let record = Value::Record([(3, Value::Word((-32768i64) as u64)), (9, Value::Word((-7i64) as u64))].into());
    let place = world.local(5, 4, &record);
    let bits = world.read_pair_i32(&place).unwrap();
    assert_eq!((bits as i32, (bits >> 32) as i32), (-32768, -7));
    world.leave(5);
    assert!(world.read_pair_i32(&place).is_err());
}
#[test]
fn scalar_field_preserves_wide_words_and_root_witness() {
    let mut world = Fast::default();
    let pair = Layout::Record(vec![(3, Layout::Scalar(Scalar::Fix)), (9, Layout::Scalar(Scalar::I64))]);
    let value = Value::Record([(3, Value::Word(i64::MIN as u64)), (9, Value::Word(i64::MAX as u64))].into());
    world.declare(Kind::Local(4), &Declaration {base: pair.clone(), extensions:vec![]});
    let place = world.local(6, 4, &value);
    assert_eq!(world.read_signed_pair(&place), Ok([i64::MIN, i64::MAX]));
    assert_eq!(world.read_field_word(&place, 3), Ok(i64::MIN as u64));
    assert_eq!(world.read_field_word(&place, 5), Err(Fault::InvalidLocation));
    world.leave(6);
    assert_eq!(world.read_field_word(&place, 3), Err(Fault::InvalidLocation));
    world.declare(Kind::Resource(5), &Declaration {base:pair, extensions:vec![(11, Layout::Word, Value::Word(7))]});
    let place = world.resource(5, &value);
    assert_eq!(world.read_field_word(&place, 11), Ok(7));
}

#[test]
fn warm_paths() {
    let mut world = Fast::default();
    world.declare(
        Kind::Component(0),
        &Declaration {
            base: Layout::Word,
            extensions: vec![],
        },
    );
    for index in 0..146 {
        let born = world.spawn();
        world.install(born, 0, &Value::Word(index)).unwrap();
    }
    let query = Query {
        required: vec![0],
        ..Default::default()
    };
    world.open(&query);
    let map = Packed::make(
        &Layout::Map(Box::new(Layout::Word)).compile(),
        &Value::Map(
            [
                (Key::Int(8), Value::Word(4)),
                (Key::unsigned(8), Value::Word(5)),
            ]
            .into(),
        ),
        &mut 0,
    );
    let start = ALLOCS.with(Cell::get);
    for _ in 0..1024 {
        let mut cursor = world.open(black_box(&query));
        black_box(world.next_born(&mut cursor));
        assert_eq!(map.map_word(black_box(8)), Ok(4));
        assert_eq!(map.map_number(black_box(8)), Ok(5));
    }
    assert_eq!(ALLOCS.with(Cell::get) - start, 0);
    for rollback in [true, false] {
        world.begin();
        let copies = world.counts().0;
        for _ in 0..2 {
            world.update_column_word(&query, 0, None, 0, |_, row| row.word(0) + 1);
        }
        assert_eq!(world.counts().0 - copies, 3);
        let root = world.component(65, 0).unwrap();
        world.direct(root, None).unwrap().set_word(0, 999);
        world.detach(67, 0).unwrap();
        world.install(67, 0, &Value::Word(55)).unwrap();
        world.destroy(3).unwrap();
        world.finish(rollback);
        for born in 1..=146 {
            if !rollback && born == 3 {
                assert!(world.component(born, 0).is_err());
                continue;
            }
            let expected = if rollback {
                born - 1
            } else if born == 65 {
                999
            } else if born == 67 {
                55
            } else {
                born + 1
            };
            assert_eq!(
                world
                    .root_data(world.component(born, 0).unwrap(), None)
                    .unwrap()
                    .word(0),
                expected
            );
        }
    }
}
#[test]
fn flat_pages_share_writes_and_retire_on_rollback() {
    let mut world = Fast::default();
    world.declare(Kind::Component(1), &Declaration {
        base: Layout::Record(vec![(2, Layout::Word), (3, Layout::Word)]),
        extensions: vec![(4, Layout::Word, Value::Word(9))],
    });
    let value = Value::Record([(2, Value::Word(1)), (3, Value::Word(2))].into());
    let first = world.spawn();
    let root = world.install(first, 1, &value).unwrap();
    let field = world.link_field_span(1, &[2]).unwrap();
    let extension = world.link_field_span(1, &[4]).unwrap();
    let place = world.project(&world.place(root).unwrap(), Step::Field(2)).unwrap();

    world.begin();
    world.row_words_mut(root, &field).unwrap()[0] = 11;
    assert_eq!(world.read(&place), Ok(Value::Word(11)));
    assert_eq!(world.load_place_word(&place), Ok(11));
    assert_eq!(world.read_field_word(&world.place(root).unwrap(), 2), Ok(11));
    let mut forged = place.clone();
    forged.path[0].1 = (1, 0);
    assert_eq!(world.store_place_word(&forged, 99), Err(Fault::InvalidLocation));
    world.store_place_word(&place, 10).unwrap();
    assert_eq!(world.row_words(root, &field), Ok(&[10][..]));
    world.edit(&place, &Edit::Write(Value::Word(12))).unwrap();
    assert_eq!(world.row_words(root, &field), Ok(&[12][..]));
    world.row_words_mut(root, &extension).unwrap()[0] = 13;
    let snapshot = world.snapshot(&world.place(root).unwrap()).unwrap();
    assert_eq!(snapshot.value(), Value::Record([
        (2, Value::Word(12)), (3, Value::Word(2)), (4, Value::Word(13)),
    ].into()));
    world.destroy(first).unwrap();
    let trial = (0..64).map(|_| world.spawn()).last().unwrap();
    let trial_root = world.install(trial, 1, &value).unwrap();
    assert_eq!(world.row_words(trial_root, &field), Ok(&[1][..]));

    world.finish(true);
    assert_eq!(world.row_words(root, &field), Ok(&[1][..]));
    assert_eq!(world.row_words(root, &extension), Ok(&[9][..]));
    assert_eq!(world.row_words(trial_root, &field), Err(Fault::InvalidLocation));

    world.begin();
    world.detach(first, 1).unwrap();
    world.finish(false);
    assert_eq!(world.row_words(root, &field), Err(Fault::InvalidLocation));
    let replacement = world.install(first, 1, &value).unwrap();
    assert_eq!(world.row_words(root, &field), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(replacement, &field), Ok(&[1][..]));
    let allocations = ALLOCS.with(Cell::get);
    for word in 0..16 {
        world.begin();
        world.row_words_mut(replacement, &field).unwrap()[0] = word;
        world.finish(true);
    }
    assert_eq!(ALLOCS.with(Cell::get), allocations);
}

#[test]
fn standard_methods() {
    let mut clock = 0;
    let ty = Layout::Large(Box::new(Layout::Array(Box::new(Layout::Large(Box::new(
        Layout::Text,
    ))))));
    let mut items = Packed::make(&ty.compile(), &Value::Array(vec![]), &mut clock);
    assert_eq!(items.array_pop(&[], &mut clock), Ok(None));
    let text = Value::Text("世界".into());
    items.array_push(&[], text.clone(), &mut clock).unwrap();
    let snapshot = items.clone();
    assert!(items.array_contains(&[], &text).unwrap());
    assert_eq!(items.array_first(&[]).unwrap(), Some(text.clone()));
    let step = Step::Index(0);
    let path = [(step.clone(), items.witness(&[], step).unwrap())];
    assert_eq!(items.text(&path), Ok("世界"));
    assert_eq!(items.array_pop(&[], &mut clock), Ok(Some(text)));
    assert_eq!(items.text(&path), Err(Fault::InvalidLocation));
    assert_eq!(snapshot.text(&path), Ok("世界"));
    assert_eq!(items.collection_len(&[]), Ok(0));
    let mut set = Packed::make(
        &Layout::Large(Box::new(Layout::Set)).compile(),
        &Value::Set(Default::default()),
        &mut clock,
    );
    for key in [3, 1, 2] {
        assert_eq!(
            set.edit(&[], &Edit::Include(key.into()), &mut clock),
            Ok(Some(Value::Word(1)))
        );
    }
    assert_eq!(set.ordered_keys(), vec![1.into(), 2.into(), 3.into()]);
    assert!(set.has_key(&[], &1.into()).unwrap());
    assert_eq!(
        set.edit(&[], &Edit::Exclude(1.into()), &mut clock),
        Ok(Some(Value::Word(1)))
    );
    assert_eq!(set.collection_len(&[]), Ok(2));
}
