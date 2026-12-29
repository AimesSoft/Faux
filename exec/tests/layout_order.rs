//! 记录布局带成员顺序：本体声明序在前，扩展字段接在后；文本与 JSON 往返都保留这个顺序。

use faux_exec::{
    abi::{Fields, Layout},
    ir::Program,
};

#[test]
fn record_members_keep_their_declared_order_through_text() {
    let text = r#"{"session":"order","entry":"main","layouts":{"Late":{"Record":{"z":"i32","a":"i32","m":"i32"}},"i32":"I32","bool":"Bool","unit":{"Record":{}}},"resources":{},"components":{},"installed":[],"before_resume":null,"budget":8,"fuel":8}
region main {"signature":{"params":[],"result":"i32"},"slots":{"n":{"Value":"i32"}},"owner":null,"lower":null}
main:0 - Int ["n",0]
main:1 - Return "n"
"#;
    let program: Program = text.parse().unwrap();
    let Layout::Record(fields) = &program.config.layouts["Late"] else { panic!() };
    assert_eq!(fields.keys().map(String::as_str).collect::<Vec<_>>(), ["z", "a", "m"]);
    let again: Program = program.to_string().parse().unwrap();
    assert_eq!(again.config.layouts["Late"], program.config.layouts["Late"]);
}

#[test]
fn fields_append_extensions_and_reject_duplicates() {
    let mut fields = Fields::from([("z".to_owned(), "i32".to_owned()), ("a".to_owned(), "i64".to_owned())]);
    assert_eq!(fields.insert("b".into(), "i32".into()), None);
    assert_eq!(fields.keys().map(String::as_str).collect::<Vec<_>>(), ["z", "a", "b"]);
    assert_eq!(fields["a"], "i64");
    assert_eq!(fields.before("b").map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["z", "a"]);
    // 同名成员就地替换，不改变顺序。
    assert_eq!(fields.insert("z".into(), "i64".into()), Some("i32".to_owned()));
    assert_eq!(fields.keys().next().map(String::as_str), Some("z"));
    assert!(serde_json::from_str::<Fields>(r#"{"a":"i32","a":"i64"}"#).is_err());
    // 换了顺序的成员表不相等：平铺不同。
    let swapped = Fields::from([("a".to_owned(), "i64".to_owned()), ("z".to_owned(), "i32".to_owned())]);
    assert_ne!(
        Fields::from([("z".to_owned(), "i32".to_owned()), ("a".to_owned(), "i64".to_owned())]),
        swapped
    );
}

#[test]
fn compact_enum_order_and_range_survive_execution_layout_round_trips() {
    use faux_exec::{abi::Names, check::fits, key::Keys};
    use serde_json::json;

    let grade = Layout::Record(Fields::unit_enum(["Plus".into(), "Base".into()]));
    let wire = serde_json::to_string(&grade).unwrap();
    assert_eq!(serde_json::from_str::<Layout>(&wire).unwrap(), grade);
    assert_ne!(grade, Layout::Record(Fields::unit_enum(["Base".into(), "Plus".into()])));
    assert!(serde_json::from_str::<Fields>(r#"{"$tag":["One"],"x":"i32"}"#).is_err());
    let legacy = serde_json::from_str::<Fields>(r#"{"$tag":"i32"}"#).unwrap();
    assert_eq!(legacy["$tag"], "i32");
    assert!(legacy.variants().is_none());

    let layouts = Names::from([
        ("i32".into(), Layout::I32),
        ("Grade".into(), grade),
        ("Prices".into(), Layout::Map("Grade".into(), "i32".into())),
    ]);
    let order = Names::new();
    let keys = Keys::new(&layouts, &order);
    for tag in [-1, 0, 1, 2] {
        let grade = json!({"$tag":tag});
        let key = grade.to_string();
        let ok = matches!(tag, 0 | 1);
        assert_eq!(fits(&grade, "Grade", &layouts), ok);
        assert_eq!(fits(&json!({key:12}), "Prices", &layouts), ok);
        let bytes = keys.encode("i32", &json!(tag));
        assert_eq!(keys.decode("Grade", &bytes), ok.then_some(grade));
    }
    assert!(!fits(&json!({"wrong":0}), "Grade", &layouts));
}
