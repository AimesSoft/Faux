//! 现有值按规范键重建，旧消息保留注册时的来源契约。
use faux::SourceFile;
use faux_native::delivery::{Executable, Instance, Profile};
use faux_pipeline::{
    evolution::{Error, Migration, Revision},
    release::Release,
};
use serde_json::json;

const CATALOGUE: &str = r#"module catalogue : sim
registry Price:i32
define Price.start=1
var current:Id<Price> = Price.start
var scores:OrderedMap<(Id<Price>,i32),i32> = OrderedMap()
fn read()->i32 { Price[current] }
fn quote(id:Id<Price>)->i32 { Price[id] }
fn sorted()->i32 { var n=0; for (_,score) in scores { n=n*10+score }; n }
fn reset() { current=Price.start }
"#;
const SECOND: &str = r#"module second : sim
use catalogue.*
define Price.special=7
fn choose() { current=Price.special }
fn seed() { scores[(Price.special,2)]=7; scores[(Price.start,1)]=1 }
"#;
const CURRENT: &str = "catalogue::current";
const SCORES: &str = "catalogue::scores";

fn program(text: &str) -> Release {
    Release::compile(&faux::library::complete(vec![SourceFile {
        path: "base.fox".into(),
        text: text.into(),
        is_mod: false,
    }]))
    .unwrap()
}

fn blocked(result: Result<(), Error>, root: &str, reason: &str) {
    assert!(
        matches!(&result, Err(Error::Blocked(paths))
        if paths.iter().any(|p|p.contains(root) && p.contains(reason))),
        "{result:?}"
    );
}

