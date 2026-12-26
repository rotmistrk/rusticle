//! Tokens of `expr` (Tcl syntax). Operands that need the interpreter (`$var`, `[script]`, `"..."`) are kept as
//! text and evaluated only when the evaluator reaches them, so `&&`, `||` and `?:` can skip them.

use super::expr_num::{scan_number, Number};
use crate::error::TclError;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token {
    Number(Number),
    /// `"..."` content, substituted when evaluated.
    Quoted(String),
    /// `{...}` content, a literal string.
    Braced(String),
    /// `$name`, `${name}` (with accessors), substituted when evaluated.
    Var(String),
    /// `[...]` content, evaluated when needed.
    Script(String),
    /// A function name or a boolean literal.
    Word(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

/// Longer operators first, so that `**` is not read as `*`.
const OPERATORS: [&str; 23] = [
    "**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "!",
    "~", "?", ":",
];
const WORD_OPERATORS: [&str; 4] = ["eq", "ne", "in", "ni"];

pub(super) fn tokenize(input: &str) -> Result<Vec<Token>, TclError> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let (token, next) = next_token(&chars, i)?;
        tokens.push(token);
        i = next;
    }
    Ok(tokens)
}

fn next_token(chars: &[char], i: usize) -> Result<(Token, usize), TclError> {
    let c = chars[i];
    match c {
        '(' => Ok((Token::LParen, i + 1)),
        ')' => Ok((Token::RParen, i + 1)),
        ',' => Ok((Token::Comma, i + 1)),
        '"' => read_quoted(chars, i),
        '{' => read_balanced(chars, i, '{', '}').map(|(s, n)| (Token::Braced(s), n)),
        '[' => read_balanced(chars, i, '[', ']').map(|(s, n)| (Token::Script(s), n)),
        '$' => Ok(read_var(chars, i)),
        _ if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) => {
            scan_number(chars, i).map(|(n, next)| (Token::Number(n), next))
        }
        _ if c.is_alphabetic() || c == '_' => Ok(read_word(chars, i)),
        _ => read_operator(chars, i),
    }
}

fn read_operator(chars: &[char], i: usize) -> Result<(Token, usize), TclError> {
    for op in OPERATORS {
        let len = op.len();
        let matches = op.chars().enumerate().all(|(k, oc)| chars.get(i + k) == Some(&oc));
        if matches {
            return Ok((Token::Op(op), i + len));
        }
    }
    Err(TclError::new(format!("invalid character \"{}\" in expression", chars[i])))
}

fn read_word(chars: &[char], start: usize) -> (Token, usize) {
    let mut i = start;
    while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    let word: String = chars[start..i].iter().collect();
    match WORD_OPERATORS.iter().find(|op| **op == word) {
        Some(op) => (Token::Op(op), i),
        None => (Token::Word(word), i),
    }
}

fn read_quoted(chars: &[char], start: usize) -> Result<(Token, usize), TclError> {
    let mut i = start + 1;
    while i < chars.len() && chars[i] != '"' {
        i += if chars[i] == '\\' { 2 } else { 1 };
    }
    if i >= chars.len() {
        return Err(TclError::new("missing \""));
    }
    Ok((Token::Quoted(chars[start + 1..i].iter().collect()), i + 1))
}

/// Content of `open ... close` with nesting (backslash escapes skipped).
fn read_balanced(chars: &[char], start: usize, open: char, close: char) -> Result<(String, usize), TclError> {
    let mut depth = 0;
    let mut i = start;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            i += 2;
            continue;
        }
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Ok((chars[start + 1..i].iter().collect(), i + 1));
            }
        }
        i += 1;
    }
    Err(TclError::new(format!("missing close-{}", if close == '}' { "brace" } else { "bracket" })))
}

/// `$name`, `$ns::name`, `${any text}`, with rusticle accessors `.prop` and `(index)`.
fn read_var(chars: &[char], start: usize) -> (Token, usize) {
    let mut i = start + 1;
    if chars.get(i) == Some(&'{') {
        while i < chars.len() && chars[i] != '}' {
            i += 1;
        }
        let end = (i + 1).min(chars.len());
        return (Token::Var(chars[start..end].iter().collect()), end);
    }
    i = read_name(chars, i);
    loop {
        match chars.get(i) {
            Some('.') if chars.get(i + 1).is_some_and(|c| c.is_alphabetic() || *c == '_') => {
                i = read_name(chars, i + 1);
            }
            Some('(') => match read_balanced(chars, i, '(', ')') {
                Ok((_, next)) => i = next,
                Err(_) => break,
            },
            _ => break,
        }
    }
    (Token::Var(chars[start..i].iter().collect()), i)
}

/// A variable name: letters, digits, `_` and `::` separators (a single `:` ends it, as in `$a?$b:$c`).
fn read_name(chars: &[char], mut i: usize) -> usize {
    loop {
        match chars.get(i) {
            Some(c) if c.is_alphanumeric() || *c == '_' => i += 1,
            Some(':') if chars.get(i + 1) == Some(&':') => i += 2,
            _ => return i,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operators_operands_and_words() {
        let tokens = tokenize("2**-$x(1) >= [f {a}] eq \"s\" ? max(1,.5) : {b}").expect("tokens");
        assert_eq!(
            tokens,
            vec![
                Token::Number(Number::Int(2)),
                Token::Op("**"),
                Token::Op("-"),
                Token::Var("$x(1)".into()),
                Token::Op(">="),
                Token::Script("f {a}".into()),
                Token::Op("eq"),
                Token::Quoted("s".into()),
                Token::Op("?"),
                Token::Word("max".into()),
                Token::LParen,
                Token::Number(Number::Int(1)),
                Token::Comma,
                Token::Number(Number::Float(0.5)),
                Token::RParen,
                Token::Op(":"),
                Token::Braced("b".into()),
            ]
        );
    }

    #[test]
    fn a_single_colon_ends_a_variable_name() {
        let tokens = tokenize("$a?$b:$c").expect("tokens");
        assert_eq!(tokens[2], Token::Var("$b".into()));
        assert_eq!(tokenize("$ns::v").expect("tokens"), vec![Token::Var("$ns::v".into())]);
    }

    #[test]
    fn unknown_characters_are_errors() {
        assert!(tokenize("1 @ 2").is_err());
        assert!(tokenize("\"open").is_err());
        assert!(tokenize("{open").is_err());
    }
}
