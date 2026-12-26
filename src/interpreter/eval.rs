//! Script evaluation: parse, substitute, and dispatch commands.

use std::rc::Rc;

use crate::error::{ErrorCode, Location, TclError};
use crate::parser::Parser;
use crate::parser::Word;
use crate::value::TclValue;

use super::eval_literals::{eval_dict_literal, eval_list_literal};
use super::{Interpreter, LineFrame, Proc};

pub use super::subst::substitute;

/// Evaluate a script string in the interpreter.
pub fn eval_script(interp: &mut Interpreter, script: &str) -> Result<TclValue, TclError> {
    if interp.limits.nesting >= super::MAX_NESTING {
        return Err(TclError::new("too many nested evaluations (infinite loop?)"));
    }
    interp.limits.nesting += 1;
    let result = eval_nested(interp, script);
    interp.limits.nesting -= 1;
    result
}

fn eval_nested(interp: &mut Interpreter, script: &str) -> Result<TclValue, TclError> {
    interp.count_step()?;
    let base = script_base(interp, script);
    let parsed = Rc::new(Parser::parse(script).map_err(|e| relocate(interp, e, base))?);
    let mut result = TclValue::Str(String::new());
    for (index, cmd) in parsed.commands.iter().enumerate() {
        if cmd.words.is_empty() {
            continue;
        }
        interp.line_frames.push(LineFrame {
            script: Rc::clone(&parsed),
            index,
            base,
        });
        let outcome = run_command(interp, &cmd.words, &result);
        interp.line_frames.pop();
        match outcome {
            Ok(value) => result = value,
            Err(e) => return Err(locate(interp, e, base.map(|b| b + cmd.line - 1))),
        }
    }
    Ok(result)
}

/// Resolve and dispatch one command; `previous` is the result of the command before it.
fn run_command(interp: &mut Interpreter, words: &[Word], previous: &TclValue) -> Result<TclValue, TclError> {
    interp.count_step()?;
    let args = resolve_words(interp, words)?;
    if args.is_empty() {
        return Ok(previous.clone());
    }
    // Handle null coalescing: `value ?? default`
    if args.len() == 3 && args[1].as_str() == "??" {
        let val = &args[0];
        return Ok(if val.is_empty() { args[2].clone() } else { val.clone() });
    }
    if let [word] = words {
        if names_a_command(word) && !is_callable(interp, &args[0].as_str()) {
            return Err(TclError::new(format!("invalid command name \"{}\"", args[0].as_str())));
        }
    }
    dispatch(interp, &args)
}

/// True for a word written as a plain name (`nosuch`): alone on a line it can only mean a command. A value (`$x`,
/// `[cmd]`, `{a b}`, `"text"`) alone is the script's result instead (the first stage of a pipe: `$x | cmd`).
fn names_a_command(word: &Word) -> bool {
    match word {
        Word::Literal(_) => true,
        Word::Bare(text) => !text.contains(['$', '[', '\\']),
        _ => false,
    }
}

/// True when `name` is a proc or a registered command.
fn is_callable(interp: &Interpreter, name: &str) -> bool {
    interp.procs.contains_key(name) || interp.commands.contains_key(name)
}

/// The absolute line on which `script` starts: line 1 for a top-level script, the line of the braced word for a
/// body of the command being dispatched (an `if` body, for example), unknown otherwise (a proc body, `[...]`).
fn script_base(interp: &Interpreter, script: &str) -> Option<usize> {
    let Some(frame) = interp.line_frames.last() else {
        return Some(1);
    };
    let base = frame.base?;
    let cmd = frame.script.commands.get(frame.index)?;
    cmd.words
        .iter()
        .zip(&cmd.word_lines)
        .find(|(word, _)| matches!(word, Word::Braced(text) if text == script))
        .map(|(_, line)| base + line - 1)
}

/// Gives an error without a location the line of the failing command (`line`, if known) and the source name.
fn locate(interp: &Interpreter, error: TclError, line: Option<usize>) -> TclError {
    match line {
        Some(line) if error.location.is_none() && error.code == ErrorCode::Error => error.at(Location {
            source: interp.source.clone().unwrap_or_default(),
            line,
            col: 0,
        }),
        _ => error,
    }
}