#[test]
fn conversion_reads_payload_variant_keys_in_their_original_order() {
    let root = program("module host : sim\nfn ready()->bool { true }");
    let old = r#"module ranks : sim
enum Rank { Z(i32), A(i32) }
var scores:OrderedMap<Rank,i32> = OrderedMap()
fn seed() { scores[Rank.A(0)]=2; scores[Rank.Z(0)]=1 }
fn read()->i32 { var n=0; for (_,v) in scores { n=n*10+v }; n }
"#;
    let new = r#"module ranks : sim
enum Rank { A(i32), Z(i32) }
enum Legacy { Z(i32), A(i32) }
var total:i32=0
fn wrong(xs:OrderedMap<Rank,i32>)->i32 { var n=0; for (_,v) in xs { n=n*10+v }; n }
fn upgrade(xs:OrderedMap<Legacy,i32>)->i32 { var n=0; for (_,v) in xs { n=n*10+v }; n }
"#;
    let base = root.edit(&json!([{"add":old}])).unwrap();
    let change = base
        .change(&json!([{"remove":"ranks"},{"add":new}]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let revision = Revision::from_release(&next).unwrap();
    let transform = |f| Migration::default().convert("ranks::scores", "ranks::total", f);
    let mut reference = base.instantiate().unwrap();
    let cache = std::env::temp_dir().join(format!("faux-legacy-keys-{}", std::process::id()));
    for profile in [Profile::Interpreter, Profile::Jit] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &cache, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let wrong = live
            .prepare(next.clone(), transform("ranks::wrong"))
            .unwrap();
        for value in [0, 12] {
            if value > 0 {
                live.invoke("ranks::seed", &[]).unwrap();
            }
            blocked(live.adopt(&wrong), "ranks::wrong", "旧布局");
            assert_eq!(live.generation(), 0);
            assert_eq!(live.invoke("ranks::read", &[]).unwrap(), value);
        }
        let good = live
            .prepare(next.clone(), transform("ranks::upgrade"))
            .unwrap();
        live.adopt(good).unwrap();
        assert_eq!(live.snapshot().resources["ranks::total"], 12);
    }
    reference.call("ranks::seed").unwrap();
    let plan = |f| {
        reference
            .prepare_change(&base, &change, &revision, transform(f))
            .unwrap()
    };
    let (wrong, good) = (plan("ranks::wrong"), plan("ranks::upgrade"));
    blocked(reference.adopt(&wrong), "ranks::wrong", "旧布局");
    assert_eq!(reference.invoke("ranks::read", &[]).unwrap(), 12);
    reference.adopt(&good).unwrap();
    assert_eq!(reference.value("ranks::total"), Some(json!(12)));
    std::fs::remove_dir_all(cache).unwrap();
}

#[test]
fn module_only_revisions_use_the_checked_prefix_or_the_supplied_change_origins() {
    let root = program(CATALOGUE);
    let base = root.edit(&json!([{"add":SECOND}])).unwrap();
    let extend = base
        .edit(&json!([{"add":"module more : sim\nuse catalogue.*\ndefine Price.extra=5"}]))
        .unwrap();
    let replace = base
        .change(&json!([{"remove":"second"}, {"add":SECOND.replace("=7","=9")}]))
        .unwrap();
    let rebuilt = base.derive(&replace).unwrap();
    let bare = |release: &Release| {
        Revision::from_modules(release.modules().to_vec(), release.hosts()).unwrap()
    };
    let start = bare(&base);
    let mut reference = faux_pipeline::evolution::Instance::new(&start).unwrap();
    reference.invoke("second::choose", &[]).unwrap();
    for next in [bare(&rebuilt), Revision::from_release(&rebuilt).unwrap()] {
        let plan = reference
            .prepare_change(&base, &replace, &next, Migration::default())
            .unwrap();
        blocked(reference.adopt(&plan), CURRENT, "同名异源");
    }
    let next = start.derive_release(&extend).unwrap();
    reference.adopt(&reference.prepare(&next).unwrap()).unwrap();
    assert_eq!(reference.invoke("catalogue::read", &[]).unwrap(), 7);
}

#[test]
fn surviving_registry_ids_keep_their_actual_binding_across_installation_and_restart() {
    let root = program(CATALOGUE);
    let base = root.edit(&json!([{"add":SECOND}])).unwrap();
    let add = base
        .change(&json!([{"add":"module extra : sim\nuse catalogue.*\ndefine Price.third=5"}]))
        .unwrap();
    let extended = base.derive(&add).unwrap();
    let replace = base
        .change(&json!([{"remove":"second"}, {"add":SECOND.replace("=7","=9")}]))
        .unwrap();
    let rebuilt = base.derive(&replace).unwrap();
    let reset = Migration::default().initialize(CURRENT).initialize(SCORES);
    let mut reference = base.instantiate().unwrap();
    let next = Revision::from_release(&rebuilt).unwrap();
    let message = reference.register_entry("catalogue::quote").unwrap();
    reference.invoke("second::choose", &[]).unwrap();
    reference.invoke("second::seed", &[]).unwrap();
    let plan = reference
        .prepare_change(&base, &replace, &next, Migration::default())
        .unwrap();
    blocked(reference.adopt(&plan), CURRENT, "同名异源");
    assert_eq!(reference.generation(), 0);
    assert_eq!(reference.invoke("catalogue::read", &[]).unwrap(), 7);
    reference.invoke("catalogue::reset", &[]).unwrap();
    blocked(reference.adopt(&plan), SCORES, "同名异源");
    let plan = reference
        .prepare_change(&base, &replace, &next, reset.clone())
        .unwrap();
    reference.adopt(&plan).unwrap();
    assert_eq!(
        reference.deliver(&message, &[json!("special")]),
        Err(Error::Stale)
    );
    assert_eq!(
        reference
            .invoke("catalogue::quote", &[json!("special")])
            .unwrap(),
        9
    );
    let dir = std::env::temp_dir().join(format!("faux-registry-migrate-{}", std::process::id()));
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        live.invoke("second::choose", &[]).unwrap();
        live.invoke("second::seed", &[]).unwrap();
        let selection = live.handle(CURRENT, &[]).unwrap();
        let initial = live.snapshot().resources;
        let removal = live.prepare(root.clone(), Migration::default()).unwrap();
        blocked(live.adopt(removal), CURRENT, "special");
        assert_eq!(live.generation(), 0);
        assert_eq!(live.snapshot().resources, initial);
        let plan = live
            .prepare_async(extended.clone(), Migration::default())
            .unwrap()
            .finish()
            .unwrap();
        live.adopt(plan).unwrap();
        assert_eq!(live.resolve(&selection).unwrap(), "special");
        assert_eq!(live.invoke("catalogue::read", &[]).unwrap(), 7);
        assert_eq!(live.invoke("catalogue::sorted", &[]).unwrap(), 17);
        let saved = serde_json::to_vec(&live.checkpoint().unwrap()).unwrap();
        let mut live = Instance::restore(
            live.executable().clone(),
            serde_json::from_slice(&saved).unwrap(),
        )
        .unwrap();
        assert_eq!(live.snapshot().resources, initial);
        live.adopt(live.prepare(base.clone(), Migration::default()).unwrap())
            .unwrap();
        let selection = live.handle(CURRENT, &[]).unwrap();
        let scores = live.handle(SCORES, &[]).unwrap();
        let message = live.register_entry("catalogue::quote").unwrap();
        let generation = live.generation();
        let mut plan = live.prepare(rebuilt.clone(), Migration::default()).unwrap();
        blocked(live.preview(&mut plan).map(drop), CURRENT, "同名异源");
        blocked(live.adopt(&plan), CURRENT, "同名异源");
        assert_eq!(live.generation(), generation);
        assert_eq!(live.snapshot().resources, initial);
        assert_eq!(live.deliver(&message, &[json!("special")]).unwrap(), 7);
        live.invoke("catalogue::reset", &[]).unwrap();
        blocked(live.adopt(&plan), SCORES, "同名异源");
        assert_eq!(live.invoke("catalogue::sorted", &[]).unwrap(), 17);
        live.adopt(live.prepare(rebuilt.clone(), reset.clone()).unwrap())
            .unwrap();
        assert_eq!(live.resolve(&selection), Err(Error::Stale));
        assert_eq!(live.resolve(&scores), Err(Error::Stale));
        assert_eq!(
            live.deliver(&message, &[json!("special")]),
            Err(Error::Stale)
        );
        assert_eq!(live.invoke("catalogue::read", &[]).unwrap(), 1);
        assert_eq!(
            live.invoke("catalogue::quote", &[json!("special")])
                .unwrap(),
            9
        );
        let update = rebuilt.inspect("catalogue::Price").unwrap();
        let owner = update["registrations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["entry"] == "special")
            .unwrap()["valueOwner"]
            .clone();
        let revision = rebuilt
            .edit(&json!([{"revise":owner,"body":"{ 12 }"}]))
            .unwrap();
        let message = live.register_entry("catalogue::quote").unwrap();
        live.invoke("second::choose", &[]).unwrap();
        live.adopt(live.prepare(revision, Migration::default()).unwrap())
            .unwrap();
        assert_eq!(live.deliver(&message, &[json!("special")]).unwrap(), 12);
        assert_eq!(live.invoke("catalogue::read", &[]).unwrap(), 12);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn generated_keys_require_the_same_contributor_and_stable_key_order() {
    let host = program(
        r#"module terms : sim
stage price
registry Costs:i32
var rows:OrderedMap<Id<Costs>, i32> = OrderedMap()
fn populate() { for (k,n) in Costs { rows[k]=n } }
fn sorted()->i32 { var n=0; for (_,score) in rows { n=n*10+score }; n }
"#,
    );
    let offer = r#"module taxes : sim
use terms.*
generate supply in price {
    let label="new"
    define Costs[label]=2
    define Costs["old"]=1
}"#;
    let base = host.edit(&json!([{"add":offer}])).unwrap();
    let reordered = json!([{"revise":"taxes::supply","body":r#"{
        let label="new"
        define Costs["old"]=1
        define Costs[label]=2
    }"#}]);
    let alternate = json!([{"remove":"taxes"},{"add":offer.replace("=2","=9")}]);
    let changed = json!([{"revise":"taxes::supply","body":r#"{
        let label="new"
        define Costs[label]=9
        define Costs["old"]=1
    }"#}]);
    let mut reference = base.instantiate().unwrap();
    reference.invoke("terms::populate", &[]).unwrap();
    assert_eq!(reference.invoke("terms::sorted", &[]).unwrap(), 21);
    for (edits, reason) in [(reordered, "键布局"), (alternate, "同名异源")] {
        let change = base.change(&edits).unwrap();
        let next = Revision::from_release(&base.derive(&change).unwrap()).unwrap();
        let plan = reference
            .prepare_change(&base, &change, &next, Migration::default())
            .unwrap();
        blocked(reference.adopt(&plan), "terms::rows", reason);
        assert_eq!(reference.generation(), 0);
        assert_eq!(reference.invoke("terms::sorted", &[]).unwrap(), 21);
    }
    let change = base.change(&changed).unwrap();
    let next = Revision::from_release(&base.derive(&change).unwrap()).unwrap();
    let plan = reference
        .prepare_change(&base, &change, &next, Migration::default())
        .unwrap();
    reference.adopt(&plan).unwrap();
    assert_eq!(reference.invoke("terms::sorted", &[]).unwrap(), 21);
    reference.invoke("terms::populate", &[]).unwrap();
    assert_eq!(reference.invoke("terms::sorted", &[]).unwrap(), 91);
}

#[test]
fn conversions_must_read_registry_ids_with_their_original_bindings() {
    let root = program(CATALOGUE);
    let base = root.edit(&json!([{"add":SECOND}])).unwrap();
    let upgrade = r#"module upgrade : sim
use catalogue.*
fn keep(id:Id<Price>)->Id<Price> { id }
fn copy(xs:OrderedMap<(Id<Price>,i32),i32>)->OrderedMap<(Id<Price>,i32),i32> { xs.clone() }
"#;
    let change = base
        .change(&json!([
            {"remove":"second"},
            {"add":SECOND.replace("=7","=9")},
            {"add":upgrade}
        ]))
        .unwrap();
    let next = base.derive(&change).unwrap();
    let migration = Migration::default()
        .convert(CURRENT, CURRENT, "upgrade::keep")
        .convert(SCORES, SCORES, "upgrade::copy");
    let removed = base
        .edit(&json!([{"remove":"second"},{"add":upgrade}]))
        .unwrap();
    let added = base
        .edit(&json!([
            {"add":upgrade},
            {"add":"module more : sim\nuse catalogue.*\ndefine Price.extra=2"}
        ]))
        .unwrap();
    let revision = Revision::from_release(&next).unwrap();
    let mut reference = base.instantiate().unwrap();
    let plan = reference
        .prepare_change(&base, &change, &revision, migration.clone())
        .unwrap();
    reference.invoke("second::choose", &[]).unwrap();
    reference.invoke("second::seed", &[]).unwrap();
    blocked(reference.adopt(&plan), CURRENT, "同名异源");
    assert_eq!(reference.invoke("catalogue::read", &[]).unwrap(), 7);
    reference.invoke("catalogue::reset", &[]).unwrap();
    blocked(reference.adopt(&plan), SCORES, "同名异源");
    assert_eq!(reference.generation(), 0);
    assert_eq!(reference.invoke("catalogue::sorted", &[]).unwrap(), 17);

    let dir = std::env::temp_dir().join(format!("faux-registry-input-{}", std::process::id()));
    for profile in [Profile::Jit, Profile::Interpreter] {
        let exe =
            Executable::build_program(base.clone(), Default::default(), &dir, profile).unwrap();
        let mut live = Instance::new(exe).unwrap();
        let handle = live.handle(CURRENT, &[]).unwrap();
        let mut plan = live
            .prepare_async(next.clone(), migration.clone())
            .unwrap()
            .finish()
            .unwrap();
        live.invoke("second::choose", &[]).unwrap();
        live.invoke("second::seed", &[]).unwrap();
        blocked(live.preview(&mut plan).map(drop), CURRENT, "同名异源");
        for root in [CURRENT, SCORES] {
            faux_vm::count::start();
            let result = live.adopt(&plan);
            let stats = faux_vm::count::take();
            blocked(result, root, "同名异源");
            assert_eq!((stats.native_calls, stats.ops), (0, 0));
            assert_eq!(live.generation(), 0);
            assert_eq!(live.invoke("catalogue::sorted", &[]).unwrap(), 17);
            if root == CURRENT {
                assert_eq!(live.resolve(&handle).unwrap(), "special");
                assert_eq!(live.invoke("catalogue::read", &[]).unwrap(), 7);
                live.invoke("catalogue::reset", &[]).unwrap();
            }
        }
        let mut fresh = Instance::shared(live.executable().clone()).unwrap();
        let deleted = live.prepare(removed.clone(), migration.clone()).unwrap();
        blocked(live.adopt(deleted), SCORES, "已移除");
        assert_eq!(live.generation(), 0);
        let extended = live.prepare(added.clone(), migration.clone()).unwrap();
        live.adopt(extended).unwrap();
        assert_eq!(live.invoke("catalogue::sorted", &[]).unwrap(), 17);
        assert_eq!(
            live.invoke("catalogue::quote", &[json!("extra")]).unwrap(),
            2
        );
        // 新实例只留下同源的 start，未使用的另一条登记不应阻塞转换。
        fresh
            .adopt(fresh.prepare(next.clone(), migration.clone()).unwrap())
            .unwrap();
        assert_eq!(fresh.invoke("catalogue::read", &[]).unwrap(), 1);
        fresh.invoke("second::choose", &[]).unwrap();
        assert_eq!(fresh.invoke("catalogue::read", &[]).unwrap(), 9);
        let deleted = fresh.prepare(removed.clone(), migration.clone()).unwrap();
        blocked(fresh.adopt(&deleted), CURRENT, "已移除");
        fresh.invoke("catalogue::reset", &[]).unwrap();
        fresh.adopt(deleted).unwrap();
        assert_eq!(fresh.invoke("catalogue::read", &[]).unwrap(), 1);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
