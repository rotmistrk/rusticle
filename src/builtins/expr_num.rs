//! Numbers in expressions: literals (`42`, `0x1f`, `0o17`, `0b101`, `017`, `1.5`, `.5`, `1e3`, `Inf`) and the
//! numeric reading of operand values, as in Tcl 8.6.

use crate::error::TclError;
use crate::value::TclValue;

/// A numeric operand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Number {
    Int(i64),
    Float(f64),
}

impl Number {
    pub(crate) fn as_f64(self) -> f64 {
        match self {
            Number::Int(n) => n as f64,
            Number::Float(f) => f,
        }
    }

    pub(crate) fn value(self) -> TclValue {
        match self {
            Number::Int(n) => TclValue::Int(n),
            Number::Float(f) => TclValue::Float(f),
        }
    }
}

fn digits_while(chars: &[char], mut i: usize, accept: impl Fn(char) -> bool) -> usize {
    while i < chars.len() && accept(chars[i]) {
        i += 1;
    }
    i
}

fn radix_of(chars: &[char], start: usize) -> Option<u32> {
    if chars.get(start) != Some(&'0') {
        return None;
    }
    match chars.get(start + 1) {
        Some('x') | Some('X') => Some(16),
        Some('o') | Some('O') => Some(8),
        Some('b') | Some('B') => Some(2),
        _ => None,
    }
}

fn integer(text: &str, radix: u32) -> Result<Number, TclError> {
    i64::from_str_radix(text, radix)
        .map(Number::Int)
        .map_err(|_| TclError::new(format!("integer value too large to represent or invalid: \"{text}\"")))
}

/// End of the decimal part (digits, fraction, exponent) starting at `start`, and whether it is a float.
fn decimal_end(chars: &[char], start: usize) -> (usize, bool) {
    let mut i = digits_while(chars, start, |c| c.is_ascii_digit());
    let mut float = false;
    if chars.get(i) == Some(&'.') {
        float = true;
        i = digits_while(chars, i + 1, |c| c.is_ascii_digit());
    }
    if matches!(chars.get(i), Some('e') | Some('E')) {
        let mut j = i + 1;
        if matches!(chars.get(j), Some('+') | Some('-')) {
            j += 1;
        }
        let end = digits_while(chars, j, |c| c.is_ascii_digit());
        if end > j {
            float = true;
            i = end;
        }
    }
    (i, float)
}

/// Scans a number literal starting at `start` (a digit, or `.` before a digit). Returns it and the end position.
pub(super) fn scan_number(chars: &[char], start: usize) -> Result<(Number, usize), TclError> {
    if let Some(radix) = radix_of(chars, start) {
        let end = digits_while(chars, start + 2, |c| c.is_digit(radix));
        let text: String = chars[start + 2..end].iter().collect();
        if text.is_empty() {
            return Err(TclError::new("invalid number in expression"));
        }
        return Ok((integer(&text, radix)?, end));
    }
    let (end, float) = decimal_end(chars, start);
    let text: String = chars[start..end].iter().collect();
    if float {
        let value = text
            .parse::<f64>()
            .map_err(|_| TclError::new(format!("invalid number \"{text}\"")))?;
        return Ok((Number::Float(value), end));
    }
    // Tcl 8.6: a leading zero means octal.
    if text.len() > 1 && text.starts_with('0') {
        return Ok((integer(&text[1..], 8)?, end));
    }
    Ok((integer(&text, 10)?, end))
}

/// The number a whole string stands for (surrounding white space and a sign allowed), if it is one.
pub(crate) fn parse_number(text: &str) -> Option<Number> {
    let trimmed = text.trim();
    let (negative, body) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let number = match body {
        "Inf" | "inf" | "Infinity" | "infinity" => Number::Float(f64::INFINITY),
        "NaN" | "nan" => Number::Float(f64::NAN),
        _ => {
            let chars: Vec<char> = body.chars().collect();
            let starts_number = chars.first().is_some_and(|c| c.is_ascii_digit())
                || (chars.first() == Some(&'.') && chars.get(1).is_some_and(|c| c.is_ascii_digit()));
            if !starts_number {
                return None;
            }
            match scan_number(&chars, 0) {
                Ok((n, end)) if end == chars.len() => n,
                _ => return None,
            }
        }
    };
    Some(if negative { negate(number)? } else { number })
}

fn negate(number: Number) -> Option<Number> {
    match number {
        Number::Int(n) => n.checked_neg().map(Number::Int),
        Number::Float(f) => Some(Number::Float(-f)),
    }
}

/// The numeric reading of a value, if it has one.
pub(crate) fn to_number(value: &TclValue) -> Option<Number> {
    match value {
        TclValue::Int(n) => Some(Number::Int(*n)),
        TclValue::Float(f) => Some(Number::Float(*f)),
        TclValue::Bool(b) => Some(Number::Int(i64::from(*b))),
        other => parse_number(&other.as_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_in_all_bases_and_forms() {
        for (text, expected) in [
            ("42", Number::Int(42)),
            ("0x1F", Number::Int(31)),
            ("0o17", Number::Int(15)),
            ("017", Number::Int(15)),
            ("0b101", Number::Int(5)),
            ("1.5", Number::Float(1.5)),
            (".5", Number::Float(0.5)),
            ("5.", Number::Float(5.0)),
            ("1e3", Number::Float(1000.0)),
            ("2.5E-5", Number::Float(2.5e-5)),
            (" -7 ", Number::Int(-7)),
            ("+3", Number::Int(3)),
            ("-Inf", Number::Float(f64::NEG_INFINITY)),
        ] {
            assert_eq!(parse_number(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn non_numbers_are_rejected() {
        for text in ["", "abc", "1x", "08", "0x", "1e", "--1", "1 2"] {
            assert_eq!(parse_number(text), None, "{text}");
        }
    }
}
