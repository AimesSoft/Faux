//! 一个程序的多份工程修订可以共用机器码。草稿、计划、分支和检查点各自保留读到的版本。
use faux::SourceFile;
use faux_native::delivery::{Checkpoint, Executable, Instance, Profile, Publication};
use faux_pipeline::{
    evolution::{Error, Hold, Migration, Revision},
    release::Release,
};
use serde_json::{Value, json};
use std::{fs, rc::Rc};

const SOURCE: &str = r#"module counter : sim
use std.program.*

var total:i32 = 0
struct Sample { previous:i32 }
var sample:Sample = default
fn amount()->i32 { 2 }
fn step()->i32 { sample.previous=total; total += amount(); total }
fn fail(n:i32)->i32 { 1 / (n - 2) }
fn submit(document:Text)->i64 { request_adoption(document) }
fn result(id:i64)->Text { adoption_result(id) }
"#;
const FIELD: &str = "counter::Sample.previous";

fn edit(base: &Release, from: &str, to: &str) -> Release {
    let mut files = base.project_files().unwrap();
    let file = files
        .iter_mut()
        .find(|file| file.path == "counter.fox")
        .unwrap();
    assert!(file.text.contains(from));
    file.text = file.text.replace(from, to);
    base.with_project_files(&files, &Default::default(), &json!([]))
        .unwrap()
}

fn versions() -> [Release; 4] {
    let initial = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        text: SOURCE.replace('\n', "\r\n"),
        is_mod: false,
    }])
    .unwrap();
    let text = edit(&initial, "fn amount", "// 仍沿用原声明\r\nfn amount");
    assert_eq!(initial.version(), text.version());
    assert_ne!(initial.project_revision(), text.project_revision());
    let text = Release::decode(&text.encode().unwrap()).unwrap();
    let updated = edit(&text, "{ 2 }", "{ 4 }");
    assert_ne!(text.version(), updated.version());
    let competing = edit(&initial, "{ 2 }", "{ 6 }");
    [initial, text, updated, competing]
}

fn same(actual: &Release, expected: &Release) {
    assert_eq!(actual.version(), expected.version());
    assert_eq!(actual.project_revision(), expected.project_revision());
    assert_eq!(
        actual.project_files().unwrap(),
        expected.project_files().unwrap()
    );
}

fn bad() -> Migration {
    Migration::default().convert("counter::total", "counter::total", "counter::fail")
}

fn failed_conversion(error: Error, active: &Release, candidate: &Release) {
    let Error::Failed(message) = error else {
        panic!("迁移故障应归入 Failed");
    };
    assert!(message.contains("DivideZero"), "{message}");
    assert!(message.contains(candidate.version()), "{message}");
    assert!(
        message.contains(candidate.project_revision().unwrap()),
        "{message}"
    );
    assert!(!message.contains(active.project_revision().unwrap()));
    // 计入候选才插入的注释行，从表达式开头计列。
    assert!(message.contains("counter.fox:10:23"), "{message}");
}

fn request(base: &Release) -> Value {
    let change = base
        .change(&json!([{"revise":"counter::amount","body":"{ 8 }"}]))
        .unwrap();
    Value::String(serde_json::to_string(&change).unwrap())
}

fn stale_status(result: Value, text: &Release) {
    let result: Value = serde_json::from_str(result.as_str().unwrap()).unwrap();
    assert_eq!(result["status"], "Stale", "{result}");
    assert_eq!(result["version"], text.version());
    assert_eq!(result["projectRevision"], text.project_revision().unwrap());
    assert_eq!(result["generation"], 1);
}

fn branch_edited(original: &Release, branch: &Release, result: Value) {
    let result: Value = serde_json::from_str(result.as_str().unwrap()).unwrap();
    assert_eq!(result["status"], "Adopted", "{result}");
    assert_eq!(result["version"], branch.version());
    assert_eq!(
        result["projectRevision"],
        branch.project_revision().unwrap()
    );
    assert_eq!(result["generation"], 1);
    assert_eq!(
        branch.project_parent(),
        Some((original.version(), original.project_revision().unwrap()))
    );
    let mut files = original.project_files().unwrap();
    let file = files.iter_mut().find(|f| f.path == "counter.fox").unwrap();
    file.text = file.text.replace("{ 4 }", "{ 8 }");
    assert_eq!(branch.project_files().unwrap(), files);
}

