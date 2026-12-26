//! `format formatString ?arg ...?` — printf-style formatting as in Tcl: flags `- + space 0 #`, width and precision
//! (numbers or `*`), size modifiers `h l ll` (accepted, no effect), conversions `d i u x X o c s f e E g G %`.
//! Without the `l` modifier, `u x X o` show negative values as 32-bit numbers (Tcl: `format %x -1` is ffffffff).

use super::expr_num::{to_number, Number};
use crate::error::TclError;
use crate::interpreter::Interpreter;
use crate::value::TclValue;

#[derive(Clone, Debug, Default, PartialEq)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    zero: bool,
    alternate: bool,
    width: usize,
    precision: Option<usize>,
    long: bool,
    conversion: char,
}

/// The arguments still to be formatted.
struct Args<'a> {
    values: &'a [TclValue],
    next: usize,
}

impl Args<'_> {
    fn take(&mut self) -> Result<&TclValue, TclError> {
        let value = self
            .values
            .get(self.next)
            .ok_or_else(|| TclError::new("not enough arguments for all format specifiers"))?;
        self.next += 1;
        Ok(value)
    }

    fn take_count(&mut self) -> Result<usize, TclError> {
        let value = self.take()?;
        integer(value).map(|n| n.unsigned_abs() as usize)
    }
}

pub(super) fn cmd_format(_interp: &mut Interpreter, args: &[TclValue]) -> Result<TclValue, TclError> {
    let Some(format) = args.first() else {
        return Err(TclError::new("wrong # args: should be \"format formatString ?arg ...?\""));
    };
    let chars: Vec<char> = format.as_str().chars().collect();
    let mut values = Args { values: &args[1..], next: 0 };
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let (spec, next) = parse_spec(&chars, i + 1, &mut values)?;
        i = next;
        out.push_str(&convert(&spec, &mut values)?);
    }
    Ok(TclValue::Str(out))
}

fn parse_flags(chars: &[char], mut i: usize, spec: &mut Spec) -> usize {
    while let Some(&c) = chars.get(i) {
        match c {
            '-' => spec.left = true,
            '+' => spec.plus = true,
            ' ' => spec.space = true,
            '0' => spec.zero = true,
            '#' => spec.alternate = true,
            _ => break,
        }
        i += 1;
    }
    i
}

fn parse_count(chars: &[char], mut i: usize, values: &mut Args<'_>) -> Result<(Option<usize>, usize), TclError> {
    if chars.get(i) == Some(&'*') {
        return Ok((Some(values.take_count()?), i + 1));
    }
    let start = i;
    while chars.get(i).is_some_and(|c| c.is_ascii_digit()) {
        i += 1;
    }
    let text: String = chars[start..i].iter().collect();
    Ok((text.parse().ok(), i))
}

fn parse_spec(chars: &[char], start: usize, values: &mut Args<'_>) -> Result<(Spec, usize), TclError> {
    let mut spec = Spec::default();
    let mut i = parse_flags(chars, start, &mut spec);
    let (width, next) = parse_count(chars, i, values)?;
    spec.width = width.unwrap_or(0);
    i = next;
    if chars.get(i) == Some(&'.') {
        let (precision, next) = parse_count(chars, i + 1, values)?;
        spec.precision = Some(precision.unwrap_or(0));
        i = next;
    }
    while let Some(&c @ ('h' | 'l' | 'L')) = chars.get(i) {
        spec.long |= c == 'l';
        i += 1;
    }
    match chars.get(i) {
        Some(&c) => {
            spec.conversion = c;
            Ok((spec, i + 1))
        }
        None => Err(TclError::new("format string ended in middle of field specifier")),
    }
}

fn integer(value: &TclValue) -> Result<i64, TclError> {
    match to_number(value) {
        Some(Number::Int(n)) => Ok(n),
        _ => Err(TclError::new(format!("expected integer but got \"{}\"", value.as_str()))),
    }
}

