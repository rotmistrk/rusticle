//! A word alone on a line: a plain name must be a command (as in Tcl); a value
//! (`$x`, `[cmd]`, `{a b}`, `"text"`) is the script's result, which pipes use.

use rusticle::interpreter::Interpreter;
use rusticle::value::TclValue;

fn eval(script: &str) -> Result<String, String> {
    let mut interp = Interpreter::new();
    interp
        .eval(script)
        .map(|v| v.as_str().into_owned())
        .map_err(|e| e.message)
}

#[test]
fn an_unknown_name_alone_is_an_error() {
    assert_eq!(
        eval("nosuch"),
        Err("invalid command name \"nosuch\"".to_string())
    );
    assert_eq!(
        eval("set a 1\nnosuch\nset b 2"),
        Err("invalid command name \"nosuch\"".to_string())
    );
}

#[test]
fn the_error_has_the_line_of_the_name() {
    let mut interp = Interpreter::new();
    let error = interp
        .eval_source("set a 1\n\nnosuch\n", "x.tcl")
        .expect_err("must fail");
    assert!(error.to_string().starts_with("x.tcl:3: "), "{error}");
}

#[test]
fn known_commands_and_procs_alone_still_run() {
    assert_eq!(
        eval("proc hi {} { return hello }\nhi"),
        Ok("hello".to_string())
    );
    let mut interp = Interpreter::new();
    interp.register_fn("ping", |_, _| Ok(TclValue::Str("pong".to_string())));
    assert_eq!(
        interp.eval("ping").map(|v| v.as_str().into_owned()).ok(),
        Some("pong".to_string())
    );
}

#[test]
fn values_alone_are_the_result_and_pipes_still_work() {
    assert_eq!(eval("set x {a b c}\n$x"), Ok("a b c".to_string()));
    assert_eq!(eval("[list 1 2]"), Ok("1 2".to_string()));
    assert_eq!(eval("{a b}"), Ok("a b".to_string()));
    assert_eq!(eval("set x {a b c}\n$x | llength"), Ok("3".to_string()));
    assert_eq!(eval("{a b} | llength"), Ok("2".to_string()));
}