fn observed(report: Value, project: &Release) {
    let revision = project.project_revision().unwrap();
    assert_eq!(report["projectRevision"], revision);
    let window = &report["writers"]["observed"];
    assert_eq!(window["projectRevision"], revision, "{report}");
    assert_eq!(window["generation"], 0);
    assert_eq!(window["segments"][0]["entry"], "counter::step");
}

#[test]
fn reference_pairs_the_actual_files_with_the_plan_and_the_trial() {
    let [base, text, updated, competing] = versions();
    let mut live = base.instantiate().unwrap();
    let mut other = base.instantiate().unwrap();
    live.observe_field(FIELD, 1).unwrap();
    assert_eq!(live.invoke("counter::step", &[]).unwrap(), 2);
    observed(live.inspect(FIELD).unwrap(), &base);
    let broken = live.prepare_project(&base, &text, bad()).unwrap();
    failed_conversion(live.adopt(&broken).unwrap_err(), &base, &text);
    same(live.current_release().unwrap(), &base);
    assert_eq!(live.generation(), 0);
    assert_eq!(live.value("counter::total"), Some(json!(2)));
    let pending = live
        .prepare_project(&base, &competing, Migration::default())
        .unwrap();
    let plan = live
        .prepare_project(&base, &text, Migration::default())
        .unwrap();
    let old = live.pin("before note");
    assert_eq!(
        plan.report()["projectRevision"],
        text.project_revision().unwrap()
    );
    assert_eq!(other.adopt(&plan), Err(Error::Invalid));
    live.adopt(&plan).unwrap();
    same(live.current_release().unwrap(), &text);
    assert!(live.inspect(FIELD).unwrap()["writers"]["observed"].is_null());
    assert_eq!(
        live.root_index()["projectRevision"],
        text.project_revision().unwrap()
    );
    same(old.revision.release().unwrap(), &base);
    assert_eq!(live.generation(), 1);
    assert_eq!(live.adopt(&pending), Err(Error::Stale));
    assert!(matches!(
        live.prepare_project(&base, &competing, Migration::default()),
        Err(Error::Stale)
    ));
    assert!(matches!(
        live.prepare_project(&text, &competing, Migration::default()),
        Err(Error::Conflict(_))
    ));
    let ticket = live.invoke("counter::submit", &[request(&base)]).unwrap();
    stale_status(live.invoke("counter::result", &[ticket]).unwrap(), &text);
    let change = text
        .change(&json!([{"revise":"counter::amount","body":"{ 6 }"}]))
        .unwrap();
    let expected = text.derive(&change).unwrap();
    let other_text = edit(&expected, "沿用原声明", "保留原声明");
    assert_eq!(expected.version(), other_text.version());
    assert_ne!(expected.project_revision(), other_text.project_revision());
    let revision = Revision::from_release(&other_text).unwrap();
    assert!(matches!(
        live.prepare_change(&text, &change, &revision, Migration::default()),
        Err(Error::Conflict(_))
    ));

    let broken = live.prepare_project(&text, &updated, bad()).unwrap();
    failed_conversion(live.adopt(&broken).unwrap_err(), &text, &updated);
    same(live.current_release().unwrap(), &text);
    assert_eq!(live.value("counter::total"), Some(json!(2)));
    let mut next = live
        .prepare_project(&text, &updated, Migration::default())
        .unwrap();
    live.preview(&mut next).unwrap();
    let mut fork = live.trial(&next, None).unwrap();
    let id = fork
        .invoke("counter::submit", &[request(&updated)])
        .unwrap();
    let result = fork.invoke("counter::result", &[id]).unwrap();
    branch_edited(&updated, fork.current_release().unwrap(), result);
    assert_eq!(live.promote(&fork), Err(Error::Stale));
    same(live.current_release().unwrap(), &text);
    let mut branch = live.trial(&next, None).unwrap();
    same(branch.current_release().unwrap(), &updated);
    assert_eq!(branch.invoke("counter::step", &[]).unwrap(), 6);
    assert_eq!(live.invoke("counter::step", &[]).unwrap(), 4);
    assert_eq!(live.adopt(&next), Err(Error::Stale));
    live.promote(&branch).unwrap();
    assert_eq!(live.generation(), 2);
    same(live.current_release().unwrap(), &updated);
    assert_eq!(live.invoke("counter::step", &[]).unwrap(), 8);
    assert_eq!(live.promote(&branch), Err(Error::Stale));
    let repeat = live
        .prepare_project(&updated, &updated, Migration::default())
        .unwrap();
    live.adopt(&repeat).unwrap();
    same(live.current_release().unwrap(), &updated);
    assert_eq!(live.generation(), 3);
    assert_eq!(live.adopt(&repeat), Err(Error::Stale));
}

