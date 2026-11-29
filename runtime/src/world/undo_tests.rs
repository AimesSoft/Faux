use super::*;

#[test]
fn scalar_resources_save_only_the_first_word_per_page() {
    let mut world = Fast::default();
    let declaration = Declaration {
        base: Layout::Word,
        extensions: vec![],
    };
    world.declare(Kind::Resource(1), &declaration);
    world.declare(Kind::Resource(2), &declaration);
    let initialized = world.resource(1, &Value::Word(u64::MAX));
    let plan = world.link_resource_word(1, &[]).unwrap();
    world.begin();
    let absent = world.resource(2, &Value::Word(10));
    world
        .edit(&initialized, &Edit::Write(Value::Word(1)))
        .unwrap();
    world.store_resource_word(&plan, 2).unwrap();
    world.store_place_word(&initialized, 3).unwrap();
    assert_eq!(world.read(&initialized), Ok(Value::Word(3)));
    assert!(matches!(world.pages.undo.pages.as_slice(),
        [(_, PageBackup::Rows(empty)), (_, PageBackup::ResourceWord(u64::MAX))] if empty.is_empty()));
    assert!(world.pages.undo.rows.is_empty());
    assert_eq!(world.counts().0, 1);
    world.finish(true);
    assert_eq!(world.load_resource_word(&plan), Ok(u64::MAX));
    assert_eq!(world.read(&absent), Err(InvalidLocation));

    world.begin();
    world.store_resource_word(&plan, 4).unwrap();
    world.finish(false);
    assert_eq!(world.load_resource_word(&plan), Ok(4));
    world.begin();
    world.store_resource_word(&plan, 5).unwrap();
    world.finish(true);
    assert_eq!(world.load_resource_word(&plan), Ok(4));
}

#[test]
fn scalar_resource_side_and_dynamic_base_keep_separate_backups() {
    let mut world = Fast::default();
    world.declare(
        Kind::Resource(1),
        &Declaration {
            base: Layout::Record(vec![(1, Layout::Array(Box::new(Layout::Word)))]),
            extensions: vec![(2, Layout::Word, Value::Word(20))],
        },
    );
    let record = |word, side| {
        Value::Record(
            [
                (1, Value::Array(vec![Value::Word(word)])),
                (2, Value::Word(side)),
            ]
            .into(),
        )
    };
    let root = world.resource(1, &record(11, 20));
    let array = world.project(&root, Step::Field(1)).unwrap();
    let member = world.project(&array, Step::Index(0)).unwrap();
    world.begin();
    world.edit(&root, &Edit::Write(record(33, 34))).unwrap();
    let backups = &world.pages.undo.pages;
    assert_eq!(backups.len(), 2);
    assert!(backups.iter().any(|(_, backup)|
        matches!(backup, PageBackup::Rows(rows) if rows.len() == 1)));
    assert!(backups.iter().any(|(_, backup)|
        matches!(backup, PageBackup::ResourceWord(20))));
    world.finish(true);
    assert_eq!(world.read(&root), Ok(record(11, 20)));
    assert_eq!(world.read(&member), Ok(Value::Word(11)));
}
