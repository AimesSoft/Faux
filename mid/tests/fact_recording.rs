use faux_exec::{
    abi::{Fact, Id},
    ir::{Program, Site},
};
use faux_mid::facts::{Facts, NoFacts};
use std::collections::BTreeMap;

const HEAD: &str = r#"{"session":"facts","entry":"main","layouts":{"bool":"Bool","i32":"I32","unit":{"Record":{}},"Empty":{"Record":{}},"Pair":{"Record":{"x":"i32","y":"i32"}},"Rows":{"Array":"Pair"}},"resources":{"seed":["Pair",{"x":1,"y":2}]},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":4}"#;

fn program(text: &str) -> Program {
    let program: Program = format!("{HEAD}\n{text}").parse().unwrap();
    program.check().unwrap();
    program
}

#[test]
fn world_field_projection_does_not_record_whole() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"seed":{"Inout":"Pair"},"x":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Resource ["seed","seed"]
main:1 ! Field ["x","seed","x"]
main:2 ! Read ["v","x"]
main:3 - Return "v""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "main", &NoFacts);
    assert!(
        record
            .used()
            .contains(&Fact::Field("Pair".into(), "x".into()))
    );
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Whole(_))),
        "{:?}",
        record.used()
    );
}

#[test]
fn local_field_projection_records_whole_without_world_field() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"p":{"Value":"Pair"},"local":{"Inout":"Pair"},"x":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["p",{"x":1,"y":2}]
main:1 - Local ["local","p"]
main:2 ! Field ["x","local","x"]
main:3 ! Read ["v","x"]
main:4 - Return "v""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "main", &NoFacts);
    assert!(record.used().contains(&Fact::Whole("Pair".into())));
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Field(_, _))),
        "{:?}",
        record.used()
    );
}

#[test]
fn position_parameter_projection_records_offset() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["v",{"x":1,"y":2}]
main:1 - Local ["p","v"]
main:2 ! Call ["n","project",{"p":"p"}]
main:5 - Return "n"
region project {"signature":{"params":[["p",{"Inout":"Pair"}]],"result":"i32"},"slots":{"x":{"Inout":"i32"},"v":{"Value":"i32"}},"owner":null,"lower":null}
project:0 ! Field ["x","p","x"]
project:1 ! Read ["v","x"]
project:2 - Return "v""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "project", &NoFacts);
    // 值上的字段按平铺偏移访问：依赖这个字段的字偏移与类型，不依赖整份布局。
    assert!(record.used().contains(&Fact::Offset("Pair".into(), "x".into())));
    assert!(!record.used().contains(&Fact::Whole("Pair".into())));
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Field(_, _))),
        "{:?}",
        record.used()
    );
}

#[test]
fn local_probe_projection_does_not_record_world_field() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"probe":{"ReadOnly":"Pair"},"x":{"ReadOnly":"i32"},"n":{"Value":"i32"},"zero":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["v",{"x":1,"y":2}]
main:1 - Local ["p","v"]
main:2 - ProbePlace ["probe","p","Identity","miss:0"]
main:3 ! Field ["x","probe","x"]
main:4 ! Read ["n","x"]
main:5 - Return "n"
miss:0 - Int ["zero",0]
miss:1 - Return "zero""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "main", &NoFacts);
    assert!(record.used().contains(&Fact::Whole("Pair".into())));
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Field(_, _))),
        "{:?}",
        record.used()
    );
}

#[test]
fn local_array_element_projection_does_not_record_world_field() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Rows"},"p":{"Inout":"Rows"},"c":{"ArrayCursor":["Pair",false]},"item":{"ReadOnly":"Pair"},"x":{"ReadOnly":"i32"},"n":{"Value":"i32"},"zero":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["v",[{"x":1,"y":2}]]
main:1 - Local ["p","v"]
main:2 ! OpenArray ["c","p",false]
main:3 ! AdvanceArray ["c","item","end:0"]
main:4 ! Field ["x","item","x"]
main:5 ! Read ["n","x"]
main:6 - Return "n"
end:0 - Int ["zero",0]
end:1 - Return "zero""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "main", &NoFacts);
    // 局部数组元素上的字段按平铺偏移访问。
    assert!(record.used().contains(&Fact::Offset("Pair".into(), "x".into())));
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Field(_, _))),
        "{:?}",
        record.used()
    );
}

