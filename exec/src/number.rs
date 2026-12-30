use crate::{
    abi::Layout,
    model::{Fault, Outcome},
};
use num_bigint::BigInt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Overflow {
    Check,
    Saturate,
    Wrap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Number {
    Integer {
        bits: u8,
        signed: bool,
        overflow: Overflow,
    },
    Fix,
    F32,
    F64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumericOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl NumericOp {
    pub fn comparison(self) -> bool {
        matches!(
            self,
            Self::Eq | Self::Ne | Self::Lt | Self::Le | Self::Gt | Self::Ge
        )
    }
    pub fn shift(self) -> bool {
        matches!(self, Self::Shl | Self::Shr)
    }
}

const SCALE: i128 = 1 << 32;

use crate::exact::Exact;

#[derive(Clone, Debug)]
pub struct Coefficient(pub Option<Exact>);

/// 条件在本次求值中判定。常量系数仍在装载时确定。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Adjustment<T> {
    Add(T),
    Scale(T),
    AtLeast(T),
    AtMost(T),
}

impl Adjustment<String> {
    pub fn parse(&self, number: Number) -> Option<Adjustment<Coefficient>> {
        let parse = |text: &str| {
            if matches!(number, Number::Integer { .. }) && text.parse::<BigInt>().is_err() {
                return None;
            }
            text.parse().ok()
        };
        Some(match self {
            Self::Add(n) => Adjustment::Add(parse(n)?),
            Self::Scale(n) => Adjustment::Scale(parse(n)?),
            Self::AtLeast(n) => Adjustment::AtLeast(parse(n)?),
            Self::AtMost(n) => Adjustment::AtMost(parse(n)?),
        })
    }
}

impl std::str::FromStr for Coefficient {
    type Err = ();
    fn from_str(text: &str) -> Result<Self, ()> {
        if text == "overflow" { Ok(Self(None)) } else { Ok(Self(Some(text.parse()?))) }
    }
}
impl std::fmt::Display for Coefficient {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 { Some(value) => value.fmt(fmt), None => fmt.write_str("overflow") }
    }
}

