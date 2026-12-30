use faux::SourceFile;
use faux_pipeline::release::Release;
use serde_json::json;

const BASE: &str = "module data : sim
struct Row { n:i32 }
enum Kind { Base, Value(i32) }
struct Table { seed:Row=Row{n:5} }
fn fresh()->Table {Table{}}";
const EXTRA: &str = "module feature : sim
use data.*
extend Row { cost:i32=1 }
extend Kind { Extra(x:i32) else Kind.Value(x) }";
const CONFIG: &str = "module config : sim
use data.*
var row: Row=Row{n:5,cost:7}
const fixed: Kind=Kind.Extra(11)
struct Fresh { kind:Kind=Kind.Extra(17) }
extend Table { initial:Row=Row{n:5,cost:13} }
fn read(k:Kind)->i32 { match k { Kind.Extra(v)=>v, _=>0 } }
fn sample()->i32 {row.cost+read(fixed)+fresh().initial.cost+read(Fresh{}.kind)}";

fn base() -> Release {
    let base = Release::compile(&[SourceFile {
        path: "data.fox".into(),
        text: BASE.into(),
        is_mod: false,
    }])
    .unwrap();
    let active = base.edit(&json!([{"add":EXTRA},{"add":CONFIG}])).unwrap();
    Release::decode(&active.encode().unwrap()).unwrap()
}
#[test]
fn folded_initializer_sites_preserve_forward_and_reverse_bindings_and_can_be_patched() {
    let program = base();
    assert_eq!(
        program
            .instantiate()
            .unwrap()
            .invoke("config::sample", &[])
            .unwrap(),
        48
    );
    let mut edits = vec![];
    for (owner, name, value) in [
        ("config::row", "data::Row.cost", 7),
        ("config::fixed", "data::Kind.Extra", 11),
        ("data::Table.initial", "data::Row.cost", 13),
        ("config::Fresh.kind", "data::Kind.Extra", 17),
    ] {
        let info = program.inspect(owner).unwrap();
        assert!(info["definition"]["body"].is_null());
        assert!(info["definition"]["initial"]["value"].is_object());
        let uses = program.inspect(name).unwrap();
        let usage = uses["uses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["owner"] == owner)
            .unwrap_or_else(|| panic!("missing {owner} → {name}"));
        let site = info["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == usage["key"])
            .unwrap();
        assert!(
            site["references"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
        let lit = info["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["op"]["lit"]["v"] == value)
            .unwrap();
        edits.push(json!({"patch":format!("more::add{value}"),"target":owner,"key":lit["key"],"op":"add","value":3}));
    }
    let next = program.edit(&json!(edits)).unwrap();
    let next = Release::decode(&next.encode().unwrap()).unwrap();
    assert_eq!(
        next.instantiate()
            .unwrap()
            .invoke("config::sample", &[])
            .unwrap(),
        60
    );
    let earlier = next.remove(&["more"]).unwrap();
    assert_eq!(earlier.version(), program.version());
    assert_eq!(earlier.encode().unwrap(), program.encode().unwrap());
}

#[test]
fn defaults_are_visible_but_only_explicit_members_bind_to_the_provider() {
    let program = base();
    let member = "data::Row.cost";
    let owner = "data::Table.seed";
    let next = program
        .edit(&json!([{"revise":member,"body":"{ 5 }"}]))
        .unwrap();
    let changes = program.revision_locations(&next).unwrap();
    let want = vec![owner.to_owned(), member.to_owned()];
    assert!(
        changes.paths(owner).contains(&want),
        "{:?}",
        changes.paths(owner)
    );
    let declaration = program.inspect(member).unwrap();
    let uses = declaration["defaultUses"].as_array().unwrap();
    let site = uses.iter().find(|u| u["owner"] == owner).unwrap();
    assert!(
        uses.iter()
            .all(|u| u["owner"] != "config::row" && u["owner"] != "data::Table.initial")
    );
    let body = program.inspect(owner).unwrap();
    let folded = body["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == site["key"])
        .unwrap();
    assert_eq!(folded["fieldDefaults"], json!([member]));
    let traces = changes.traces(owner, member);
    assert_eq!(traces.len(), 2);
    for trace in traces {
        assert_eq!(trace["links"][0]["sites"][0]["key"], site["key"]);
        assert_eq!(trace["links"][0]["sites"][0]["kind"], "fieldDefault");
    }

    let fresh = program.inspect("data::fresh").unwrap();
    let extension = program.inspect("data::Table.initial").unwrap();
    let uses = extension["defaultUses"].as_array().unwrap();
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0]["owner"], fresh["id"]);
    let construction = fresh["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == uses[0]["key"])
        .unwrap();
    assert_eq!(
        construction["fieldDefaults"],
        json!(["data::Table.initial", "data::Table.seed"])
    );
    let bare = program.remove(&["feature", "config"]).unwrap();
    let fresh = bare
        .instantiate()
        .unwrap()
        .invoke("data::fresh", &[])
        .unwrap();
    assert_eq!(fresh, json!({"seed":{"n":5}}));
}
