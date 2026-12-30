use faux::{SourceFile, build, run::Session};

fn files(code: &str) -> [SourceFile; 2] {
    [
        SourceFile { path: "core.fox".into(), text: include_str!("../../std/core.fox").into(), is_mod: false },
        SourceFile { path: "app.fox".into(), text: format!("module app : sim\n{code}"), is_mod: false },
    ]
}

#[test]
fn indexed_and_explicit_paths_share_the_same_slot() {
    let input = files("interface Service {}
struct Total { count: i32 }
impl Service for Total {}
var data<T: Service>: Map<i32, T> = Map()
impl<T: Service> TypeIndex<T> for i32 {
    type Store = Map<i32, T>
    alias store = data<T>
}
fn increment(x: inout i32) { x += 1 }
fn test() -> i32 {
    let k = 3
    k[Total] = Total { count: 5 }
    guard alias item = k[Total]? else { return 0 }
    increment(&item.count)
    data<Total>[k].count
}
fn stale() -> i32 {
    let k = 3
    alias old = k[Total]
    data<Total>.remove(k)
    k[Total] = Total { count: 7 }
    old.count
}");
    let mut session = Session::new(build(&input).unwrap().code, &[]).unwrap();
    let val = session.call("app.test", vec![]).unwrap();
    assert_eq!(session.value_json(&val), "6");
    assert!(session.call("app.stale", vec![]).is_err());
    faux::emit_artifacts(&input).unwrap();
}

#[test]
fn associated_field_and_ambiguous_subscript() {
    let defs = "struct Table { cells: Map<Text, i32> }
struct Count {}
var table: Table = default
impl TypeIndex<Count> for Text {
    type Store = Map<Text, i32>
    alias store = table.cells
}";
    let input = files(&format!("{defs}\nfn test(k: Text) {{ k[Count] = 1 }}"));
    build(&input).unwrap();
    let input = files(&format!("{defs}\nfn test(k: Text, Count: Text) {{ k[Count] = 1 }}"));
    assert!(build(&input).err().unwrap().join("").contains("既是类型又是值"));
    assert!(build(&files(&defs.replace("table.cells", "make().cells"))).is_err());
}

#[test]
fn generated_store_access_cannot_wrap_the_file_node_counter() {
    let source = files("struct Table { cells: Map<Text, i32> }
struct Count {}
var table: Table = default
impl TypeIndex<Count> for Text {
    type Store = Map<Text, i32>
    alias store = table.cells
}
fn save(k: Text) { k[Count] = 1 }");
    let mut files = faux::parse_sources(&source).unwrap();
    faux::emit_syntax(files.clone()).unwrap();
    files[1].1.nodes = u32::MAX - 1;
    let err = faux::emit_syntax(files).err().unwrap().join("\n");
    assert!(err.contains("节点号耗尽"), "{err}");
}
