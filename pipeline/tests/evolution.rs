use faux::SourceFile;
use faux_exec::model::Fault;
use faux_pipeline::evolution::{Change, Error, Instance, Revision};

const COUNTER: &str = r#"
module counter : sim
var count: i32 = 0
fn amount() -> i32 { 1 }
fn tick() { count += amount() }
"#;

const A: &str = r#"
module extra : sim
fn stride() -> i32 { 2 }
patch use_stride on counter.amount { replace() { stride() } }
"#;

const B: &str = r#"
module revise : sim
patch change_stride on extra.stride { replace() { 5 } }
"#;

fn sources<const N: usize>(texts: [&str; N]) -> [SourceFile; N] {
    std::array::from_fn(|i| SourceFile {
        path: format!("source{i}.fox"),
        text: texts[i].into(),
        is_mod: i != 0,
    })
}

fn revisions(source: &str) -> (Revision, Revision, Revision) {
    let p0 = Revision::compile(&sources([source])).unwrap();
    let a = Change::compile(&sources([source, A])).unwrap();
    let b = Change::compile(&sources([source, A, B])).unwrap();
    let pa = p0.derive(&a).unwrap();
    let pab = pa.derive(&b).unwrap();
    (p0, pa, pab)
}

fn check(instance: &Instance<'_>, expected: &Revision, generation: u64, count: i32) {
    assert!(instance.revision().same_program(expected));
    assert_eq!(instance.generation(), generation);
    assert_eq!(
        instance.value("counter::count"),
        Some(serde_json::json!(count))
    );
}

#[test]
fn changes_to_introduced_functions_survive_stale_plans() {
    let (p0, pa, pab) = revisions(COUNTER);
    let other = "module other : sim
        patch replace_stride on extra.stride { replace() { 9 } }";
    let c = Change::compile(&sources([COUNTER, A, other])).unwrap();
    let pac = pa.derive(&c).unwrap();
    let mut instance = Instance::new(&p0).unwrap();
    check(&instance, &p0, 0, 0);
    instance.call("counter::tick").unwrap();
    check(&instance, &p0, 0, 1);

    let a = instance.prepare(&pa).unwrap();
    instance.adopt(&a).unwrap();
    check(&instance, &pa, 1, 1);
    instance.call("counter::tick").unwrap();
    check(&instance, &pa, 1, 3);

    let stale = instance.prepare(&pac).unwrap();
    let b = instance.prepare(&pab).unwrap();
    instance.adopt(&b).unwrap();
    check(&instance, &pab, 2, 3);
    instance.call("counter::tick").unwrap();
    check(&instance, &pab, 2, 8);
    assert_eq!(instance.adopt(&stale), Err(Error::Stale));
    check(&instance, &pab, 2, 8);
    instance.call("counter::tick").unwrap();
    check(&instance, &pab, 2, 13);
}

#[test]
fn independently_derived_programs_share_changes_but_not_plans() {
    let p0 = Revision::compile(&sources([COUNTER])).unwrap();
    let first = Change::compile(&sources([COUNTER, A])).unwrap();
    let px = p0.derive(&first).unwrap();
    let py = p0.derive(&first).unwrap();
    assert!(px.same_program(&py));
    let second = Change::compile(&sources([COUNTER, A, B])).unwrap();
    let pxb = px.derive(&second).unwrap();
    let pyb = py.derive(&second).unwrap();
    assert!(pxb.same_program(&pyb));

    let mut x = Instance::new(&p0).unwrap();
    let mut y = Instance::new(&p0).unwrap();
    let ax = x.prepare(&px).unwrap();
    assert_eq!(y.adopt(&ax), Err(Error::Invalid));
    check(&x, &p0, 0, 0);
    check(&y, &p0, 0, 0);
    x.adopt(&ax).unwrap();
    check(&x, &px, 1, 0);
    check(&y, &p0, 0, 0);
    let ay = y.prepare(&py).unwrap();
    y.adopt(&ay).unwrap();
    check(&y, &py, 1, 0);
    let bx = x.prepare(&pxb).unwrap();
    let by = y.prepare(&pyb).unwrap();
    x.adopt(&bx).unwrap();
    y.adopt(&by).unwrap();
    check(&x, &pyb, 2, 0);
    check(&y, &pxb, 2, 0);
}

#[test]
fn matching_names_do_not_retarget_a_change_or_allow_duplicates() {
    let alternate = A.replace("{ 2 }", "{ 4 }");
    let other_a = Change::compile(&sources([COUNTER, &alternate])).unwrap();
    let p0 = Revision::compile(&sources([COUNTER])).unwrap();
    let first = Change::compile(&sources([COUNTER, A])).unwrap();
    let pa = p0.derive(&first).unwrap();
    let other = p0.derive(&other_a).unwrap();
    assert!(!pa.same_program(&other));
    let mut x = Instance::new(&p0).unwrap();
    let mut y = Instance::new(&p0).unwrap();
    let ax = x.prepare(&pa).unwrap();
    let ay = y.prepare(&other).unwrap();
    x.adopt(&ax).unwrap();
    y.adopt(&ay).unwrap();
    let second = Change::compile(&sources([COUNTER, A, B])).unwrap();
    assert!(matches!(other.derive(&second), Err(Error::Conflict(_))));
    check(&y, &other, 1, 0);
    assert!(matches!(pa.derive(&first), Err(Error::Conflict(_))));
    check(&x, &pa, 1, 0);
}

