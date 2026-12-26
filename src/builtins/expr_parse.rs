//! `expr` syntax tree, built by precedence climbing with Tcl's operator precedence (highest first):
//! unary `- + ~ !`, `**` (right to left), `* / %`, `+ -`, `<< >>`, `< > <= >=`, `== !=`, `eq ne`, `in ni`, `&`,
//! `^`, `|`, `&&`, `||`, `?:` (right to left).

use super::expr_lex::Token;
use super::expr_num::Number;
use crate::error::TclError;

/// Deepest nesting of sub-expressions accepted (keeps the recursion bounded).
const MAX_DEPTH: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Node {
    Number(Number),
    Quoted(String),
    Braced(String),
    Var(String),
    Script(String),
    /// A boolean literal word (`true`, `no`, ...), kept as written.
    Boolean(String),
    Unary(&'static str, Box<Node>),
    Binary(&'static str, Box<Node>, Box<Node>),
    Ternary(Box<Node>, Box<Node>, Box<Node>),
    Call(String, Vec<Node>),
}

fn precedence(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "in" | "ni" => 6,
        "eq" | "ne" => 7,
        "==" | "!=" => 8,
        "<" | ">" | "<=" | ">=" => 9,
        "<<" | ">>" => 10,
        "+" | "-" => 11,
        "*" | "/" | "%" => 12,
        "**" => 13,
        _ => return None,
    })
}

const BOOLEAN_WORDS: [&str; 6] = ["true", "false", "yes", "no", "on", "off"];

pub(super) fn parse(tokens: Vec<Token>) -> Result<Node, TclError> {
    let mut parser = ExprParser { tokens, pos: 0, depth: 0 };
    if parser.tokens.is_empty() {
        return Err(TclError::new("empty expression"));
    }
    let node = parser.ternary()?;
    match parser.peek() {
        None => Ok(node),
        Some(Token::RParen) => Err(TclError::new("unbalanced close paren")),
        Some(_) => Err(TclError::new("missing operator")),
    }
}

struct ExprParser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl ExprParser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        token
    }

    fn enter(&mut self) -> Result<(), TclError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(TclError::new("expression nested too deeply"));
        }
        Ok(())
    }

    fn ternary(&mut self) -> Result<Node, TclError> {
        self.enter()?;
        let condition = self.binary(1)?;
        let node = if self.peek() == Some(&Token::Op("?")) {
            self.pos += 1;
            let then = self.ternary()?;
            if self.next() != Some(Token::Op(":")) {
                return Err(TclError::new("missing \":\" in ternary conditional"));
            }
            let otherwise = self.ternary()?;
            Node::Ternary(Box::new(condition), Box::new(then), Box::new(otherwise))
        } else {
            condition
        };
        self.depth -= 1;
        Ok(node)
    }

    fn binary(&mut self, min: u8) -> Result<Node, TclError> {
        let mut left = self.unary()?;
        while let Some(Token::Op(op)) = self.peek() {
            let op: &'static str = op;
            let Some(prec) = precedence(op).filter(|p| *p >= min) else {
                break;
            };
            self.pos += 1;
            // `**` groups from the right: 2**3**2 is 2**(3**2).
            let next_min = if op == "**" { prec } else { prec + 1 };
            let right = self.binary(next_min)?;
            left = Node::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Node, TclError> {
        if let Some(Token::Op(op @ ("-" | "+" | "!" | "~"))) = self.peek() {
            let op: &'static str = op;
            self.pos += 1;
            self.enter()?;
            let operand = self.unary()?;
            self.depth -= 1;
            return Ok(Node::Unary(op, Box::new(operand)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Node, TclError> {
        match self.next() {
            None => Err(TclError::new("missing operand")),
            Some(Token::Number(n)) => Ok(Node::Number(n)),
            Some(Token::Quoted(s)) => Ok(Node::Quoted(s)),
            Some(Token::Braced(s)) => Ok(Node::Braced(s)),
            Some(Token::Var(s)) => Ok(Node::Var(s)),
            Some(Token::Script(s)) => Ok(Node::Script(s)),
            Some(Token::LParen) => self.parenthesized(),
            Some(Token::Word(word)) => self.word(word),
            Some(Token::Op(op)) => Err(TclError::new(format!("missing operand before \"{op}\""))),
            Some(Token::RParen) | Some(Token::Comma) => Err(TclError::new("missing operand")),
        }
    }

    fn parenthesized(&mut self) -> Result<Node, TclError> {
        let inner = self.ternary()?;
        if self.next() != Some(Token::RParen) {
            return Err(TclError::new("unbalanced open paren"));
        }
        Ok(inner)
    }

    fn word(&mut self, word: String) -> Result<Node, TclError> {
        if self.peek() == Some(&Token::LParen) {
            self.pos += 1;
            return self.call(word);
        }
        match word.as_str() {
            "Inf" | "inf" => Ok(Node::Number(Number::Float(f64::INFINITY))),
            "NaN" | "nan" => Ok(Node::Number(Number::Float(f64::NAN))),
            w if BOOLEAN_WORDS.contains(&w.to_ascii_lowercase().as_str()) => Ok(Node::Boolean(word)),
            _ => Err(TclError::new(format!(
                "invalid bareword \"{word}\" in expression; should be \"${word}\" or \"{{{word}}}\" or \"{word}(...)\""
            ))),
        }
    }

    fn call(&mut self, name: String) -> Result<Node, TclError> {
        let mut args = Vec::new();
        if self.peek() == Some(&Token::RParen) {
            self.pos += 1;
            return Ok(Node::Call(name, args));
        }
        loop {
            args.push(self.ternary()?);
            match self.next() {
                Some(Token::Comma) => continue,
                Some(Token::RParen) => return Ok(Node::Call(name, args)),
                _ => return Err(TclError::new(format!("missing close paren after arguments of \"{name}\""))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::expr_lex::tokenize;
    use super::*;

    fn tree(text: &str) -> Result<Node, TclError> {
        parse(tokenize(text)?)
    }

    fn num(n: i64) -> Box<Node> {
        Box::new(Node::Number(Number::Int(n)))
    }

    #[test]
    fn precedence_and_grouping() {
        assert_eq!(
            tree("1 + 2 * 3").expect("tree"),
            Node::Binary("+", num(1), Box::new(Node::Binary("*", num(2), num(3))))
        );
        assert_eq!(
            tree("2 ** 3 ** 2").expect("tree"),
            Node::Binary("**", num(2), Box::new(Node::Binary("**", num(3), num(2))))
        );
        assert_eq!(
            tree("-2 ** 2").expect("tree"),
            Node::Binary("**", Box::new(Node::Unary("-", num(2))), num(2))
        );
        assert_eq!(
            tree("1 ? 2 : 0 ? 4 : 5").expect("tree"),
            Node::Ternary(num(1), num(2), Box::new(Node::Ternary(num(0), num(4), num(5))))
        );
    }

    #[test]
    fn malformed_expressions_are_explained() {
        for (text, part) in [
            ("1 2", "missing operator"),
            ("(1", "unbalanced open paren"),
            ("1)", "unbalanced close paren"),
            ("1 +", "missing operand"),
            ("foo", "invalid bareword"),
            ("1 ? 2", "missing \":\""),
            ("max(1,", "missing operand"),
            ("", "empty expression"),
        ] {
            let message = tree(text).expect_err("must fail").message;
            assert!(message.contains(part), "{text}: {message}");
        }
        let deep = format!("{}1{}", "(".repeat(500), ")".repeat(500));
        assert!(tree(&deep).is_err());
    }
}
