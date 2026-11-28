use crate::code::{Num, Over};
use crate::types::Ty;
use num_bigint::BigInt;

pub fn literal_text(expr: &crate::ast::Expr) -> Option<String> {
    use crate::ast::{ExprKind, UnOp};
    match &expr.kind {
        ExprKind::Int(text) | ExprKind::Decimal(text) => Some(text.clone()),
        ExprKind::Unary { op: UnOp::Neg, operand } => literal_text(operand).map(|text| format!("-{text}")),
        _ => None,
    }
}

pub(crate) fn fixed_json(raw: i64) -> serde_json::Value {
    let digits = BigInt::from(raw.unsigned_abs()) * BigInt::from(5u8).pow(32);
    let text = format!("{digits:0>33}");
    let (whole, fraction) = text.split_at(text.len() - 32);
    let fraction = fraction.trim_end_matches('0');
    format!("{}{whole}{}{fraction}", if raw < 0 { "-" } else { "" }, if fraction.is_empty() { "" } else { "." })
        .parse().unwrap()
}

pub(crate) fn const_value(actual: &crate::core::Ty) -> crate::code::Value {
    use crate::code::{Float, Value};
    use crate::core::Ty;
    let Ty::Const { ty, v } = actual else { unreachable!() };
    let Ty::Prim { name } = &**ty else { unreachable!() };
    match name.as_str() {
        "fix" => Value::Fix(fixed(&v.to_string()).unwrap()),
        "f32" => Value::Float(Float(f32::from_bits(v["bits"].as_u64().unwrap() as u32) as f64)),
        "f64" => Value::Float(Float(f64::from_bits(v["bits"].as_u64().unwrap()))),
        _ => Value::Int(v.to_string().parse().unwrap()),
    }
}

pub fn num(ty: &Ty) -> Option<Num> {
    let int = |ty: &Ty, over| match ty {
        Ty::Int { bits, signed } => Some(Num::Int { bits: *bits, signed: *signed, over }),
        _ => None,
    };
    match ty {
        Ty::Int { .. } => int(ty, Over::Fault),
        Ty::Wrap(inner) => int(inner, Over::Wrap),
        Ty::Sat(inner) => int(inner, Over::Saturate),
        Ty::Fix => Some(Num::Fix),
        Ty::F32 => Some(Num::F32),
        Ty::F64 => Some(Num::F64),
        _ => None,
    }
}

pub fn bounds(bits: u8, signed: bool) -> (i128, i128) {
    let half = 1i128 << (bits - u8::from(signed));
    (if signed { -half } else { 0 }, half - 1)
}

/// 十进制原文拆成符号、有效数字和小数位数，不经过浮点数。
fn decimal(text: &str) -> (bool, String, i64) {
    let negative = text.starts_with('-');
    let text = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = text.split_once(['e', 'E']).map_or((text, 0), |(mantissa, exponent)| {
        (mantissa, exponent.parse().unwrap_or(if exponent.starts_with('-') { i64::MIN } else { i64::MAX }))
    });
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    (negative, digits.trim_start_matches('0').into(), (fraction.len() as i64).saturating_sub(exponent))
}

pub fn integer(text: &str, bits: u8, signed: bool) -> Option<i128> {
    let (negative, digits, places) = decimal(text);
    if digits.is_empty() {
        return Some(0);
    }
    let end = (digits.len() as i64).saturating_sub(places);
    if !(1..=20).contains(&end) {
        return None;
    }
    let cut = (end as usize).min(digits.len());
    if !digits[cut..].bytes().all(|digit| digit == b'0') {
        return None;
    }
    let magnitude = digits[..cut].parse::<i128>().ok()? * 10i128.pow(end as u32 - cut as u32);
    let value = if negative { -magnitude } else { magnitude };
    let (low, high) = bounds(bits, signed);
    (low..=high).contains(&value).then_some(value)
}

/// 定点数四舍五入到最近的一格；恰好半格时远离零。
pub fn fixed(text: &str) -> Option<i64> {
    let (negative, digits, places) = decimal(text);
    let end = (digits.len() as i64).saturating_sub(places);
    if digits.is_empty() || end < -10 {
        return Some(0);
    }
    if end > 10 {
        return None;
    }
    let mut raw = BigInt::parse_bytes(digits.as_bytes(), 10)? << 32u32;
    if places > 0 {
        let denominator = BigInt::from(10).pow(places as u32);
        let limit = if negative { -(i64::MIN as i128) } else { i64::MAX as i128 };
        if raw > &denominator * limit {
            return None;
        }
        raw = (raw + (&denominator >> 1u32)) / denominator;
    } else {
        raw *= BigInt::from(10).pow(-places as u32);
    }
    if negative {
        raw = -raw;
    }
    raw.try_into().ok()
}