#[test]
fn incompatible_result_type_conflicts_before_publication() {
    let p0 = Revision::compile(&sources([COUNTER])).unwrap();
    let mut instance = Instance::new(&p0).unwrap();
    let bad = "module toggle : sim
        patch invert on counter.amount { replace() { false } }";
    assert!(matches!(
        Change::compile(&sources([COUNTER, bad])),
        Err(Error::Conflict(_))
    ));
    check(&instance, &p0, 0, 0);
    instance.call("counter::tick").unwrap();
    check(&instance, &p0, 0, 1);
}

#[test]
fn a_fault_discards_earlier_writes_and_preserves_the_adopted_program() {
    let source = format!(
        "{COUNTER}
         fn divide() {{ tick(); count = 1 / (count - 3) }}
         fn overflow() {{ tick(); count += 2147483647 }}"
    );
    let (p0, pa, pab) = revisions(&source);
    let mut instance = Instance::new(&p0).unwrap();
    instance.call("counter::tick").unwrap();
    check(&instance, &p0, 0, 1);
    let a = instance.prepare(&pa).unwrap();
    instance.adopt(&a).unwrap();
    for (entry, expected) in [
        ("counter::divide", Fault::DivideZero),
        ("counter::overflow", Fault::Overflow),
    ] {
        assert!(matches!(instance.call(entry), Err(Error::Fault(fault)) if fault.kind == expected));
        check(&instance, &pa, 1, 1);
    }
    let b = instance.prepare(&pab).unwrap();
    instance.adopt(&b).unwrap();
    instance.call("counter::tick").unwrap();
    check(&instance, &pab, 2, 6);
}

#[test]
fn calls_during_preparation_are_not_lost() {
    let (p0, pa, _) = revisions(COUNTER);
    let mut instance = Instance::new(&p0).unwrap();
    let plan = instance.prepare(&pa).unwrap();
    instance.call("counter::tick").unwrap();
    instance.call("counter::tick").unwrap();
    check(&instance, &p0, 0, 2);
    instance.adopt(&plan).unwrap();
    check(&instance, &pa, 1, 2);
}

#[test]
fn queued_and_suspended_work_block_adoption_until_drained() {
    for body in ["tick()", "yield; tick()"] {
        let source = format!(
            "{COUNTER}
             task later() {{ {body} }}
             fn enqueue() {{ start later() }}"
        );
        let (p0, pa, _) = revisions(&source);
        let mut instance = Instance::new(&p0).unwrap();
        let ready = instance.prepare(&pa).unwrap();
        assert!(ready.blockers().is_empty());
        instance.call("counter::enqueue").unwrap();
        let waiting = instance.prepare(&pa).unwrap();
        assert!(!waiting.blockers().is_empty());
        assert!(matches!(instance.adopt(&ready), Err(Error::Blocked(ids)) if !ids.is_empty()));
        check(&instance, &p0, 0, 0);
        assert!(matches!(instance.adopt(&waiting), Err(Error::Blocked(ids)) if !ids.is_empty()));
        check(&instance, &p0, 0, 0);
        instance.drain_once().unwrap();
        if body.starts_with("yield") {
            check(&instance, &p0, 0, 0);
            assert!(matches!(instance.adopt(&ready), Err(Error::Blocked(ids)) if !ids.is_empty()));
            check(&instance, &p0, 0, 0);
            instance.drain_once().unwrap();
        }
        check(&instance, &p0, 0, 1);
        instance.adopt(&waiting).unwrap();
        check(&instance, &pa, 1, 1);
    }
}

#[test]
fn timers_keep_their_original_version_until_execution() {
    let source = format!(
        "{COUNTER}
         action later() {{ tick() }}
         fn enqueue() {{ schedule(later(), frames: 1) }}"
    );
    let (p0, pa, _) = revisions(&source);
    let mut instance = Instance::new(&p0).unwrap();
    let plan = instance.prepare(&pa).unwrap();
    instance.call("counter::enqueue").unwrap();
    for _ in 0..2 {
        check(&instance, &p0, 0, 0);
        assert!(matches!(instance.adopt(&plan), Err(Error::Blocked(_))));
        instance.drain_once().unwrap();
    }
    check(&instance, &p0, 0, 1);
    instance.adopt(&plan).unwrap();
    instance.call("counter::tick").unwrap();
    check(&instance, &pa, 1, 3);
}