fn float(value: &TclValue) -> Result<f64, TclError> {
    to_number(value)
        .map(Number::as_f64)
        .ok_or_else(|| TclError::new(format!("expected floating-point number but got \"{}\"", value.as_str())))
}

fn convert(spec: &Spec, values: &mut Args<'_>) -> Result<String, TclError> {
    match spec.conversion {
        '%' => Ok("%".to_string()),
        's' => {
            let text = values.take()?.as_str().to_string();
            let cut: String = match spec.precision {
                Some(p) => text.chars().take(p).collect(),
                None => text,
            };
            Ok(pad(spec, "", &cut))
        }
        'c' => {
            let code = u32::try_from(integer(values.take()?)?).ok().and_then(char::from_u32);
            Ok(pad(spec, "", &code.unwrap_or('\u{fffd}').to_string()))
        }
        'd' | 'i' => signed(spec, integer(values.take()?)?),
        'u' | 'x' | 'X' | 'o' => Ok(unsigned(spec, integer(values.take()?)?)),
        'f' | 'F' | 'e' | 'E' | 'g' | 'G' => Ok(floating(spec, float(values.take()?)?)),
        other => Err(TclError::new(format!("bad field specifier \"{other}\""))),
    }
}

fn sign_of(spec: &Spec, negative: bool) -> &'static str {
    match (negative, spec.plus, spec.space) {
        (true, _, _) => "-",
        (false, true, _) => "+",
        (false, false, true) => " ",
        _ => "",
    }
}

/// `body` padded to the width: on the right with `-`, with zeros after the sign/prefix with `0`, else with spaces.
fn pad(spec: &Spec, prefix: &str, body: &str) -> String {
    let len = prefix.chars().count() + body.chars().count();
    let fill = spec.width.saturating_sub(len);
    if spec.left {
        format!("{prefix}{body}{}", " ".repeat(fill))
    } else if spec.zero && spec.conversion != 's' && spec.conversion != 'c' {
        format!("{prefix}{}{body}", "0".repeat(fill))
    } else {
        format!("{}{prefix}{body}", " ".repeat(fill))
    }
}

/// Integer digits with the precision as the minimum number of digits (zero padding is then off, as in C).
fn with_precision(spec: &Spec, digits: String) -> (String, Spec) {
    let mut spec = spec.clone();
    match spec.precision {
        Some(p) => {
            spec.zero = false;
            (format!("{}{digits}", "0".repeat(p.saturating_sub(digits.len()))), spec)
        }
        None => (digits, spec),
    }
}

fn signed(spec: &Spec, value: i64) -> Result<String, TclError> {
    let (digits, spec) = with_precision(spec, value.unsigned_abs().to_string());
    Ok(pad(&spec, sign_of(&spec, value < 0), &digits))
}

fn unsigned(spec: &Spec, value: i64) -> String {
    let bits: u64 = if !spec.long && i32::try_from(value).is_ok() {
        u64::from(value as i32 as u32)
    } else {
        value as u64
    };
    let (digits, prefix) = match spec.conversion {
        'x' => (format!("{bits:x}"), "0x"),
        'X' => (format!("{bits:X}"), "0X"),
        'o' => (format!("{bits:o}"), "0"),
        _ => (bits.to_string(), ""),
    };
    let prefix = if spec.alternate && bits != 0 { prefix } else { "" };
    let (digits, spec) = with_precision(spec, digits);
    pad(&spec, prefix, &digits)
}

fn floating(spec: &Spec, value: f64) -> String {
    // As in C, -0.0 keeps its sign ("-0.000000").
    let sign = sign_of(spec, value.is_sign_negative() && !value.is_nan());
    let magnitude = value.abs();
    if !magnitude.is_finite() {
        let mut plain = spec.clone();
        plain.zero = false;
        return pad(&plain, sign, if magnitude.is_nan() { "nan" } else { "inf" });
    }
    let precision = spec.precision.unwrap_or(6);
    let body = match spec.conversion {
        'e' | 'E' => exponential(magnitude, precision, spec.conversion == 'E'),
        'g' | 'G' => general(magnitude, precision, spec),
        _ => format!("{magnitude:.precision$}"),
    };
    let body = if spec.alternate && precision == 0 && !body.contains('.') && spec.conversion == 'f' {
        format!("{body}.")
    } else {
        body
    };
    pad(spec, sign, &body)
}