impl Number {
    /// 只纳入条件为真的系数。各组精确归并后仍只做一次舍入和范围检查。
    pub fn adjust_enabled(
        self,
        value: &Value,
        delta: &Coefficient,
        scale: &Coefficient,
        mut floor: Option<Coefficient>,
        mut cap: Option<Coefficient>,
        enabled: impl IntoIterator<Item = Adjustment<Coefficient>>,
    ) -> Outcome<Value> {
        let mut enabled = enabled.into_iter().peekable();
        if enabled.peek().is_none() {
            return self.adjust_integer(value, delta, scale, floor, cap);
        }
        let mut delta = delta.clone();
        let mut scale = scale.clone();
        for item in enabled {
            let exact = |n: Coefficient| n.0.ok_or(Fault::Overflow);
            match item {
                Adjustment::Add(n) => delta = Coefficient(Some(exact(delta)?.add(&exact(n)?))),
                Adjustment::Scale(n) => scale = Coefficient(Some(exact(scale)?.mul(&exact(n)?))),
                Adjustment::AtLeast(n) => {
                    let min = exact(n)?;
                    floor = Some(Coefficient(Some(if let Some(old) = floor { min.max(exact(old)?) } else { min })));
                }
                Adjustment::AtMost(n) => {
                    let max = exact(n)?;
                    cap = Some(Coefficient(Some(if let Some(old) = cap { max.min(exact(old)?) } else { max })));
                }
            }
        }
        self.adjust_integer(value, &delta, &scale, floor, cap)
    }
    pub fn integer(bits: u8, signed: bool, overflow: Overflow) -> Self {
        Self::Integer {
            bits,
            signed,
            overflow,
        }
    }
    pub fn of(layout: &Layout) -> Option<Self> {
        match layout {
            Layout::I32 => Some(Self::integer(32, true, Overflow::Check)),
            Layout::I64 => Some(Self::integer(64, true, Overflow::Check)),
            Layout::Number(number) => Some(*number),
            _ => None,
        }
    }
    pub fn valid(self) -> bool {
        !matches!(self, Self::Integer { bits, .. } if !matches!(bits, 8 | 16 | 32 | 64))
    }
    pub fn adjust_integer(
        self,
        value: &Value,
        delta: &Coefficient,
        scale: &Coefficient,
        floor: Option<Coefficient>,
        cap: Option<Coefficient>,
    ) -> Outcome<Value> {
        let delta = delta.0.as_ref().ok_or(Fault::Overflow)?;
        let scale = scale.0.as_ref().ok_or(Fault::Overflow)?;
        let floor = floor.map(|item| item.0.ok_or(Fault::Overflow)).transpose()?;
        let cap = cap.map(|item| item.0.ok_or(Fault::Overflow)).transpose()?;
        let initial = match self {
            Self::Fix => Exact::fixed(value.as_i64().unwrap()),
            Self::F32 | Self::F64 => Exact::float(value.as_u64().unwrap(), self == Self::F32).ok_or(Fault::Overflow)?,
            Self::Integer { .. } => Exact::integer(integer(value).unwrap()),
        };
        let mut result = initial.add(delta).mul(scale);
        if let Some(floor) = floor { result = result.max(floor); }
        if let Some(cap) = cap { result = result.min(cap); }
        let Self::Integer {
            bits,
            signed,
            overflow,
        } = self
        else {
            return if self == Self::Fix { Ok(json!(result.floor_fixed().ok_or(Fault::Overflow)?)) }
                else { Ok(json!(result.float_bits(self == Self::F32).ok_or(Fault::Overflow)?)) };
        };
        let result = result.as_integer().unwrap().clone();
        let (min, max) = bounds(bits, signed);
        match overflow {
            Overflow::Check => fit(result.try_into().ok(), 0, bits, signed, overflow),
            Overflow::Saturate => fit(
                Some(result.clamp(min.into(), max.into()).try_into().unwrap()),
                0,
                bits,
                signed,
                overflow,
            ),
            Overflow::Wrap => {
                let low = result & BigInt::from((1i128 << bits) - 1);
                fit(None, low.try_into().unwrap(), bits, signed, overflow)
            }
        }
    }
    pub fn fits(self, value: &Value) -> bool {
        match self {
            Self::Integer { bits, signed, .. } => integer(value).is_some_and(|value| {
                let (min, max) = bounds(bits, signed);
                (min..=max).contains(&value)
            }),
            Self::Fix => value.as_i64().is_some(),
            Self::F32 => value
                .as_u64()
                .is_some_and(|bits| u32::try_from(bits).is_ok()),
            Self::F64 => value.as_u64().is_some(),
        }
    }
    pub fn from_literal(self, value: &Value) -> Option<Value> {
        match self {
            Self::Fix => Some(json!(value.as_number()?.to_string().parse::<Exact>().ok()?.nearest_fixed()?)),
            Self::F32 | Self::F64 if value.is_object() => {
                let bits = value.get("bits")?;
                self.fits(bits).then(|| bits.clone())
            }
            Self::F32 | Self::F64 => {
                let exact = value.as_number()?.to_string().parse::<Exact>().ok()?;
                let single = self == Self::F32;
                let bits = exact.float_bits(single).unwrap_or_else(|| {
                    let negative = exact < Exact::integer(0);
                    if single { (if negative { f32::NEG_INFINITY } else { f32::INFINITY }).to_bits() as u64 }
                    else { (if negative { f64::NEG_INFINITY } else { f64::INFINITY }).to_bits() }
                });
                Some(json!(bits))
            }
            _ => self.fits(value).then(|| value.clone()),
        }
    }
    pub fn to_dump(self, value: &Value) -> Value {
        match self {
            Self::Fix => json!(value.as_i64().unwrap() as f64 / SCALE as f64),
            Self::F32 | Self::F64 => {
                let value = self.read_float(value);
                json!(if value.is_finite() { value } else { 0.0 })
            }
            _ => value.clone(),
        }
    }
    pub fn float(self, value: f64) -> Value {
        if self == Self::F32 {
            json!((value as f32).to_bits())
        } else {
            json!(value.to_bits())
        }
    }
    pub fn read_float(self, value: &Value) -> f64 {
        let bits = value.as_u64().unwrap();
        if self == Self::F32 {
            f32::from_bits(bits as u32) as f64
        } else {
            f64::from_bits(bits)
        }
    }
    pub fn order(self, left: &Value, right: &Value) -> std::cmp::Ordering {
        match self {
            Self::F32 | Self::F64 => self.read_float(left).total_cmp(&self.read_float(right)),
            _ => integer(left).unwrap().cmp(&integer(right).unwrap()),
        }
    }
    pub fn format(self, value: &Value, digits: usize) -> String {
        match self {
            Self::Integer { .. } => integer(value).unwrap().to_string(),
            Self::Fix => format!(
                "{:.*}",
                digits,
                value.as_i64().unwrap() as f64 / SCALE as f64
            ),
            Self::F32 | Self::F64 => format!("{:.*}", digits, self.read_float(value)),
        }
    }
    pub fn sin_turns(turns: i64) -> i64 {
        let fraction = (turns as u64) & 0xffff_ffff;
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
    pub fn convert(self, value: &Value, target: Self) -> Outcome<Value> {
        let whole = || match self {
            Self::Integer { .. } => integer(value).unwrap(),
            Self::Fix => i128::from(value.as_i64().unwrap()) / SCALE,
            _ => self.read_float(value).trunc() as i128,
        };
        match target {
            Self::Integer {
                bits,
                signed,
                overflow,
            } => {
                let whole = whole();
                fit(Some(whole), whole, bits, signed, overflow)
            }
            Self::Fix => Ok(match self {
                Self::Integer { .. } => {
                    json!(i64::try_from(whole() * SCALE).map_err(|_| Fault::Overflow)?)
                }
                Self::Fix => value.clone(),
                _ => json!((self.read_float(value) * SCALE as f64).round() as i64),
            }),
            Self::F32 | Self::F64 => Ok(match self {
                Self::Integer { .. } if target == Self::F32 => json!((whole() as f32).to_bits()),
                Self::Integer { .. } => target.float(whole() as f64),
                Self::Fix => target.float(value.as_i64().unwrap() as f64 / SCALE as f64),
                _ => target.float(self.read_float(value)),
            }),
        }
    }
    pub fn abs(self, value: &Value) -> Outcome<Value> {
        match self {
            Self::Integer {
                bits,
                signed,
                overflow,
            } => {
                let abs = integer(value).unwrap().abs();
                fit(Some(abs), abs, bits, signed, overflow)
            }
            Self::Fix => Ok(json!(
                value
                    .as_i64()
                    .unwrap()
                    .checked_abs()
                    .ok_or(Fault::Overflow)?
            )),
            _ => Ok(self.float(self.read_float(value).abs())),
        }
    }
    pub fn binary(self, op: NumericOp, left: &Value, right: &Value) -> Outcome<Value> {
        use NumericOp::*;
        if op.comparison() {
            fn compare<T: PartialOrd>(op: NumericOp, left: T, right: T) -> Value {
                json!(match op {
                    Eq => left == right,
                    Ne => left != right,
                    Lt => left < right,
                    Le => left <= right,
                    Gt => left > right,
                    Ge => left >= right,
                    _ => unreachable!(),
                })
            }
            return Ok(match self {
                Self::F32 | Self::F64 => compare(op, self.read_float(left), self.read_float(right)),
                _ => compare(op, integer(left).unwrap(), integer(right).unwrap()),
            });
        }
        if matches!(self, Self::F32 | Self::F64) {
            let (left, right) = (self.read_float(left), self.read_float(right));
            return Ok(self.float(match op {
                Add => left + right,
                Sub => left - right,
                Mul => left * right,
                Div => left / right,
                Rem => left % right,
                _ => unreachable!(),
            }));
        }
        let (left, right) = (integer(left).unwrap(), integer(right).unwrap());
        if matches!(op, Div | Rem) && right == 0 {
            return Err(Fault::DivideZero);
        }
        if let Self::Integer {
            bits,
            signed,
            overflow,
        } = self
        {
            let (exact, wrapped) = match op {
                Add => (left.checked_add(right), left.wrapping_add(right)),
                Sub => (left.checked_sub(right), left.wrapping_sub(right)),
                Mul => (left.checked_mul(right), left.wrapping_mul(right)),
                Div => (left.checked_div(right), left.wrapping_div(right)),
                Rem => (left.checked_rem(right), left.wrapping_rem(right)),
                Shl => (
                    u32::try_from(right)
                        .ok()
                        .and_then(|count| left.checked_shl(count).filter(|v| v >> count == left)),
                    left.wrapping_shl(right as u32),
                ),
                Shr => {
                    let value = left >> right.clamp(0, 127);
                    (Some(value), value)
                }
                _ => unreachable!(),
            };
            fit(exact, wrapped, bits, signed, overflow)
        } else {
            let exact = match op {
                Add => left + right,
                Sub => left - right,
                Mul => (left * right) >> 32,
                Div => (left << 32) / right,
                Rem => left % right,
                _ => unreachable!(),
            };
            Ok(json!(i64::try_from(exact).map_err(|_| Fault::Overflow)?))
        }
    }
}

fn integer(value: &Value) -> Option<i128> {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
}
fn bounds(bits: u8, signed: bool) -> (i128, i128) {
    if signed {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    }
}
fn fit(
    exact: Option<i128>,
    wrapped: i128,
    bits: u8,
    signed: bool,
    overflow: Overflow,
) -> Outcome<Value> {
    let (min, max) = bounds(bits, signed);
    let result = match (exact, overflow) {
        (Some(exact), _) if (min..=max).contains(&exact) => exact,
        (_, Overflow::Check) => return Err(Fault::Overflow),
        (exact, Overflow::Saturate) => exact.map_or(max, |value| value.clamp(min, max)),
        (_, Overflow::Wrap) => {
            let low = wrapped & ((1i128 << bits) - 1);
            if signed && low > max {
                low - (1i128 << bits)
            } else {
                low
            }
        }
    };
    Ok(if signed {
        json!(result as i64)
    } else {
        json!(result as u64)
    })
}
