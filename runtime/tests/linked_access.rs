use faux_runtime::*;

const COMPONENT: Id = 9;
const RESOURCE: Id = 8;

fn world() -> Fast {
    let mut world = Fast::default();
    let declaration = Declaration {
        base: Layout::Record(vec![(1, Layout::Word)]),
        extensions: vec![(2, Layout::Word, Value::Word(20))],
    };
    world.declare(Kind::Component(COMPONENT), &declaration);
    world.declare(Kind::Resource(RESOURCE), &declaration);
    world.resource(RESOURCE, &record(3));
    world
}

fn record(word: u64) -> Value {
    Value::Record([(1, Value::Word(word))].into())
}

#[test]
fn linked_field_projection_checks_parent_and_preserves_output_on_error() {
    let mut world = world();
    let component = world.link_root_fields(Kind::Component(COMPONENT)).unwrap();
    let resource = world.link_root_fields(Kind::Resource(RESOURCE)).unwrap();
    let born = world.spawn();
    let root = world.install(born, COMPONENT, &record(11)).unwrap();
    let parent = world.place(root).unwrap();
    let mut output = world.place(Root::Resource(RESOURCE)).unwrap();

    for field in [1, 2] {
        world.project_root_field_into(root, &component, field, &mut output).unwrap();
        let expected = world.project(&parent, Step::Field(field)).unwrap();
        assert_eq!((&output.root, &output.path), (&expected.root, &expected.path));
    }
    let prior = output.clone();
    assert_eq!(world.project_root_field_into(root, &component, 3, &mut output), Err(Fault::InvalidLocation));
    assert_eq!(world.project_root_field_into(root, &resource, 1, &mut output), Err(Fault::InvalidLocation));
    world.begin();
    world.detach(born, COMPONENT).unwrap();
    world.install(born, COMPONENT, &record(33)).unwrap();
    assert_eq!(world.project_root_field_into(root, &component, 2, &mut output), Err(Fault::InvalidLocation));
    assert_eq!((&output.root, &output.path), (&prior.root, &prior.path));
    world.finish(true);
    world.project_root_field_into(root, &component, 2, &mut output).unwrap();
    assert_eq!(world.read(&output), Ok(Value::Word(20)));
    world.project_root_field_into(Root::Resource(RESOURCE), &resource, 1, &mut output).unwrap();
    assert_eq!(world.read(&output), Ok(Value::Word(3)));
}

#[test]
fn linked_field_check_does_not_materialize_or_validate_the_target() {
    let mut primary = world();
    let foreign = world();
    let base = primary.link_bound_field_check(COMPONENT, 1).unwrap();
    let side = primary.link_bound_field_check(COMPONENT, 2).unwrap();
    let foreign_side = foreign.link_bound_field_check(COMPONENT, 2).unwrap();
    assert!(primary.link_bound_field_check(COMPONENT, 3).is_none());
    let born = primary.spawn();
    let logical = primary.install(born, COMPONENT, &record(11)).unwrap();
    let bound = primary.locate_component(logical).unwrap();
    let side_span = primary.link_field_span(COMPONENT, &[2]).unwrap();
    let places = primary.counts().2;
    assert_eq!(primary.check_bound_field(bound, &base), Ok(()));
    assert_eq!(primary.check_bound_field(bound, &side), Ok(()));
    assert_eq!(primary.check_bound_field(bound, &foreign_side), Err(Fault::InvalidLocation));
    assert_eq!(primary.counts().2, places);

    primary.begin();
    primary.detach(born, COMPONENT).unwrap();
    primary.install(born, COMPONENT, &record(33)).unwrap();
    assert_eq!(primary.bound_row_words(bound, &side_span), Err(Fault::InvalidLocation));
    assert_eq!(primary.check_bound_field(bound, &side), Err(Fault::InvalidLocation));
    primary.finish(true);
    assert_eq!(primary.check_bound_field(bound, &side), Ok(()));
    assert_eq!(primary.bound_row_words(bound, &side_span), Ok([20].as_slice()));
}

