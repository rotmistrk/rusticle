//! `expr` operators with Tcl semantics: integers stay integers (division rounds toward minus infinity), a float
//! operand makes the result a float, comparisons are numeric when both sides are numbers and textual otherwise.

use super::expr_num::{to_number, Number};
use crate::error::TclError;
use crate::value::TclValue;

fn non_numeric(value: &TclValue, op: &str) -> TclError {
    let text = value.as_str();
    if text.trim().is_empty() {
        TclError::new(format!("can't use empty string as operand of \"{op}\""))
    } else {
        TclError::new(format!("can't use non-numeric string \"{text}\" as operand of \"{op}\""))
    }
}

fn float_operand(op: &str) -> TclError {
    TclError::new(format!("can't use floating-point value as operand of \"{op}\""))
}

fn overflow() -> TclError {
    TclError::new("integer overflow")
}

pub(super) fn number(value: &TclValue, op: &str) -> Result<Number, TclError> {
    to_number(value).ok_or_else(|| non_numeric(value, op))
}

fn integer(value: &TclValue, op: &str) -> Result<i64, TclError> {
    match number(value, op)? {
        Number::Int(n) => Ok(n),
        Number::Float(_) => Err(float_operand(op)),
    }
}

/// Truth of a value: numbers are true when not zero, words as in Tcl (`true`/`false`, `yes`/`no`, `on`/`off`).
pub(super) fn truth(value: &TclValue) -> Result<bool, TclError> {
    if let Some(n) = to_number(value) {
        return Ok(n.as_f64() != 0.0);
    }
    match value.as_str().trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => Ok(true),
        "false" | "no" | "off" => Ok(false),
        _ => Err(TclError::new(format!(
            "expected boolean value but got \"{}\"",
            value.as_str()
        ))),
    }
}

pub(super) fn unary(op: &str, value: &TclValue) -> Result<TclValue, TclError> {
    match op {
        "!" => Ok(TclValue::Bool(!truth(value)?)),
        "~" => Ok(TclValue::Int(!integer(value, op)?)),
        "+" => Ok(number(value, op)?.value()),
        _ => match number(value, op)? {
            Number::Int(n) => n.checked_neg().map(TclValue::Int).ok_or_else(overflow),
            Number::Float(f) => Ok(TclValue::Float(-f)),
        },
    }
}

pub(super) fn binary(op: &str, left: &TclValue, right: &TclValue) -> Result<TclValue, TclError> {
    match op {
        "eq" => Ok(TclValue::Bool(left.as_str() == right.as_str())),
        "ne" => Ok(TclValue::Bool(left.as_str() != right.as_str())),
        "in" | "ni" => {
            let found = right.as_list()?.iter().any(|item| item.as_str() == left.as_str());
            Ok(TclValue::Bool(found == (op == "in")))
        }
        "==" | "!=" | "<" | ">" | "<=" | ">=" => Ok(TclValue::Bool(compare(op, left, right))),
        "&" | "|" | "^" | "<<" | ">>" => bitwise(op, integer(left, op)?, integer(right, op)?),
        _ => arithmetic(op, number(left, op)?, number(right, op)?),
    }
}

fn compare(op: &str, left: &TclValue, right: &TclValue) -> bool {
    let ordering = match (to_number(left), to_number(right)) {
        (Some(Number::Int(a)), Some(Number::Int(b))) => a.partial_cmp(&b),
        (Some(a), Some(b)) => a.as_f64().partial_cmp(&b.as_f64()),
        _ => left.as_str().partial_cmp(&right.as_str()),
    };
    let Some(ordering) = ordering else {
        // NaN compares unequal to everything.
        return op == "!=";
    };
    match op {
        "==" => ordering.is_eq(),
        "!=" => ordering.is_ne(),
        "<" => ordering.is_lt(),
        ">" => ordering.is_gt(),
        "<=" => ordering.is_le(),
        _ => ordering.is_ge(),
    }
}

fn bitwise(op: &str, a: i64, b: i64) -> Result<TclValue, TclError> {
    let shift = || u32::try_from(b).map_err(|_| TclError::new("negative shift argument"));
    Ok(TclValue::Int(match op {
        "&" => a & b,
        "|" => a | b,
        "^" => a ^ b,
        "<<" => a.checked_shl(shift()?).ok_or_else(overflow)?,
        _ => a.checked_shr(shift()?).unwrap_or(if a < 0 { -1 } else { 0 }),
    }))
}

