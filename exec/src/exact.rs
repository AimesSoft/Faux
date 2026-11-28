use num_bigint::{BigInt, Sign};
use std::{cmp::Ordering, fmt, str::FromStr};

#[derive(Clone, Debug)]
pub struct Exact(BigInt, BigInt);

impl PartialEq for Exact {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Exact {}
impl PartialOrd for Exact {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Exact {
    fn cmp(&self, other: &Self) -> Ordering {
        (&self.0 * &other.1).cmp(&(&other.0 * &self.1))
    }
}
impl fmt::Display for Exact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)?;
        if self.1 != BigInt::from(1) {
            write!(formatter, "/{}", self.1)?;
        }
        Ok(())
    }
}
impl FromStr for Exact {
    type Err = ();
    fn from_str(text: &str) -> Result<Self, ()> {
        if let Some((num, den)) = text.split_once('/') {
            let den: BigInt = den.parse().map_err(|_| ())?;
            return (den.sign() == Sign::Plus)
                .then(|| num.parse().map(|num| Self(num, den)).map_err(|_| ()))
                .ok_or(())?;
        }
        let (mantissa, exp) = match text.split_once(['e', 'E']) {
            None => (text, 0_i64),
            Some((mantissa, exp)) => (mantissa, exp.parse().map_err(|_| ())?),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let num: BigInt = format!("{whole}{fraction}").parse().map_err(|_| ())?;
        let shift = exp.checked_sub(fraction.len() as i64).ok_or(())?;
        let power = BigInt::from(10).pow(shift.unsigned_abs().try_into().map_err(|_| ())?);
        Ok(if shift < 0 {
            Self(num, power)
        } else {
            Self(num * power, 1.into())
        })
    }
}
impl Exact {
    pub fn integer(value: i128) -> Self {
        Self(value.into(), 1.into())
    }
    pub fn as_integer(&self) -> Option<&BigInt> {
        (self.1 == BigInt::from(1)).then_some(&self.0)
    }
    pub fn add(&self, other: &Self) -> Self {
        if self.1 == other.1 {
            return Self(&self.0 + &other.0, self.1.clone());
        }
        Self(&self.0 * &other.1 + &other.0 * &self.1, &self.1 * &other.1)
    }
    pub fn mul(&self, other: &Self) -> Self {
        Self(&self.0 * &other.0, &self.1 * &other.1)
    }
    pub fn fixed(raw: i64) -> Self {
        Self(raw.into(), BigInt::from(1) << 32)
    }
    pub fn fixed_literal(raw: i64) -> String {
        format!("{}e-32", BigInt::from(raw) * BigInt::from(5).pow(32))
    }
    pub fn nearest_fixed(&self) -> Option<i64> {
        if self < &Self::fixed(i64::MIN) || self > &Self::fixed(i64::MAX) {
            return None;
        }
        let scaled = (self.0.magnitude() << 32) + (self.1.magnitude() >> 1);
        BigInt::from_biguint(self.0.sign(), scaled / self.1.magnitude())
            .try_into()
            .ok()
    }
    pub fn floor_fixed(&self) -> Option<i64> {
        let scaled: BigInt = &self.0 << 32;
        let rem = &scaled % &self.1;
        (scaled / &self.1 - i32::from(rem.sign() == Sign::Minus))
            .try_into()
            .ok()
    }
    pub fn float(bits: u64, single: bool) -> Option<Self> {
        let (fraction, bias) = if single { (23, 127) } else { (52, 1023) };
        let unit = 1u64 << fraction;
        let exp = (bits / unit) & (2 * bias + 1);
        if exp == 2 * bias + 1 || (single && bits > u32::MAX as u64) {
            return None;
        }
        let mut num = BigInt::from(bits % unit + if exp == 0 { 0 } else { unit });
        if bits / unit > 2 * bias + 1 {
            num = -num;
        }
        let shift = exp.max(1) as i32 - bias as i32 - fraction;
        Some(if shift < 0 {
            Self(num, BigInt::from(1) << -shift)
        } else {
            Self(num << shift, 1.into())
        })
    }
    pub fn float_bits(&self, single: bool) -> Option<u64> {
        let (fraction, bias) = if single { (23, 127) } else { (52, 1023) };
        let sign = u64::from(self.0.sign() == Sign::Minus) << if single { 31 } else { 63 };
        let num = self.0.magnitude();
        let den = self.1.magnitude();
        if num.bits() == 0 {
            return Some(0);
        }
        let mut exp = num.bits() as i64 - den.bits() as i64;
        if (num << (-exp).max(0)) < (den << exp.max(0)) {
            exp -= 1;
        }
        exp = exp.max(1 - bias);
        if exp > bias {
            return None;
        }
        let shift = fraction - exp;
        let num = num << shift.max(0);
        let den = den << (-shift).max(0);
        let mut rounded: u64 = (&num / &den).try_into().ok()?;
        let twice = (num % &den) << 1;
        if twice > den || (twice == den && rounded % 2 == 1) {
            rounded += 1;
        }
        let unit = 1 << fraction;
        if rounded == 2 * unit {
            rounded = unit;
            exp += 1;
        }
        if exp > bias {
            return None;
        }
        Some(sign | (rounded + ((exp + bias - 1) as u64 * unit)))
    }
}