#[test]
fn probe_miss_keeps_the_previous_local_position() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"v":{"Value":"Pair"},"p":{"Inout":"Pair"},"q":{"Inout":"Pair"},"probe":{"ReadOnly":"Pair"},"x":{"ReadOnly":"i32"},"n":{"Value":"i32"},"zero":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["v",{"x":1,"y":2}]
main:1 - Local ["p","v"]
main:2 - BorrowRead ["probe","p"]
main:3 - Resource ["q","seed"]
main:4 - ProbePlace ["probe","q","Identity","miss:0"]
main:5 - Int ["zero",0]
main:6 - Return "zero"
miss:0 ! Field ["x","probe","x"]
miss:1 ! Read ["n","x"]
miss:2 - Return "n""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "main", &NoFacts);
    assert!(record.used().contains(&Fact::Whole("Pair".into())));
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Field(_, _))),
        "{:?}",
        record.used()
    );
}

#[test]
fn empty_named_record_is_recorded_but_unit_is_not() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"Empty"},"slots":{"v":{"Value":"Empty"}},"owner":null,"lower":null}
main:0 - Const ["v",{}]
main:1 - Return "v"
region idle {"signature":{"params":[],"result":"unit"},"slots":{"v":{"Value":"unit"}},"owner":null,"lower":null}
idle:0 - Const ["v",{}]
idle:1 - Return "v""#,
    );
    let (_, records) = faux_mid::build::module_with(&program, &NoFacts).unwrap();
    assert!(records["main"].used().contains(&Fact::Whole("Empty".into())));
    assert!(
        !records["idle"]
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Whole(_))),
        "{:?}",
        records["idle"].used()
    );
}

#[test]
fn unused_composite_slot_is_not_recorded() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"unused":{"Value":"Pair"},"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",1]
main:1 - Return "n""#,
    );
    let (_, record) = faux_mid::build::function_with(&program, "main", &NoFacts);
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Whole(_))),
        "{:?}",
        record.used()
    );
}

struct Supplied {
    values: BTreeMap<Fact, Id>,
    sites: BTreeMap<Site, Fact>,
}

impl Facts for Supplied {
    fn get(&self, key: &Fact) -> Option<Id> {
        self.values.get(key).cloned()
    }

    fn site_fact(&self, site: &Site) -> Option<Fact> {
        self.sites.get(site).cloned()
    }
}

#[test]
fn unfurled_region_uses_shape_identity() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",1]
main:1 - Return "n""#,
    );
    let facts = Supplied {
        values: BTreeMap::from([(Fact::Shape("main".into()), "shape".into())]),
        sites: BTreeMap::new(),
    };
    let (_, record) = faux_mid::build::function_with(&program, "main", &facts);
    assert_eq!(record.identity_key(), Some(&Fact::Shape("main".into())));
    assert!(
        !record
            .used()
            .iter()
            .any(|fact| matches!(fact, Fact::Region(_)))
    );
}

#[test]
fn folded_region_uses_exact_identity() {
    let program = program(
        r#"region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Const ["n",1]
main:1 - Return "n""#,
    );
    let site: Site = "main:0".parse().unwrap();
    let facts = Supplied {
        values: BTreeMap::from([
            (Fact::Shape("main".into()), "shape".into()),
            (Fact::Region("main".into()), "region".into()),
        ]),
        sites: BTreeMap::from([(site, Fact::Constant("base::limit".into()))]),
    };
    let (_, record) = faux_mid::build::function_with(&program, "main", &facts);
    assert_eq!(record.identity_key(), Some(&Fact::Region("main".into())));
    assert_eq!(
        record.sites(),
        &[("main:0".to_owned(), Fact::Constant("base::limit".into()))]
    );
}

#[test]
fn recording_does_not_change_built_functions() {
    let program: Program = include_str!("../../exec/samples/fields.exec")
        .parse()
        .unwrap();
    let plain = faux_mid::build::module(&program).unwrap();
    let (recorded, records) = faux_mid::build::module_with(&program, &NoFacts).unwrap();
    assert_eq!(recorded, plain);
    assert_eq!(records.len(), program.regions.len());
    faux_mid::verify::verify(&recorded).unwrap();
}