fn saved(text: &str) -> Checkpoint {
    Checkpoint::decode(text.as_bytes()).unwrap()
}

#[test]
fn same_program_different_source_keeps_independent_checkpoints_and_exports() {
    let [base, text, updated, competing] = versions();
    let another = edit(&updated, "沿用原声明", "保持原声明");
    assert_eq!(another.version(), updated.version());
    assert_ne!(another.project_revision(), updated.project_revision());
    let root = std::env::temp_dir().join(format!("faux-project-life-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app = Rc::new(
            Executable::build_program(base.clone(), Default::default(), &root, profile).unwrap(),
        );
        let mut live = Instance::shared(app.clone()).unwrap();
        live.observe_field(FIELD, 1).unwrap();
        assert_eq!(live.invoke("counter::step", &[]).unwrap(), 2);
        observed(live.inspect(FIELD).unwrap(), &base);
        let initial = live.checkpoint().unwrap().encode().unwrap();
        let broken = live.prepare_project(&base, &text, bad()).unwrap();
        failed_conversion(live.adopt(broken).unwrap_err(), &base, &text);
        same(live.current_release(), &base);
        assert_eq!(live.checkpoint().unwrap().encode().unwrap(), initial);
        let pending = live
            .prepare_project_async(&base, &competing, Migration::default())
            .unwrap();
        let draft = live
            .prepare_project(&base, &competing, Migration::default())
            .unwrap();
        let old_branch = live.trial(&draft, None).unwrap();
        let note = live
            .prepare_project(&base, &text, Migration::default())
            .unwrap();
        assert_eq!(note.report().execution_id, app.report().execution_id);
        assert_eq!(
            note.report().project_revision.as_deref(),
            text.project_revision()
        );
        assert!(note.report().compiled.is_empty() && note.report().bytecode.is_empty());
        assert!(note.report().aot.contains("counter::amount"));
        let pinned = live.pin("before note");
        live.adopt(note).unwrap();
        same(live.current_release(), &text);
        assert!(live.inspect(FIELD).unwrap()["writers"]["observed"].is_null());
        assert_eq!(
            live.root_index()["projectRevision"],
            text.project_revision().unwrap()
        );
        same(pinned.executable().release(), &base);
        assert_eq!(live.generation(), 1);
        assert_eq!(live.adopt(pending.finish().unwrap()), Err(Error::Stale));
        assert_eq!(live.promote(&old_branch), Err(Error::Stale));
        assert!(matches!(
            live.prepare_project(&base, &competing, Migration::default()),
            Err(Error::Stale)
        ));
        assert!(matches!(
            live.prepare_project_async(&text, &competing, Migration::default()),
            Err(Error::Conflict(_))
        ));
        let ticket = live.invoke("counter::submit", &[request(&base)]).unwrap();
        stale_status(live.invoke("counter::result", &[ticket]).unwrap(), &text);
        let annotated = live.checkpoint().unwrap().encode().unwrap();
        assert!(matches!(
            Instance::restore(live.executable().clone(), saved(&initial)),
            Err(Error::Stale)
        ));
        assert!(matches!(
            Instance::restore(app.clone(), saved(&annotated)),
            Err(Error::Stale)
        ));
        let mut legacy: Value = serde_json::from_str(&initial).unwrap();
        assert_eq!(legacy["version"], base.version());
        assert_eq!(legacy["projectRevision"], base.project_revision().unwrap());
        legacy["version"] = json!(updated.version());
        assert!(matches!(
            Instance::restore(app.clone(), saved(&legacy.to_string())),
            Err(Error::Stale)
        ));
        legacy.as_object_mut().unwrap().remove("version");
        legacy.as_object_mut().unwrap().remove("projectRevision");
        assert!(matches!(
            Instance::restore(app.clone(), saved(&legacy.to_string())),
            Err(Error::Stale)
        ));
        let plain = Rc::new(app.prepare(base.without_project()).unwrap());
        let mut legacy_live = Instance::restore(plain, saved(&legacy.to_string())).unwrap();
        let legacy_output: Value =
            serde_json::from_str(&legacy_live.checkpoint().unwrap().encode().unwrap()).unwrap();
        assert_eq!(legacy_output, legacy);
        assert_eq!(legacy_live.invoke("counter::step", &[]).unwrap(), 4);

        let broken = live.prepare_project(&text, &updated, bad()).unwrap();
        failed_conversion(live.adopt(broken).unwrap_err(), &text, &updated);
        let plan = live
            .prepare_project_async(&text, &updated, Migration::default())
            .unwrap()
            .finish()
            .unwrap();
        let busy = live.hold(Hold::Callback, "request");
        assert!(matches!(live.adopt(&plan), Err(Error::Blocked(_))));
        same(live.current_release(), &text);
        assert_eq!(live.generation(), 1);
        assert_eq!(live.snapshot().resources["counter::total"], 2);
        let saved_dir = root.join(format!("before-{profile:?}"));
        live.executable().export(&saved_dir).unwrap();
        same(&Publication::read(&saved_dir).unwrap().release, &text);
        let reopened = Rc::new(Executable::load(&saved_dir, profile).unwrap());
        let mut restarted = Instance::restore(reopened, saved(&annotated)).unwrap();
        same(restarted.current_release(), &text);
        assert_eq!(restarted.generation(), 1);
        assert_eq!(restarted.adopt(&plan), Err(Error::Invalid));
        assert_eq!(restarted.invoke("counter::step", &[]).unwrap(), 4);
        drop(busy);
        let mut fork = live.trial(&plan, None).unwrap();
        let id = fork
            .work("counter::submit", &[request(&updated)])
            .unwrap()
            .unwrap();
        let result = fork.work("counter::result", &[id]).unwrap().unwrap();
        branch_edited(&updated, fork.current_release(), result);
        assert_eq!(live.promote(&fork), Err(Error::Stale));
        same(live.current_release(), &text);
        let mut branch = live.trial(&plan, None).unwrap();
        same(branch.current_release(), &updated);
        assert_eq!(branch.work("counter::step", &[]).unwrap(), Some(json!(6)));
        assert_eq!(live.invoke("counter::step", &[]).unwrap(), 4);
        live.promote(&branch).unwrap();
        same(live.current_release(), &updated);
        assert_eq!(live.generation(), 2);
        assert_eq!(live.invoke("counter::step", &[]).unwrap(), 8);
        assert_eq!(live.adopt(&plan), Err(Error::Stale));
        same(&Publication::read(&saved_dir).unwrap().release, &text);

        // 只改工程时，先前修改过的入口也须复用所有仍有效的机器码。
        let next_note = live
            .prepare_project(&updated, &another, Migration::default())
            .unwrap();
        assert!(next_note.report().compiled.is_empty());
        match profile {
            Profile::Jit => {
                assert!(next_note.report().reused_jit.contains("counter::amount"));
                assert!(next_note.report().bytecode.is_empty());
            }
            Profile::Interpreter => {
                assert!(next_note.report().bytecode.contains_key("counter::amount"))
            }
        }
        let repeat = live
            .prepare_project(&updated, &updated, Migration::default())
            .unwrap();
        live.adopt(&repeat).unwrap();
        same(live.current_release(), &updated);
        assert_eq!(live.generation(), 3);
        assert_eq!(live.adopt(next_note), Err(Error::Stale));
        let next_note = live
            .prepare_project(&updated, &another, Migration::default())
            .unwrap();
        live.adopt(next_note).unwrap();
        same(live.current_release(), &another);
        assert_eq!(live.generation(), 4);
        assert_eq!(live.invoke("counter::step", &[]).unwrap(), 12);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saved_work_keeps_the_source_it_read_even_if_collection_waits_for_an_update() {
    let base = Release::compile_project(&[SourceFile {
        path: "counter.fox".into(),
        is_mod: false,
        text: r#"module std.shell : sim
extern struct SaveSlot
extern unique struct SaveTicket
extern struct WorldSnapshot
extern fn SaveSlot.custom(path:Text)->SaveSlot
extern fn snapshot()->WorldSnapshot
extern fn save_ticket(slot:SaveSlot)->SaveTicket
extern fn write_save(ticket:own SaveTicket, slot:SaveSlot, state:WorldSnapshot)
var total:i32 = 0
fn save()->i32 {
    total += 1
    let slot=SaveSlot.custom("counter")
    with t=save_ticket(slot) { write_save(move t,slot,snapshot()) }
    total
}"#
        .into(),
    }])
    .unwrap();
    let next = edit(&base, "var total", "// 计数值\nvar total");
    assert_eq!(base.version(), next.version());
    assert_ne!(base.project_revision(), next.project_revision());
    let check = |requests: Vec<faux_pipeline::evolution::SaveRequest>| {
        assert_eq!(requests.len(), 2);
        for (generation, release) in [&base, &next].into_iter().enumerate() {
            let issued = &requests[generation];
            assert_eq!(issued.generation, generation as u64);
            assert_eq!(issued.version.as_deref(), Some(release.version()));
            assert_eq!(
                issued.project_revision.as_deref(),
                release.project_revision()
            );
            assert!(issued.snapshot.is_some(), "{issued:?}");
        }
    };
    let mut reference = base.instantiate().unwrap();
    assert_eq!(reference.invoke("std.shell::save", &[]).unwrap(), 1);
    let plan = reference
        .prepare_project(&base, &next, Migration::default())
        .unwrap();
    reference.adopt(&plan).unwrap();
    assert_eq!(reference.invoke("std.shell::save", &[]).unwrap(), 2);
    check(reference.take_saves());
    let cache = std::env::temp_dir().join(format!("faux-project-saves-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(app).unwrap();
        assert_eq!(live.invoke("std.shell::save", &[]).unwrap(), 1);
        let plan = live
            .prepare_project(&base, &next, Migration::default())
            .unwrap();
        live.adopt(plan).unwrap();
        assert_eq!(live.invoke("std.shell::save", &[]).unwrap(), 2);
        assert!(matches!(live.checkpoint(), Err(Error::Blocked(_))));
        check(live.take_saves());
        assert!(live.checkpoint().is_ok());
    }
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn direct_preparation_checks_source_ancestry_and_an_explicit_archive_can_restore_history() {
    let [base, text, _, _] = versions();
    let extra = [SourceFile {
        path: "bonus.fox".into(),
        text: "module bonus : sim\nfn fixed()->i32 { 4 }".into(),
        is_mod: true,
    }];
    let stale = base.append(&extra).unwrap();
    let right = text.append(&extra).unwrap();
    assert_eq!(stale.version(), right.version());
    assert_ne!(stale.project_revision(), right.project_revision());
    let old = Revision::from_release(&stale).unwrap();
    let current = Revision::from_release(&text).unwrap();
    let added = Revision::from_release(&right).unwrap();
    let mut live = text.instantiate().unwrap();
    assert!(matches!(live.prepare(&old), Err(Error::Conflict(_))));
    let plan = live.prepare(&added).unwrap();
    live.adopt(&plan).unwrap();
    same(live.current_release().unwrap(), &right);
    let rollback = live
        .prepare_rollback(&current, Migration::default())
        .unwrap();
    live.adopt(&rollback).unwrap();
    same(live.current_release().unwrap(), &text);
    let archive = live.prepare_release(&base, Migration::default()).unwrap();
    live.adopt(&archive).unwrap();
    same(live.current_release().unwrap(), &base);
    assert_eq!(live.adopt(&archive), Err(Error::Stale));

    let cache = std::env::temp_dir().join(format!("faux-project-history-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let app =
            Executable::build_program(text.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(app).unwrap();
        for invalid in [&stale, &base, &text.without_project()] {
            assert!(matches!(
                live.prepare(invalid.clone(), Migration::default()),
                Err(Error::Conflict(_))
            ));
            assert!(matches!(
                live.prepare_async(invalid.clone(), Migration::default()),
                Err(Error::Conflict(_))
            ));
        }
        let plan = live
            .prepare_async(right.clone(), Migration::default())
            .unwrap()
            .finish()
            .unwrap();
        live.adopt(plan).unwrap();
        same(live.current_release(), &right);
        let rollback = live
            .prepare_release_async(text.clone(), Migration::default())
            .unwrap()
            .finish()
            .unwrap();
        live.adopt(rollback).unwrap();
        same(live.current_release(), &text);
        let archive = live
            .prepare_release(base.clone(), Migration::default())
            .unwrap();
        live.adopt(&archive).unwrap();
        same(live.current_release(), &base);
        assert_eq!(live.adopt(&archive), Err(Error::Stale));
        let detached = live
            .prepare_release(base.without_project(), Migration::default())
            .unwrap();
        live.adopt(detached).unwrap();
        assert!(live.current_release().project_revision().is_none());
        assert!(matches!(
            live.prepare(base.clone(), Migration::default()),
            Err(Error::Conflict(_))
        ));
        let attach = live
            .prepare_release(base.clone(), Migration::default())
            .unwrap();
        live.adopt(attach).unwrap();
        same(live.current_release(), &base);
        assert_eq!(live.invoke("counter::step", &[]).unwrap(), 2);
    }
    fs::remove_dir_all(cache).unwrap();
}
