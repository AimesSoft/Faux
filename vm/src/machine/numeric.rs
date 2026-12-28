use faux_exec::{
    model::{Fault, Outcome},
    number::{Number, Overflow},
};
use num_bigint::BigInt;
use serde_json::{Value, json};

pub(super) fn adjust(
    number: Number,
    value: &Value,
    coefficients: &[Option<String>; 4],
) -> Outcome<Value> {
    let Number::Integer {
        bits,
        signed,
        overflow,
    } = number
    else {
        // 浮点与定点补丁先按精确系数合并，最后一次舍入到目标布局。
        let [Some(delta), Some(scale), floor, cap] = coefficients else { return Err(Fault::Overflow) };
        let exact = |text: &String| text.parse().map_err(|_| Fault::Overflow);
        return number.adjust_integer(
            value, &exact(delta)?, &exact(scale)?,
            floor.as_ref().map(exact).transpose()?,
            cap.as_ref().map(exact).transpose()?,
        );
    };
    let [delta, scale, floor, cap] = coefficients
        .each_ref()
        .map(|part| part.as_ref().map(|text| text.parse::<BigInt>().unwrap()));
    let input = if signed {
        BigInt::from(value.as_i64().unwrap())
    } else {
        BigInt::from(value.as_u64().unwrap())
    };
    let mut result = (input + delta.unwrap()) * scale.unwrap();
    if let Some(floor) = floor {
        result = result.max(floor);
    }
    if let Some(cap) = cap {
        result = result.min(cap);
    }
    let modulus = 1i128 << bits;
    let (min, max) = if signed {
        (-modulus / 2, modulus / 2 - 1)
    } else {
        (0, modulus - 1)
    };
    let result: i128 = match overflow {
        Overflow::Check => {
            let result = result.try_into().map_err(|_| Fault::Overflow)?;
            if !(min..=max).contains(&result) {
                return Err(Fault::Overflow);
            }
            result
        }
        Overflow::Saturate => result.clamp(min.into(), max.into()).try_into().unwrap(),
        Overflow::Wrap => {
            let low: i128 = (result & BigInt::from(modulus - 1)).try_into().unwrap();
            if low > max { low - modulus } else { low }
        }
    };
    Ok(if signed {
        json!(result as i64)
    } else {
        json!(result as u64)
    })
}
pub(super) fn real(number: Number, value: &Value) -> f64 {
    match number {
        Number::F32 => f32::from_bits(value.as_u64().unwrap() as u32) as f64,
        Number::F64 => f64::from_bits(value.as_u64().unwrap()),
        Number::Fix => value.as_i64().unwrap() as f64 / 4294967296.0,
        _ => unreachable!(),
    }
}

pub(super) fn order(number: Number, left: &Value, right: &Value) -> std::cmp::Ordering {
    if matches!(number, Number::F32 | Number::F64) {
        real(number, left).total_cmp(&real(number, right))
    } else {
        integer_order(left, right)
    }
}

pub(super) fn integer_order(left: &Value, right: &Value) -> std::cmp::Ordering {
    let wide = |value: &Value| {
        value.as_i64().map(i128::from).unwrap_or_else(|| i128::from(value.as_u64().unwrap()))
    };
    wide(left).cmp(&wide(right))
}

pub(super) fn bound(builtin: faux_exec::ir::Builtin, first: Value, second: Value,
    high: impl FnOnce() -> Value, order: impl Fn(&Value, &Value) -> std::cmp::Ordering) -> Value {
    use faux_exec::ir::Builtin::*;
    let greater = order(&first, &second).is_gt();
    match builtin {
        Min if greater => second,
        Min => first,
        Max if greater => first,
        Max => second,
        Clamp => {
            let lower = if greater { first } else { second };
            let high = high();
            if order(&lower, &high).is_gt() { high } else { lower }
        }
        _ => unreachable!(),
    }
}

pub(super) fn trig_turns(builtin: faux_exec::ir::Builtin, turns: i64) -> i64 {
    let offset = if builtin == faux_exec::ir::Builtin::CosTurns { 1 << 30 } else { 0 };
    sin_turns(turns.wrapping_add(offset))
}

fn sin_turns(turns: i64) -> i64 {
    let fraction = turns as u64 & 0xffff_ffff;
    let quadrant = fraction >> 30;
    let within = i128::from(fraction & 0x3fff_ffff);
    let within = if quadrant % 2 == 1 {
        (1 << 30) - within
    } else {
        within
    };
    let angle = (within * 6_746_518_852) >> 30;
    let square = (angle * angle) >> 32;
    let (mut term, mut sum) = (angle, angle);
    for divisor in [6, 20, 42, 72, 110] {
        term = -((term * square) >> 32) / divisor;
        sum += term;
    }
    (if quadrant >= 2 { -sum } else { sum }) as i64
}
