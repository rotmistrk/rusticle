//! `expr` evaluation: tokens, syntax tree, then evaluation with the interpreter for `$var`, `[script]` and
//! `"..."` operands. `&&`, `||` and `?:` evaluate only the operands they need, as in Tcl.

use super::expr_funcs;
use super::expr_lex::tokenize;
use super::expr_ops::{binary, truth, unary};
use super::expr_parse::{parse, Node};
use crate::error::TclError;
use crate::interpreter::eval::{eval_script_catching_return, substitute};
use crate::interpreter::Interpreter;
use crate::value::TclValue;

/// Evaluate an expression string.
pub fn eval_expression(interp: &mut Interpreter, input: &str) -> Result<TclValue, TclError> {
    let tree = parse(tokenize(input)?).map_err(|e| in_expression(e, input))?;
    evaluate(interp, &tree)
}

fn in_expression(error: TclError, input: &str) -> TclError {
    TclError::new(format!("{} in expression \"{}\"", error.message, input.trim()))
}

fn evaluate(interp: &mut Interpreter, node: &Node) -> Result<TclValue, TclError> {
    match node {
        Node::Number(n) => Ok(n.value()),
        Node::Boolean(word) | Node::Braced(word) => Ok(TclValue::Str(word.clone())),
        Node::Quoted(text) | Node::Var(text) => substitute(interp, text),
        Node::Script(script) => eval_script_catching_return(interp, script),
        Node::Unary(op, operand) => unary(op, &evaluate(interp, operand)?),
        Node::Binary(op, left, right) => evaluate_binary(interp, op, left, right),
        Node::Ternary(condition, then, otherwise) => {
            if truth(&evaluate(interp, condition)?)? {
                evaluate(interp, then)
            } else {
                evaluate(interp, otherwise)
            }
        }
        Node::Call(name, args) => {
            let values = args
                .iter()
                .map(|arg| evaluate(interp, arg))
                .collect::<Result<Vec<_>, _>>()?;
            expr_funcs::call(name, &values)
        }
    }
}

fn evaluate_binary(interp: &mut Interpreter, op: &str, left: &Node, right: &Node) -> Result<TclValue, TclError> {
    let left = evaluate(interp, left)?;
    match op {
        "&&" => Ok(TclValue::Bool(truth(&left)? && truth(&evaluate(interp, right)?)?)),
        "||" => Ok(TclValue::Bool(truth(&left)? || truth(&evaluate(interp, right)?)?)),
        _ => binary(op, &left, &evaluate(interp, right)?),
    }
}

#[cfg(test)]
mod tests {
    use crate::interpreter::Interpreter;

    fn expr(script: &str) -> String {
        let mut interp = Interpreter::new();
        match interp.eval(script) {
            Ok(v) => v.as_str().to_string(),
            Err(e) => format!("ERROR {}", e.message),
        }
    }

    /// Results checked against tclsh 8.6.
    #[test]
    fn results_match_tcl() {
        for (script, tcl) in [
            ("expr {1e3}", "1000.0"),
            ("expr {0.01 * 2}", "0.02"),
            ("expr {1/3}", "0"),
            ("expr {-7/2}", "-4"),
            ("expr {2**10}", "1024"),
            ("expr {-2**2}", "4"),
            ("expr {(-2)**3}", "-8"),
            ("expr {2**0.5}", "1.4142135623730951"),
            ("expr {int(2.7)}", "2"),
            ("expr {round(2.5)}", "3"),
            ("expr {double(3)}", "3.0"),
            ("expr {max(1,2.5)}", "2.5"),
            ("expr {\"a\" eq \"a\"}", "1"),
            ("expr {3 > 2 ? \"big\" : \"small\"}", "big"),
            ("expr {0 ? 2 : 1 ? 4 : 5}", "4"),
            ("expr {0.1 + 0.2}", "0.30000000000000004"),
            ("expr {10 / 4.0}", "2.5"),
            ("expr {5 & 3 | 8 ^ 1}", "9"),
            ("expr {~5}", "-6"),
            ("expr {1 << 4}", "16"),
            ("expr {true && yes}", "1"),
            ("expr {!false}", "1"),
            ("expr {0x1F + 0b1}", "32"),
            ("expr {- -3}", "3"),
            ("expr {-(1+2)}", "-3"),
            ("expr 1 + 2", "3"),
            ("expr {\"  5 \" + 1}", "6"),
            ("expr {1e16}", "10000000000000000.0"),
            ("expr {1e17}", "1e+17"),
            ("expr {1e-5}", "1e-5"),
            ("expr {1.0/0}", "Inf"),
            ("set x {a b}; expr {$x eq \"a b\"}", "1"),
            ("set l {x y}; expr {\"y\" in $l}", "1"),
            ("expr {[string length abc] * 2}", "6"),
        ] {
            assert_eq!(expr(script), tcl, "{script}");
        }
    }

    #[test]
    fn logical_operators_skip_unneeded_operands() {
        assert_eq!(expr("expr {[info exists nope] && $nope > 0}"), "0");
        assert_eq!(expr("expr {1 || $nope}"), "1");
        assert_eq!(expr("expr {1 ? 2 : $nope}"), "2");
    }

    #[test]
    fn errors_match_tcl() {
        for (script, part) in [
            ("expr {1 2}", "missing operator"),
            ("expr {(1}", "unbalanced open paren"),
            ("expr {foo}", "invalid bareword"),
            ("expr {nosuch(1)}", "unknown math function"),
            ("expr {1/0}", "divide by zero"),
            ("expr {\"a\" + 1}", "non-numeric string"),
            ("expr {sqrt(-1)}", "domain error"),
            ("expr {7.5 % 2}", "floating-point value"),
        ] {
            let result = expr(script);
            assert!(result.starts_with("ERROR") && result.contains(part), "{script}: {result}");
        }
    }
}
