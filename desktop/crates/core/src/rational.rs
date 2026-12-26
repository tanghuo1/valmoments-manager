//! 有理数。时间基、帧率、SAR 和时间点全部用整数对表示，禁止浮点累加。
//! 所有运算检查溢出（i128 中间值），溢出返回错误而不是静默截断。

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rational {
    pub num: i64,
    pub den: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RationalError {
    #[error("分母为零")]
    ZeroDenominator,
    #[error("有理数运算溢出")]
    Overflow,
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

impl Rational {
    pub const ZERO: Rational = Rational { num: 0, den: 1 };
    pub const ONE: Rational = Rational { num: 1, den: 1 };

    pub fn new(num: i64, den: i64) -> Result<Self, RationalError> {
        Self::from_i128(num as i128, den as i128)
    }

    pub fn int(v: i64) -> Self {
        Rational { num: v, den: 1 }
    }

    pub fn from_i128(num: i128, den: i128) -> Result<Self, RationalError> {
        if den == 0 {
            return Err(RationalError::ZeroDenominator);
        }
        let (mut n, mut d) = (num, den);
        if d < 0 {
            n = -n;
            d = -d;
        }
        let g = gcd(n, d).max(1);
        n /= g;
        d /= g;
        if n > i64::MAX as i128 || n < i64::MIN as i128 || d > i64::MAX as i128 {
            return Err(RationalError::Overflow);
        }
        Ok(Rational { num: n as i64, den: d as i64 })
    }

    pub fn add(self, o: Rational) -> Result<Self, RationalError> {
        let n = (self.num as i128) * (o.den as i128) + (o.num as i128) * (self.den as i128);
        Self::from_i128(n, (self.den as i128) * (o.den as i128))
    }
    pub fn sub(self, o: Rational) -> Result<Self, RationalError> {
        self.add(Rational { num: -o.num, den: o.den })
    }
    pub fn mul(self, o: Rational) -> Result<Self, RationalError> {
        Self::from_i128((self.num as i128) * (o.num as i128), (self.den as i128) * (o.den as i128))
    }
    pub fn div(self, o: Rational) -> Result<Self, RationalError> {
        if o.num == 0 {
            return Err(RationalError::ZeroDenominator);
        }
        Self::from_i128((self.num as i128) * (o.den as i128), (self.den as i128) * (o.num as i128))
    }
    pub fn mul_int(self, v: i64) -> Result<Self, RationalError> {
        self.mul(Rational::int(v))
    }
    pub fn recip(self) -> Result<Self, RationalError> {
        Rational::ONE.div(self)
    }

    /// 四舍五入，半数向上（+∞ 方向）。用于累计帧数/采样数分配。
    pub fn round_half_up(self) -> i64 {
        let n = self.num as i128;
        let d = self.den as i128;
        // floor((2n + d) / 2d)
        let t = 2 * n + d;
        let dd = 2 * d;
        (t.div_euclid(dd)) as i64
    }
    pub fn floor(self) -> i64 {
        (self.num as i128).div_euclid(self.den as i128) as i64
    }
    pub fn ceil(self) -> i64 {
        -((-(self.num as i128)).div_euclid(self.den as i128) as i64)
    }
    pub fn is_positive(self) -> bool {
        self.num > 0
    }
    pub fn to_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// 秒数的十进制字符串，向下截到微秒（ffmpeg 内部精度是微秒）。
    /// 向下取整保证 "pts >= 值" 时目标帧仍被选中，前一帧（至少差 1/1000 秒）不会被选中。
    pub fn to_seconds_floor_us(self) -> String {
        let us = (self.num as i128 * 1_000_000).div_euclid(self.den as i128);
        let neg = us < 0;
        let a = us.abs();
        format!("{}{}.{:06}", if neg { "-" } else { "" }, a / 1_000_000, a % 1_000_000)
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Rational {
    fn cmp(&self, o: &Self) -> Ordering {
        ((self.num as i128) * (o.den as i128)).cmp(&((o.num as i128) * (self.den as i128)))
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

/// 序列化为 [num, den]，与样例 JSON 一致。
impl Serialize for Rational {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        [self.num, self.den].serialize(s)
    }
}
impl<'de> Deserialize<'de> for Rational {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v: [i64; 2] = Deserialize::deserialize(d)?;
        Rational::new(v[0], v[1]).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basic() {
        let a = Rational::new(1, 3).unwrap();
        let b = Rational::new(1, 6).unwrap();
        assert_eq!(a.add(b).unwrap(), Rational::new(1, 2).unwrap());
        assert_eq!(Rational::new(5, 2).unwrap().round_half_up(), 3);
        assert_eq!(Rational::new(-5, 2).unwrap().round_half_up(), -2);
        assert_eq!(Rational::new(7, 3).unwrap().floor(), 2);
        assert_eq!(Rational::new(7, 3).unwrap().ceil(), 3);
        assert_eq!(Rational::new(-7, 3).unwrap().floor(), -3);
        assert!(Rational::new(1, 0).is_err());
        assert_eq!(Rational::new(720000, 90000).unwrap(), Rational::int(8));
        assert_eq!(Rational::new(1, 3).unwrap().to_seconds_floor_us(), "0.333333");
        assert_eq!(Rational::new(-1, 3).unwrap().to_seconds_floor_us(), "-0.333334");
    }
    #[test]
    fn overflow_detected() {
        let big = Rational::int(i64::MAX);
        assert_eq!(big.mul_int(2), Err(RationalError::Overflow));
    }
}
