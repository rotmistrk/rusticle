//! Error locations (source name and line of the failing command), resource limits, and `return`/`catch` codes.

use rusticle::interpreter::Interpreter;

fn error_of(script: &str) -> rusticle::error::TclError {
    let mut interp = Interpreter::new();
    interp.eval_source(script, "config.tcl").expect_err("script must fail")
}

#[test]
fn errors_carry_the_source_and_the_line_of_the_failing_command() {
    let error = error_of("set a 1\n\nset b [expr {1 +}]\n");
    let location = error.location.clone().expect("location");
    assert_eq!((location.source.as_str(), location.line), ("config.tcl", 3));
    assert!(error.to_string().starts_with("config.tcl:3: "), "{error}");
}

#[test]
fn errors_inside_literal_bodies_report_their_own_line() {
    let script = "set a 1\nif {$a} {\n    set b 2\n    error inner\n}\n";
    assert_eq!(error_of(script).location.expect("location").line, 4);
    let nested = "foreach x {1 2} {\n  if {$x == 2} {\n\n    nosuch $x\n  }\n}\n";
    assert_eq!(error_of(nested).location.expect("location").line, 4);
}

#[test]
fn errors_inside_procs_report_the_line_of_the_call() {
    let script = "proc p {} {\n  error inproc\n}\nset a 1\np\n";
    assert_eq!(error_of(script).location.expect("location").line, 5);
}

#[test]
fn parse_errors_report_the_line_of_the_unfinished_command() {
    let error = error_of("set a 1\nset b {unclosed\nset c 3\n");
    assert_eq!(error.location.expect("location").line, 2);
}

#[test]
fn plain_eval_errors_have_lines_but_no_source() {
    let mut interp = Interpreter::new();
    let error = interp.eval("set a 1\nnosuch 1").expect_err("fails");
    assert_eq!(error.to_string(), "line 2: invalid command name \"nosuch\"");
}

#[test]
fn the_command_limit_stops_endless_loops_and_cannot_be_caught() {
    let mut interp = Interpreter::new();
    interp.set_command_limit(Some(10_000));
    for script in ["while 1 {}", "while 1 {catch {set x 1}}"] {
        interp.set_command_limit(Some(10_000));
        let error = interp.eval(script).expect_err("must stop");
        assert!(error.message.contains("command limit exceeded"), "{script}: {error}");
    }
    interp.set_command_limit(None);
    assert!(interp.eval("set i 0; while {$i < 20000} {incr i}").is_ok());
}

#[test]
fn endless_recursion_is_an_error_not_a_crash() {
    // A thread with a small stack, so the test shows that the nesting limit comes before the stack's end.
    let outcome = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let mut interp = Interpreter::new();
            interp.eval("proc f {} {f}; f").map(|_| ()).map_err(|e| e.message)
        })
        .expect("thread")
        .join()
        .expect("no stack overflow");
    let message = outcome.expect_err("must fail");
    assert!(message.contains("too many nested evaluations"), "{message}");
}

#[test]
fn the_deadline_stops_long_scripts() {
    let mut interp = Interpreter::new();
    interp.set_deadline(Some(std::time::Instant::now()));
    let error = interp.eval("while 1 {}").expect_err("must stop");
    assert!(error.message.contains("time limit exceeded"), "{error}");
}

#[test]
fn commands_can_be_removed() {
    let mut interp = Interpreter::new();
    assert!(interp.remove_command("puts"));
    assert!(!interp.remove_command("puts"));
    assert!(interp.eval("puts hello").is_err());
}

#[test]
fn return_leaves_the_proc_from_inside_control_bodies() {
    let mut interp = Interpreter::new();
    let script = "proc p {} {\n if {1} { return 5 }\n return 6\n}\n\
                  proc q {} { foreach x {1 2 3} { if {$x == 2} { return $x } }; return none }\n\
                  proc r {} { while 1 { return w } }\n\
                  list [p] [q] [r]";
    assert_eq!(interp.eval(script).expect("procs").as_str(), "5 2 w");
}

#[test]
fn catch_reports_tcl_return_codes() {
    let mut interp = Interpreter::new();
    let script = "list [catch {set x 1}] [catch {error e}] [catch {return r} v] $v [catch {break}] [catch {continue}]";
    assert_eq!(interp.eval(script).expect("catch").as_str(), "0 1 2 r 3 4");
}