#[test]
fn linked_query_roots_keep_generation_and_installation() {
    let mut world = world();
    let column = world.link_component_column(COMPONENT).unwrap();
    let base = world.link_field_span(COMPONENT, &[1]).unwrap();
    let side = world.link_field_span(COMPONENT, &[2]).unwrap();
    let born = world.spawn();
    let logical = world.install(born, COMPONENT, &record(11)).unwrap();
    let bound = world.bind_component(born, &column).unwrap();
    assert_eq!(bound.root(), logical);
    assert_eq!(world.locate_component(logical), Some(bound));
    let slot = world.entity_slot(born).unwrap();
    let query = Query {
        required: vec![COMPONENT],
        ..Query::default()
    };
    let mut hits = 0;
    world.visit_query_bound(&query, |entity, roots| {
        hits += 1;
        assert_eq!((entity, roots), (slot, [bound].as_slice()));
        assert_eq!(world.bind_component_at_slot(entity, &column), Ok(bound));
    });
    assert_eq!(hits, 1);
    assert_eq!(world.bound_row_words(bound, &base), Ok([11].as_slice()));
    assert_eq!(world.bound_row_words(bound, &side), Ok([20].as_slice()));

    world.begin();
    world.bound_row_words_mut(bound, &base).unwrap()[0] = 19;
    let backed_up = world.counts().0;
    world.bound_row_words_mut(bound, &base).unwrap()[0] = 21;
    assert_eq!(world.counts().0, backed_up);
    world.detach(born, COMPONENT).unwrap();
    let replacement = world.install(born, COMPONENT, &record(33)).unwrap();
    let backups = world.counts().0;
    assert_eq!(world.locate_component(logical), Some(bound));
    assert_eq!(
        world.check_bound_component(bound, &column),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        world.bound_row_words(bound, &base),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        world.bound_row_words_mut(bound, &side),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(world.counts().0, backups);
    world.finish(true);
    assert_eq!(world.check_bound_component(bound, &column), Ok(()));
    assert_eq!(world.bound_row_words(bound, &base), Ok([11].as_slice()));
    assert_eq!(
        world.row_words(replacement, &base),
        Err(Fault::InvalidLocation)
    );

    world.destroy(born).unwrap();
    let next = world.spawn();
    world.install(next, COMPONENT, &record(47)).unwrap();
    assert_eq!(world.entity_slot(next).unwrap().slot, slot.slot);
    assert_eq!(world.locate_component(logical), None);
    assert_eq!(
        world.bind_component_at_slot(slot, &column),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        world.bound_row_words(bound, &side),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        world.bound_row_words(world.bind_component(next, &column).unwrap(), &base),
        Ok([47].as_slice())
    );
}

#[test]
fn linked_resource_and_component_plans_check_world() {
    let mut owner = world();
    let mut other = world();
    let born = owner.spawn();
    owner.install(born, COMPONENT, &record(11)).unwrap();
    let foreign = other.spawn();
    other.install(foreign, COMPONENT, &record(11)).unwrap();
    let column = owner.link_component_column(COMPONENT).unwrap();
    let bound = owner.bind_component(born, &column).unwrap();
    let field = owner.link_field_span(COMPONENT, &[1]).unwrap();
    let resource = owner.link_resource_word(RESOURCE, &[2]).unwrap();
    assert_eq!(
        other.bind_component(foreign, &column),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        other.check_bound_component(bound, &column),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        other.bound_row_words(bound, &field),
        Err(Fault::InvalidLocation)
    );
    assert_eq!(
        other.load_resource_word(&resource),
        Err(Fault::InvalidLocation)
    );
    owner.begin();
    owner.store_resource_word(&resource, 29).unwrap();
    assert_eq!(owner.load_resource_word(&resource), Ok(29));
    owner.finish(true);
    assert_eq!(owner.load_resource_word(&resource), Ok(20));
}