/// `d.ddde+XX`: at least two exponent digits, as in C.
fn exponential(value: f64, precision: usize, upper: bool) -> String {
    let text = format!("{value:.precision$e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let sign = if exponent < 0 { '-' } else { '+' };
    let e = if upper { 'E' } else { 'e' };
    format!("{mantissa}{e}{sign}{:02}", exponent.unsigned_abs())
}

/// `%g`: `%e` for very small or large exponents, `%f` otherwise; trailing zeros removed unless `#`.
fn general(value: f64, precision: usize, spec: &Spec) -> String {
    let p = precision.max(1);
    let exponent = if value == 0.0 {
        0
    } else {
        let text = format!("{value:.prec$e}", prec = p - 1);
        text.split_once('e').and_then(|(_, e)| e.parse::<i32>().ok()).unwrap_or(0)
    };
    let upper = spec.conversion == 'G';
    let text = if exponent < -4 || exponent >= p as i32 {
        exponential(value, p - 1, upper)
    } else {
        let decimals = usize::try_from(p as i32 - 1 - exponent).unwrap_or(0);
        format!("{value:.decimals$}")
    };
    if spec.alternate {
        text
    } else {
        strip_zeros(&text)
    }
}

fn strip_zeros(text: &str) -> String {
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    };
    let mantissa = if mantissa.contains('.') {
        mantissa.trim_end_matches('0').trim_end_matches('.')
    } else {
        mantissa
    };
    format!("{mantissa}{exponent}")
}

#[cfg(test)]
mod tests {
    use crate::interpreter::Interpreter;

    fn run(script: &str) -> String {
        let mut interp = Interpreter::new();
        match interp.eval(script) {
            Ok(v) => v.as_str().to_string(),
            Err(e) => format!("ERROR {}", e.message),
        }
    }

    /// Results checked against tclsh 8.6.
    #[test]
    fn conversions_match_tcl() {
        for (script, tcl) in [
            ("format %d 42", "42"),
            ("format %5.2f 3.14159", " 3.14"),
            ("format %s-%s a b", "a-b"),
            ("format %x 255", "ff"),
            ("format %05d 42", "00042"),
            ("format {%-4s|} ab", "ab  |"),
            ("format %e 1234.5", "1.234500e+03"),
            ("format %g 0.0001", "0.0001"),
            ("format %g 1e-5", "1e-05"),
            ("format %c 65", "A"),
            ("format %%", "%"),
            ("format %o 8", "10"),
            ("format %+d 5", "+5"),
            ("format %.3s abcdef", "abc"),
            ("format %i 7", "7"),
            ("format %X 255", "FF"),
            ("format %#x 255", "0xff"),
            ("format %G 1e-10", "1E-10"),
            ("format %10.3e 1.5", " 1.500e+00"),
            ("format %x -1", "ffffffff"),
            ("format %*d 4 7", "   7"),
            ("format %.2f 2", "2.00"),
            ("format %g 100000", "100000"),
            ("format %g 1000000", "1e+06"),
            ("format %g 3.0", "3"),
        ] {
            assert_eq!(run(script), tcl, "{script}");
        }
    }

    #[test]
    fn bad_formats_are_errors() {
        for (script, part) in [
            ("format %d abc", "expected integer"),
            ("format %d 2.5", "expected integer"),
            ("format %d", "not enough arguments"),
            ("format %q 1", "bad field specifier"),
            ("format %f x", "expected floating-point"),
        ] {
            let result = run(script);
            assert!(result.starts_with("ERROR") && result.contains(part), "{script}: {result}");
        }
    }
}
