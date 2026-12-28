//! Python value equality for update bookkeeping.
use crate::workflow::json::{Json, JsonInt};

// Compare integral floats as exact integers. Decimal display and conversion
// of the integer to f64 can lose the distinction around large powers of two.
fn integer_float(integer: &JsonInt, float: f64) -> bool {
    if !float.is_finite() || float.fract() != 0.0 {
        return false;
    }
    if float == 0.0 {
        return integer.is_zero();
    }
    if integer.is_negative() != float.is_sign_negative() || integer.digits().len() > 309 {
        return false;
    }
    let bits = float.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let significand = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
    if exponent <= 0 {
        return (significand >> exponent.unsigned_abs()).to_string() == integer.digits();
    }
    let mut digits: Vec<u8> = significand
        .to_string()
        .bytes()
        .rev()
        .map(|b| b - b'0')
        .collect();
    for _ in 0..exponent {
        let mut carry = 0;
        for digit in &mut digits {
            let doubled = *digit * 2 + carry;
            *digit = doubled % 10;
            carry = doubled / 10;
        }
        if carry != 0 {
            digits.push(carry);
        }
    }
    digits
        .iter()
        .rev()
        .map(|d| d + b'0')
        .eq(integer.digits().bytes())
}

pub(super) fn equal(left: &Json, right: &Json) -> bool {
    match (left, right) {
        (Json::Object(a), Json::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| equal(value, other)))
        }
        (Json::Array(a), Json::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
        }
        (Json::Int(n), Json::Float(f)) | (Json::Float(f), Json::Int(n)) => integer_float(n, *f),
        (Json::Bool(b), Json::Int(n)) | (Json::Int(n), Json::Bool(b)) => {
            n.to_i64() == Some(i64::from(u8::from(*b)))
        }
        (Json::Bool(b), Json::Float(f)) | (Json::Float(f), Json::Bool(b)) => {
            f64::from(u8::from(*b)) == *f
        }
        _ => left == right,
    }
}

pub(super) fn equal_fields(
    left: &crate::workflow::json::JsonObject,
    right: &crate::workflow::json::JsonObject,
    keys: &[&str],
) -> bool {
    keys.iter().all(|key| {
        equal(
            left.get(key).unwrap_or(&Json::Null),
            right.get(key).unwrap_or(&Json::Null),
        )
    })
}
