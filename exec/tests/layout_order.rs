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
