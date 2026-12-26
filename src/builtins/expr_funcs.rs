//! Math functions of `expr` (Tcl 8.6 names and results): abs acos asin atan atan2 bool ceil cos cosh double entier
//! exp floor fmod hypot int isqrt log log10 max min pow round sin sinh sqrt tan tanh wide.

use super::expr_num::Number;
use super::expr_ops::{number, truth};
use crate::error::TclError;
use crate::value::TclValue;

fn domain_error() -> TclError {
    TclError::new("domain error: argument not in valid range")
}

fn arity(name: &str, args: &[TclValue], count: usize) -> Result<(), TclError> {
    match args.len() {
        n if n < count => Err(TclError::new(format!("too few arguments to math function \"{name}\""))),
        n if n > count => Err(TclError::new(format!("too many arguments to math function \"{name}\""))),
        _ => Ok(()),
    }
}

fn float_arg(name: &str, args: &[TclValue], index: usize) -> Result<f64, TclError> {
    Ok(number(&args[index], name)?.as_f64())
}

/// A float result; NaN (from an argument outside the domain) is a domain error, as in Tcl.
fn checked(value: f64) -> Result<TclValue, TclError> {
    if value.is_nan() {
        Err(domain_error())
    } else {
        Ok(TclValue::Float(value))
    }
}

fn to_integer(value: f64) -> Result<TclValue, TclError> {
    if value.is_finite() && value.abs() < 9.2e18 {
        Ok(TclValue::Int(value.trunc() as i64))
    } else {
        Err(TclError::new(format!("integer value too large to represent: {value}")))
    }
}

pub(super) fn call(name: &str, args: &[TclValue]) -> Result<TclValue, TclError> {
    match name {
        "max" | "min" => extreme(name, args),
        "atan2" | "fmod" | "hypot" | "pow" => two_floats(name, args),
        "abs" | "bool" | "double" | "entier" | "int" | "isqrt" | "round" | "wide" => {
            arity(name, args, 1)?;
            conversion(name, &args[0])
        }
        _ => {
            arity(name, args, 1)?;
            one_float(name, float_arg(name, args, 0)?)
        }
    }
}

fn conversion(name: &str, arg: &TclValue) -> Result<TclValue, TclError> {
    if name == "bool" {
        return Ok(TclValue::Bool(truth(arg)?));
    }
    let n = number(arg, name)?;
    match (name, n) {
        ("abs", Number::Int(i)) => i.checked_abs().map(TclValue::Int).ok_or_else(|| TclError::new("integer overflow")),
        ("abs", Number::Float(f)) => Ok(TclValue::Float(f.abs())),
        ("double", _) => Ok(TclValue::Float(n.as_f64())),
        ("round", Number::Float(f)) => to_integer(f.round()),
        ("isqrt", _) => isqrt(n),
        (_, Number::Int(i)) => Ok(TclValue::Int(i)),
        (_, Number::Float(f)) => to_integer(f),
    }
}

fn isqrt(n: Number) -> Result<TclValue, TclError> {
    let value = n.as_f64();
    if value < 0.0 {
        return Err(domain_error());
    }
    let mut root = value.sqrt().floor() as i64;
    if let Number::Int(i) = n {
        // Correct the float estimate for large integers.
        while root.checked_mul(root).is_some_and(|sq| sq > i) {
            root -= 1;
        }
        while (root + 1).checked_mul(root + 1).is_some_and(|sq| sq <= i) {
            root += 1;
        }
    }
    Ok(TclValue::Int(root))
}

fn one_float(name: &str, x: f64) -> Result<TclValue, TclError> {
    let value = match name {
        "acos" => x.acos(),
        "asin" => x.asin(),
        "atan" => x.atan(),
        "ceil" => x.ceil(),
        "cos" => x.cos(),
        "cosh" => x.cosh(),
        "exp" => x.exp(),
        "floor" => x.floor(),
        "log" if x < 0.0 => f64::NAN,
        "log" => x.ln(),
        "log10" if x < 0.0 => f64::NAN,
        "log10" => x.log10(),
        "sin" => x.sin(),
        "sinh" => x.sinh(),
        "sqrt" => x.sqrt(),
        "tan" => x.tan(),
        "tanh" => x.tanh(),
        _ => return Err(TclError::new(format!("unknown math function \"{name}\""))),
    };
    checked(value)
}

fn two_floats(name: &str, args: &[TclValue]) -> Result<TclValue, TclError> {
    arity(name, args, 2)?;
    let (x, y) = (float_arg(name, args, 0)?, float_arg(name, args, 1)?);
    match name {
        "atan2" => checked(x.atan2(y)),
        "hypot" => checked(x.hypot(y)),
        "fmod" if y == 0.0 => Err(domain_error()),
        "fmod" => checked(x % y),
        _ => checked(x.powf(y)),
    }
}

/// `max` and `min` return the chosen argument itself (an integer stays an integer).
fn extreme(name: &str, args: &[TclValue]) -> Result<TclValue, TclError> {
    if args.is_empty() {
        return Err(TclError::new(format!("too few arguments to math function \"{name}\"")));
    }
    let mut best = number(&args[0], name)?;
    for arg in &args[1..] {
        let n = number(arg, name)?;
        let better = if name == "max" { n.as_f64() > best.as_f64() } else { n.as_f64() < best.as_f64() };
        if better {
            best = n;
        }
    }
    Ok(best.value())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(name: &str, args: &[TclValue]) -> String {
        call(name, args).expect("function").as_str().to_string()
    }

    #[test]
    fn functions_give_tcl_results() {
        let (i, f) = (TclValue::Int, TclValue::Float);
        assert_eq!(eval("int", &[f(-2.7)]), "-2");
        assert_eq!(eval("round", &[f(-2.5)]), "-3");
        assert_eq!(eval("round", &[f(2.4)]), "2");
        assert_eq!(eval("double", &[i(7)]), "7.0");
        assert_eq!(eval("abs", &[f(-3.5)]), "3.5");
        assert_eq!(eval("max", &[i(1), f(2.5)]), "2.5");
        assert_eq!(eval("max", &[i(2), i(3)]), "3");
        assert_eq!(eval("min", &[i(3), i(1)]), "1");
        assert_eq!(eval("isqrt", &[i(17)]), "4");
        assert_eq!(eval("sqrt", &[i(16)]), "4.0");
        assert_eq!(eval("hypot", &[i(3), i(4)]), "5.0");
        assert_eq!(eval("ceil", &[f(1.2)]), "2.0");
        assert_eq!(eval("floor", &[f(-1.2)]), "-2.0");
        assert_eq!(eval("fmod", &[i(-7), i(2)]), "-1.0");
        assert_eq!(eval("pow", &[i(2), i(3)]), "8.0");
        assert_eq!(eval("bool", &[i(2)]), "1");
        assert_eq!(eval("wide", &[f(3.7)]), "3");
    }

    #[test]
    fn bad_calls_are_errors() {
        assert!(call("sqrt", &[TclValue::Int(-1)]).is_err_and(|e| e.message.contains("domain error")));
        assert!(call("nosuch", &[TclValue::Int(1)]).is_err_and(|e| e.message.contains("unknown math function")));
        assert!(call("sqrt", &[]).is_err_and(|e| e.message.contains("too few")));
        assert!(call("pow", &[TclValue::Int(1)]).is_err());
        assert!(call("max", &[]).is_err());
    }
}