fn arithmetic(op: &str, a: Number, b: Number) -> Result<TclValue, TclError> {
    match (a, b) {
        (Number::Int(x), Number::Int(y)) => integer_arithmetic(op, x, y),
        _ if op == "%" => Err(float_operand(op)),
        _ => Ok(TclValue::Float(float_arithmetic(op, a.as_f64(), b.as_f64()))),
    }
}

fn integer_arithmetic(op: &str, a: i64, b: i64) -> Result<TclValue, TclError> {
    let result = match op {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "/" | "%" if b == 0 => return Err(TclError::new("divide by zero")),
        "/" => a.checked_div_euclid(b).map(|_| floor_div(a, b)),
        "%" => Some(a - b * floor_div(a, b)),
        _ => return integer_power(a, b),
    };
    result.map(TclValue::Int).ok_or_else(overflow)
}

/// Integer division rounding toward minus infinity (Tcl: -7/2 is -4).
fn floor_div(a: i64, b: i64) -> i64 {
    let quotient = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        quotient - 1
    } else {
        quotient
    }
}

fn integer_power(base: i64, exponent: i64) -> Result<TclValue, TclError> {
    if exponent < 0 {
        return match base {
            0 => Err(TclError::new("exponentiation of zero by negative power")),
            1 => Ok(TclValue::Int(1)),
            -1 => Ok(TclValue::Int(if exponent % 2 == 0 { 1 } else { -1 })),
            _ => Ok(TclValue::Int(0)),
        };
    }
    let exponent = u32::try_from(exponent).map_err(|_| overflow())?;
    base.checked_pow(exponent).map(TclValue::Int).ok_or_else(overflow)
}

fn float_arithmetic(op: &str, a: f64, b: f64) -> f64 {
    match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" => a / b,
        _ => a.powf(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(n: i64) -> TclValue {
        TclValue::Int(n)
    }

    #[test]
    fn integer_division_and_remainder_round_toward_minus_infinity() {
        for (a, b, q, r) in [(-7, 2, -4, 1), (7, -2, -4, -1), (7, 2, 3, 1), (-7, -2, 3, -1)] {
            assert_eq!(binary("/", &int(a), &int(b)).expect("div").as_str(), q.to_string());
            assert_eq!(binary("%", &int(a), &int(b)).expect("mod").as_str(), r.to_string());
        }
        assert!(binary("/", &int(1), &int(0)).is_err());
    }

    #[test]
    fn powers_follow_tcl() {
        assert_eq!(binary("**", &int(2), &int(10)).expect("pow").as_str(), "1024");
        assert_eq!(binary("**", &int(2), &int(-1)).expect("pow").as_str(), "0");
        assert_eq!(binary("**", &int(-1), &int(-3)).expect("pow").as_str(), "-1");
        assert!(binary("**", &int(0), &int(-1)).is_err());
        assert!(binary("**", &int(10), &int(30)).is_err(), "overflow");
    }

    #[test]
    fn comparisons_are_numeric_or_textual() {
        let s = |t: &str| TclValue::Str(t.into());
        assert_eq!(binary("==", &s("10"), &s("10.0")).expect("cmp").as_str(), "1");
        assert_eq!(binary("eq", &s("10"), &s("10.0")).expect("cmp").as_str(), "0");
        assert_eq!(binary("<", &s("abc"), &s("abd")).expect("cmp").as_str(), "1");
        assert_eq!(binary("in", &s("b"), &s("a b c")).expect("in").as_str(), "1");
        assert_eq!(binary("ni", &s("z"), &s("a b")).expect("ni").as_str(), "1");
    }

    #[test]
    fn operand_errors_name_the_operator() {
        let message = binary("+", &TclValue::Str("a".into()), &int(1)).expect_err("non-numeric").message;
        assert!(message.contains("non-numeric") && message.contains("\"+\""), "{message}");
        assert!(binary("%", &TclValue::Float(7.5), &int(2)).is_err());
        assert!(binary("&", &TclValue::Float(1.0), &int(2)).is_err());
    }
}
