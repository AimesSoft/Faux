use faux_runtime::*;

#[test]
fn signed_pair_array_rollback() {
    let mut world = Fast::default();
    let pair = Layout::Record(vec![(7, Layout::Scalar(Scalar::Fix)), (2, Layout::Scalar(Scalar::I32))]);
    world.declare(Kind::Resource(1), &Declaration { base: Layout::Array(Box::new(pair)), extensions: vec![] });
    let item = Value::Record([(7, Value::Word(41)), (2, Value::Word(5))].into());
    let array = world.resource(1, &Value::Array(vec![item.clone()]));
    let place = world.project(&array, Step::Index(0)).unwrap();
    let field = world.project(&place, Step::Field(7)).unwrap();
    world.begin();
    assert_eq!(world.store_signed_pair(&place, [-99, i64::MIN]), Ok(true));
    assert_eq!(world.read_signed_pair(&place), Ok([-99, i64::MIN]));
    assert_eq!(world.load_place_word(&field), Ok(i64::MIN as u64));
    world.edit(&array, &Edit::Write(Value::Array(vec![item]))).unwrap();
    assert_eq!(world.store_signed_pair(&place, [1, 2]), Err(Fault::InvalidLocation));
    assert_eq!(world.load_place_word(&field), Err(Fault::InvalidLocation));
    world.finish(true);
    assert_eq!(world.read_signed_pair(&place), Ok([5, 41]));
}

#[test]
fn suspended_window_retry() {
    let schema = FrameSchema::new(&[2, 1]).unwrap();
    let mut world = Fast::default();
    world.begin();
    let parent = world.windows.open(&schema);
    let place = world.windows.init(parent, 0, &[1, 2]).unwrap();
    let second = FramePlace { offset: 1, ..place };
    world.finish(false);
    let mut retry = None;
    for _ in 0..2 {
        world.begin();
        assert_eq!(world.windows.read(second), Ok(2));
        world.windows.write(second, 9).unwrap();
        let new = world.windows.init(parent, 0, &[3, 4]).unwrap();
        assert_eq!(world.windows.read(place), Err(Fault::InvalidLocation));
        assert_eq!(
            world.windows.read(FramePlace { offset: 2, ..new }),
            Err(Fault::InvalidLocation)
        );
        let child = world.windows.open(&schema);
        world.windows.close(parent).unwrap();
        assert_eq!(world.windows.read(new), Err(Fault::InvalidLocation));
        if let Some(expected) = retry {
            assert_eq!((child, new), expected);
        }
        retry = Some((child, new));
        world.finish(true);
        assert_eq!(world.windows.close(child), Err(Fault::InvalidLocation));
    }
}

#[test]
fn linked_field_reinstall() {
    let mut world = Fast::default();
    let record = Layout::Record(vec![(12, Layout::Word), (16, Layout::Word)]);
    world.declare(
        Kind::Component(7),
        &Declaration {
            base: Layout::Record(vec![(3, record)]),
            extensions: vec![(14, Layout::Word, Value::Word(8))],
        },
    );
    let born = world.spawn();
    let value = Value::Record(
        [(
            3,
            Value::Record([(12, Value::Word(1)), (16, Value::Word(2))].into()),
        )]
        .into(),
    );
    let old = world.install(born, 7, &value).unwrap();
    let span = world.link_field_span(7, &[3]).unwrap();
    let side = world.link_field_span(7, &[14]).unwrap();
    assert!(world.link_field_span(7, &[3, 15]).is_err());
    world.begin();
    world
        .row_words_mut(old, &span)
        .unwrap()
        .copy_from_slice(&[5, 6]);
    world.row_words_mut(old, &side).unwrap()[0] = 11;
    world.detach(born, 7).unwrap();
    let new = world.install(born, 7, &value).unwrap();
    assert_eq!(world.row_words(old, &span), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words_mut(old, &side), Err(Fault::InvalidLocation));
    world.finish(true);
    assert_eq!(world.row_words(new, &span), Err(Fault::InvalidLocation));
    assert_eq!(world.row_words(old, &span).unwrap(), [1, 2]);
    assert_eq!(world.row_words(old, &side).unwrap(), [8]);
}