#[test]
fn a_failed_call_cannot_leave_work_queued() {
    let source = format!(
        "{COUNTER}
         task later() {{ tick() }}
         fn fail() {{ start later(); count = 1 / count }}"
    );
    let (p0, pa, _) = revisions(&source);
    let mut instance = Instance::new(&p0).unwrap();
    assert!(matches!(
        instance.call("counter::fail"),
        Err(Error::Fault(_))
    ));
    let plan = instance.prepare(&pa).unwrap();
    assert!(plan.blockers().is_empty());
    instance.adopt(&plan).unwrap();
    instance.drain_once().unwrap();
    check(&instance, &pa, 1, 0);
}

#[test]
fn plans_require_direct_descent_and_cannot_reenter_old_layers() {
    let (p0, pa, pab) = revisions(COUNTER);
    let mut instance = Instance::new(&p0).unwrap();
    assert!(matches!(instance.prepare(&pab), Err(Error::Conflict(_))));
    let plan = instance.prepare(&pa).unwrap();
    instance.adopt(&plan).unwrap();
    assert_eq!(instance.adopt(&plan), Err(Error::Stale));
    assert!(matches!(instance.prepare(&p0), Err(Error::Conflict(_))));
    assert!(matches!(
        instance.call("counter::amount#layer1"),
        Err(Error::Failed(_))
    ));
    check(&instance, &pa, 1, 0);
}

#[test]
fn injected_yield_cannot_split_a_synchronous_root() {
    let p0 = Revision::compile(&sources([COUNTER])).unwrap();
    let pause = "module pause : sim
        patch wait on counter.amount { around() { yield; next() } }";
    let change = Change::compile(&sources([COUNTER, pause])).unwrap();
    assert!(matches!(p0.derive(&change), Err(Error::Conflict(_))));
}

#[test]
fn incompatible_state_cannot_be_silently_reinitialized() {
    let p0 = Revision::compile(&sources([COUNTER])).unwrap();
    let state = "module another : sim
        var count: i32 = 4";
    let change = Change::compile(&sources([COUNTER, state])).unwrap();
    let mut instance = Instance::new(&p0).unwrap();
    instance.call("counter::tick").unwrap();
    // 版本本身合法。实例必须保留 counter 的值，并明确处理新模块的同名状态。
    let next = p0.derive(&change).unwrap();
    let plan = instance.prepare(&next).unwrap();
    instance.adopt(&plan).unwrap();
    check(&instance, &next, 1, 1);
    assert_eq!(instance.value("another::count"), Some(serde_json::json!(4)));
    let remove = instance.prepare_rollback(&p0, Default::default()).unwrap();
    assert!(matches!(instance.adopt(&remove), Err(Error::Blocked(_))));
    check(&instance, &next, 1, 1);
    let migration = faux_pipeline::evolution::Migration::default().discard("another::count");
    let remove = instance.prepare_rollback(&p0, migration).unwrap();
    instance.adopt(&remove).unwrap();
    check(&instance, &p0, 2, 1);
    assert_eq!(instance.value("another::count"), None);
    assert_eq!(instance.adopt(&plan), Err(Error::Stale));
}

#[test]
fn checked_value_arguments_and_results_cross_the_work_boundary() {
    use serde_json::json;
    let host = r#"
        module counter : sim
        var count: i32 = 0
        fn advance(delta: i32) -> i32 { count += delta; count }
    "#;
    let revision = Revision::compile(&sources([host])).unwrap();
    let mut instance = Instance::new(&revision).unwrap();
    for args in [
        vec![],
        vec![json!(false)],
        vec![json!(1_i64 << 35)],
        vec![json!(3), json!(5)],
    ] {
        assert!(matches!(
            instance.invoke("counter::advance", &args),
            Err(Error::Failed(_))
        ));
        check(&instance, &revision, 0, 0);
    }
    assert_eq!(
        instance.invoke("counter::advance", &[json!(7)]).unwrap(),
        json!(7)
    );
    assert!(matches!(
        instance.invoke("counter::advance", &[json!(i32::MAX)]),
        Err(Error::Fault(_))
    ));
    check(&instance, &revision, 0, 7);
}

#[test]
fn multiple_edits_can_share_one_checked_change_and_one_publication() {
    let p0 = Revision::compile(&sources([COUNTER])).unwrap();
    let batch = Change::compose(&sources([COUNTER, A, B]), 2).unwrap();
    let next = p0.derive(&batch).unwrap();
    let reloaded = Revision::from_modules(next.modules().to_vec(), 1).unwrap();
    assert!(next.same_program(&reloaded));
    let mut instance = Instance::new(&p0).unwrap();
    let plan = instance.prepare(&next).unwrap();
    instance.adopt(&plan).unwrap();
    instance.call("counter::tick").unwrap();
    check(&instance, &next, 1, 5);
}
