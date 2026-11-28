use faux_exec::{
    exact::Exact,
    model::Fault,
    number::{Coefficient, Number},
};
use serde_json::{Value, json};

#[test]
fn round_floats_once_including_subnormals() {
    let adjust = |number: Number, bits: u64, delta: &str, scale: &str| {
        number.adjust_integer(
            &json!(bits),
            &delta.parse().unwrap(),
            &scale.parse().unwrap(),
            None,
            None,
        )
    };
    for (kind, bits) in [
        (Number::F32, 1.0f32.to_bits() as u64),
        (Number::F64, 1.0f64.to_bits()),
    ] {
        let denominator = if kind == Number::F32 {
            "16777216"
        } else {
            "9007199254740992"
        };
        assert_eq!(
            adjust(kind, bits, &format!("1/{denominator}"), "1"),
            Ok(json!(bits))
        );
        assert_eq!(
            adjust(kind, bits, &format!("3/{denominator}"), "1"),
            Ok(json!(bits + 2))
        );
        assert_eq!(adjust(kind, 1, "0", "0.5"), Ok(json!(0)));
        assert_eq!(adjust(kind, 3, "0", "0.5"), Ok(json!(2)));
    }
    assert_eq!(
        adjust(Number::F64, f64::MAX.to_bits(), "0", "2"),
        Err(Fault::Overflow)
    );
    assert_eq!(
        adjust(Number::F32, f32::INFINITY.to_bits().into(), "0", "0"),
        Err(Fault::Overflow)
    );
    assert_eq!(
        adjust(Number::F32, 0, "overflow", "0"),
        Err(Fault::Overflow)
    );
}

#[test]
fn fixed_floors_after_clamping() {
    let calculate = |floor: Option<Coefficient>| {
        Number::Fix.adjust_integer(
            &json!(0),
            &"-0.0000000001".parse().unwrap(),
            &"2".parse().unwrap(),
            floor,
            None,
        )
    };
    assert_eq!(calculate(None), Ok(json!(-1)));
    assert_eq!(calculate(Some("0".parse().unwrap())), Ok(json!(0)));
    for raw in [i64::MIN, -1, 0, 1, i64::MAX] {
        let literal: Value = Exact::fixed_literal(raw).parse().unwrap();
        assert_eq!(Number::Fix.from_literal(&literal), Some(json!(raw)));
    }
}
