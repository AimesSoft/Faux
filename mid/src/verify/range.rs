//! 复核凭据所用的整数与 fix 区间。fix 用底层有符号整数表示。

use crate::ir::{ArithOp, Cmp};
use faux_exec::number::Number;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Interval {
    pub lo: i128,
    pub hi: i128,
}

pub(super) fn integer(value: &Value) -> Option<i128> {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
}

pub(super) fn negate(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Eq => Cmp::Ne,
        Cmp::Ne => Cmp::Eq,
        Cmp::Lt => Cmp::Ge,
        Cmp::Le => Cmp::Gt,
        Cmp::Gt => Cmp::Le,
        Cmp::Ge => Cmp::Lt,
    }
}

pub(super) fn reverse(cmp: Cmp) -> Cmp {
    match cmp {
        Cmp::Lt => Cmp::Gt,
        Cmp::Le => Cmp::Ge,
        Cmp::Gt => Cmp::Lt,
        Cmp::Ge => Cmp::Le,
        Cmp::Eq | Cmp::Ne => cmp,
    }
}

impl Interval {
    pub const I32: Self = Self {
        lo: i32::MIN as i128,
        hi: i32::MAX as i128,
    };

    pub fn of(number: Number) -> Option<Self> {
        let (bits, signed) = match number {
            Number::Integer { bits, signed, .. } => (bits, signed),
            Number::Fix => (64, true),
            Number::F32 | Number::F64 => return None,
        };
        let limit = 1i128 << (bits - u8::from(signed));
        Some(Self {
            lo: if signed { -limit } else { 0 },
            hi: limit - 1,
        })
    }

    pub fn point(value: i128) -> Self {
        Self {
            lo: value,
            hi: value,
        }
    }

    pub fn exact(self) -> Option<i128> {
        (self.lo == self.hi).then_some(self.lo)
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let lo = self.lo.max(other.lo);
        let hi = self.hi.min(other.hi);
        (lo <= hi).then_some(Self { lo, hi })
    }

    pub fn within(self, other: Self) -> bool {
        other.lo <= self.lo && self.hi <= other.hi
    }

    pub fn contains(self, value: i128) -> bool {
        (self.lo..=self.hi).contains(&value)
    }

    pub fn clamp(self, limits: Self) -> Self {
        Self {
            lo: self.lo.clamp(limits.lo, limits.hi),
            hi: self.hi.clamp(limits.lo, limits.hi),
        }
    }

    pub fn compare(self, cmp: Cmp, other: Self) -> Option<bool> {
        match cmp {
            Cmp::Eq if self.intersect(other).is_none() => Some(false),
            Cmp::Eq => Some(self.exact()? == other.exact()?),
            Cmp::Ne => self.compare(Cmp::Eq, other).map(|eq| !eq),
            Cmp::Lt if self.hi < other.lo => Some(true),
            Cmp::Lt if self.lo >= other.hi => Some(false),
            Cmp::Le if self.hi <= other.lo => Some(true),
            Cmp::Le if self.lo > other.hi => Some(false),
            Cmp::Gt | Cmp::Ge => other.compare(reverse(cmp), self),
            Cmp::Lt | Cmp::Le => None,
        }
    }

    pub fn refine(self, cmp: Cmp, other: Self) -> Option<Self> {
        let mut result = self;
        match cmp {
            Cmp::Eq => return self.intersect(other),
            Cmp::Ne => {
                if let Some(value) = other.exact() {
                    if self.lo == value {
                        result.lo += 1;
                    }
                    if self.hi == value {
                        result.hi -= 1;
                    }
                }
            }
            Cmp::Lt => result.hi = self.hi.min(other.hi - 1),
            Cmp::Le => result.hi = self.hi.min(other.hi),
            Cmp::Gt => result.lo = self.lo.max(other.lo + 1),
            Cmp::Ge => result.lo = self.lo.max(other.lo),
        }
        (result.lo <= result.hi).then_some(result)
    }

    /// 数学结果的包围区间。计算端点超出 i128 时放弃这次细化。
    pub fn arithmetic(self, op: ArithOp, right: Self, fix: bool) -> Option<Self> {
        use ArithOp::*;
        if matches!(op, Div | Rem) && right.contains(0) {
            return None;
        }
        if op == Rem && (self.exact().is_none() || right.exact().is_none()) {
            let limit = right.lo.abs().max(right.hi.abs()) - 1;
            return Some(Self {
                lo: self.lo.min(0).max(-limit),
                hi: self.hi.max(0).min(limit),
            });
        }
        if op == Shl && !(0 <= right.lo && right.hi <= 127) {
            return None;
        }
        let calculate = |a: i128, b: i128| match op {
            Add => a.checked_add(b),
            Sub => a.checked_sub(b),
            Mul => a.checked_mul(b).map(|n| if fix { n >> 32 } else { n }),
            Div => (if fix { a << 32 } else { a }).checked_div(b),
            Rem => a.checked_rem(b),
            Shl => {
                let bits = b as u32;
                a.checked_shl(bits).filter(|shifted| shifted >> bits == a)
            }
            Shr => Some(a >> b.clamp(0, 127)),
        };
        let mut result = Self::point(calculate(self.lo, right.lo)?);
        for (a, b) in [
            (self.lo, right.hi),
            (self.hi, right.lo),
            (self.hi, right.hi),
        ] {
            result = result.union(Self::point(calculate(a, b)?));
        }
        Some(result)
    }
}