/// Turns a parse error's line (relative to the parsed script) into an absolute one, or drops it if the script's
/// position is unknown (the command that evaluates the script then reports its own line).
fn relocate(interp: &Interpreter, mut error: TclError, base: Option<usize>) -> TclError {
    let relative = error.location.take().map(|l| l.line);
    match (relative, base) {
        (Some(line), Some(base)) => locate(interp, error, Some(base + line - 1)),
        _ => error,
    }
}

/// Evaluate a script, catching top-level `return` and extracting the value.
/// Used by command substitution `[...]` and the public `eval()` API.
pub fn eval_script_catching_return(
    interp: &mut Interpreter,
    script: &str,
) -> Result<TclValue, TclError> {
    match eval_script(interp, script) {
        Ok(v) => Ok(v),
        Err(e) if matches!(e.code, ErrorCode::Return(_)) => {
            if let ErrorCode::Return(v) = e.code {
                Ok(v)
            } else {
                Ok(TclValue::Str(String::new()))
            }
        }
        Err(e) => Err(e),
    }
}

/// Resolve all words in a command to TclValues.
fn resolve_words(interp: &mut Interpreter, words: &[Word]) -> Result<Vec<TclValue>, TclError> {
    let mut result = Vec::with_capacity(words.len());
    for word in words {
        result.push(resolve_word(interp, word)?);
    }
    Ok(result)
}

/// Resolve a single word to a TclValue.
fn resolve_word(interp: &mut Interpreter, word: &Word) -> Result<TclValue, TclError> {
    match word {
        Word::Literal(s) => Ok(TclValue::Str(s.clone())),
        Word::Braced(s) => Ok(TclValue::Str(s.clone())),
        Word::Quoted(s) => substitute(interp, s),
        Word::Bare(s) => substitute(interp, s),
        Word::DictLiteral(s) => eval_dict_literal(interp, s),
        Word::ListLiteral(s) => eval_list_literal(interp, s),
        Word::Heredoc(s) => substitute(interp, s),
        Word::HeredocRaw(s) => Ok(TclValue::Str(s.clone())),
    }
}

/// Dispatch a resolved command.
pub fn dispatch(interp: &mut Interpreter, args: &[TclValue]) -> Result<TclValue, TclError> {
    let name = args[0].as_str().to_string();
    let cmd_args = &args[1..];

    // Check for proc first
    if let Some(proc_def) = interp.procs.get(&name).cloned() {
        return call_proc(interp, &proc_def, cmd_args);
    }

    // Check registered commands — clone the Rc so the command stays in the map
    // during execution (allows recursive/nested calls to the same command)
    if let Some(cmd) = interp.commands.get(&name).cloned() {
        return cmd.call(interp, cmd_args);
    }

    // If it's a single word (no arguments) and not a known command,
    // return it as a value. This supports pipe chains like `$x(0) | cmd`.
    if cmd_args.is_empty() {
        return Ok(args[0].clone());
    }

    Err(TclError::new(format!("invalid command name \"{name}\"")))
}

/// Call a procedure.
fn call_proc(
    interp: &mut Interpreter,
    proc_def: &Proc,
    args: &[TclValue],
) -> Result<TclValue, TclError> {
    // Check arity
    let min_args = proc_def
        .params
        .iter()
        .filter(|p| p.default.is_none())
        .count();
    let max_args = proc_def.params.len();
    if args.len() < min_args || args.len() > max_args {
        return Err(TclError::new(format!(
            "wrong # args: expected {min_args}..{max_args}, got {}",
            args.len()
        )));
    }
    interp.push_scope_linked(proc_def.defining_scope);
    // Bind parameters
    for (i, param) in proc_def.params.iter().enumerate() {
        let val = if i < args.len() {
            args[i].clone()
        } else if let Some(default) = &param.default {
            default.clone()
        } else {
            TclValue::Str(String::new())
        };
        interp.set_var(&param.name, val)?;
    }
    let result = eval_script(interp, &proc_def.body);
    interp.pop_scope();
    match result {
        Ok(v) => Ok(v),
        Err(e) if matches!(e.code, ErrorCode::Return(_)) => {
            if let ErrorCode::Return(v) = e.code {
                Ok(v)
            } else {
                Ok(TclValue::Str(String::new()))
            }
        }
        Err(e) => Err(e),
    }
}
