use faux::SourceFile;
use faux_exec::abi::Fact;
use faux_native::delivery::{Executable, Profile};
use faux_pipeline::release::Release;
use serde_json::json;

#[test]
fn lost_aot_candidates_trace_back_to_the_original_edit_after_another_edit_and_reload() {
    let root = std::env::temp_dir().join(format!("faux-revised-candidate-{}", std::process::id()));
    let initial = Release::compile(&[SourceFile {
        path: "rates.fx".into(),
        text: "module rates : sim
fn unit(x:i32)->i32 { x+1 }
fn price(x:i32)->i32 { unit(x)*3 }
fn unrelated(x:i32)->i32 { x+41 }
fn quote(x:i32)->i32 { price(x)+price(x+1) }"
            .into(),
        is_mod: false,
    }])
    .unwrap();
    let unit = "rates::unit";
    let one = initial
        .edit(&json!([{"revise":unit,"body":"{ x * 2 }"}]))
        .unwrap();
    let two = one
        .edit(&json!([{"revise":"rates::unrelated","body":"{ 41 - x }"}]))
        .unwrap();
    let package = root.join("app");
    for profile in [Profile::Interpreter, Profile::Jit] {
        let base =
            Executable::build_program(initial.clone(), Default::default(), &root, profile).unwrap();
        let first = base.prepare(one.clone()).unwrap();
        let next = first.prepare(two.clone()).unwrap();
        next.export(&package).unwrap();
        let restarted = Executable::load(&package, profile).unwrap();
        for app in [&first, &next, &restarted] {
            let report = app.report();
            assert_eq!(report.baseline, initial.version());
            assert_eq!(
                report.revisions[unit]["before"]["revision"],
                initial.inspect(unit).unwrap()["revision"]
            );
            assert_eq!(
                report.revisions[unit]["after"]["revision"],
                one.inspect(unit).unwrap()["revision"]
            );
            assert_eq!(
                report.revisions.contains_key("rates::unrelated"),
                report.version == two.version()
            );
            let frames = app.frames("rates::quote").unwrap();
            let why = &frames["invalidation"];
            assert_eq!(why["baseline"], initial.version());
            assert_eq!(why["revisions"][unit], report.revisions[unit]);
            assert!(why["revisions"].get("rates::unrelated").is_none());
            for side in ["before", "after"] {
                let trace = why["paths"][unit]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|t| t["side"] == side && t["revision"] == unit)
                    .unwrap();
                let hops = trace["links"].as_array().unwrap();
                assert_eq!(hops.len(), 2);
                assert_eq!(hops[0]["owner"], "rates::quote");
                assert_eq!(hops[0]["target"], "rates::price");
                let sites = hops[0]["sites"].as_array().unwrap();
                assert_eq!(sites.len(), 2);
                assert_ne!(sites[0]["key"], sites[1]["key"]);
                for site in sites {
                    assert_eq!(site["kind"], "call");
                    assert_eq!(site["source"]["line"], 5);
                }
                assert_eq!(hops[1]["owner"], "rates::price");
                assert_eq!(hops[1]["target"], unit);
                assert_eq!(hops[1]["sites"][0]["source"]["line"], 3);
            }
            let rejected = report
                .rejected
                .iter()
                .filter(|item| item.entry.region == "rates::quote")
                .collect::<Vec<_>>();
            for kind in ["region", "direct"] {
                let item = rejected
                    .iter()
                    .find(|item| match &item.fact {
                        Fact::Region(name) => kind == "region" && name == unit,
                        Fact::Direct(entry) => kind == "direct" && entry.region == "rates::price",
                        _ => false,
                    })
                    .unwrap_or_else(|| panic!("{kind} {rejected:?}"));
                let paths = &report.revision_paths[item.revision_source.as_ref().unwrap()];
                assert_eq!(paths.len(), 1);
                assert_eq!(paths[0].last().unwrap(), unit);
                assert_eq!(paths[0].len(), if kind == "direct" { 2 } else { 1 });
            }
        }
        let rollback = next.prepare(initial.clone()).unwrap();
        assert!(rollback.report().revision_paths.is_empty());
        assert!(rollback.report().revisions.is_empty());
        assert!(rollback.report().rejected.is_empty());
    }
    std::fs::remove_dir_all(root).unwrap();
}
