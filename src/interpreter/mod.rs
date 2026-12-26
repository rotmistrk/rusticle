//! The rusticle interpreter: eval, scope chain, command dispatch.

pub(crate) mod eval;
pub(crate) mod eval_literals;
mod scope;
pub(crate) mod subst;
pub(crate) mod subst_access;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use crate::error::TclError;
use crate::value::TclValue;

/// Trait for commands that can be registered with the interpreter.
pub trait TclCommand: Send {
    /// Execute this command with the given arguments.
    fn call(&self, interp: &mut Interpreter, args: &[TclValue]) -> Result<TclValue, TclError>;
}

/// Wrapper to allow closures as commands.
struct FnCommand<F>(F);

impl<F> TclCommand for FnCommand<F>
where
    F: Fn(&mut Interpreter, &[TclValue]) -> Result<TclValue, TclError> + Send,
{
    fn call(&self, interp: &mut Interpreter, args: &[TclValue]) -> Result<TclValue, TclError> {
        (self.0)(interp, args)
    }
}

/// A procedure defined with `proc`.
#[derive(Clone, Debug)]
pub struct Proc {
    /// Parameter names.
    pub params: Vec<ProcParam>,
    /// The body script.
    pub body: String,
    /// The scope index where this proc was defined (for lexical scoping).
    pub defining_scope: usize,
}

/// A procedure parameter.
#[derive(Clone, Debug)]
pub struct ProcParam {
    /// Parameter name.
    pub name: String,
    /// Default value, if any.
    pub default: Option<TclValue>,
}

/// The command being dispatched, so that a nested script that is one of its braced words (an `if` or `while` body,
/// for example) knows on which line it starts. Errors then report the line of the innermost failing command.
#[derive(Clone)]
pub(crate) struct LineFrame {
    /// The parsed script the command belongs to.
    pub(crate) script: Rc<crate::parser::ParsedScript>,
    /// Index of the command in `script`.
    pub(crate) index: usize,
    /// Absolute line of the script's first line, if known.
    pub(crate) base: Option<usize>,
}

/// Resource limits for untrusted scripts (configuration files, for example).
#[derive(Clone, Debug, Default)]
pub(crate) struct Limits {
    /// Most commands (and script evaluations) allowed, counted from `set_command_limit`.
    pub(crate) commands: Option<u64>,
    pub(crate) used: u64,
    /// Time after which evaluation fails.
    pub(crate) deadline: Option<Instant>,
    /// Scripts being evaluated inside each other (procs calling procs, nested bodies).
    pub(crate) nesting: usize,
}

/// Deepest nesting of script evaluations (as Tcl's default `interp recursionlimit`).
pub(crate) const MAX_NESTING: usize = 1000;

/// The interpreter.
pub struct Interpreter {
    /// The scope chain (stack of scopes).
    pub(crate) scopes: Vec<scope::Scope>,
    /// Registered commands.
    pub(crate) commands: HashMap<String, Rc<dyn TclCommand>>,
    /// Defined procedures.
    pub(crate) procs: HashMap<String, Proc>,
    /// Output captured by `puts`.
    pub(crate) output: Vec<String>,
    /// Named contexts.
    pub(crate) contexts: HashMap<String, crate::context::Context>,
    /// Currently executing context (for `declare`).
    pub(crate) current_context: Option<String>,
    /// Loaded command manifests.
    pub(crate) manifests: Vec<crate::manifest::Manifest>,
    /// Name of the script being evaluated by `eval_source`, for error locations.
    pub(crate) source: Option<String>,
    /// The commands being dispatched, innermost last.
    pub(crate) line_frames: Vec<LineFrame>,
    pub(crate) limits: Limits,
}

impl Interpreter {
    /// Create a new interpreter with built-in commands.
    pub fn new() -> Self {
        let mut interp = Self {
            scopes: vec![scope::Scope::new()],
            commands: HashMap::new(),
            procs: HashMap::new(),
            output: Vec::new(),
            contexts: HashMap::new(),
            current_context: None,
            manifests: Vec::new(),
            source: None,
            line_frames: Vec::new(),
            limits: Limits::default(),
        };
        crate::builtins::register_all(&mut interp);
        crate::context::register(&mut interp);
        crate::manifest::register(&mut interp);
        interp
    }

    /// Evaluate a script string.
    pub fn eval(&mut self, script: &str) -> Result<TclValue, TclError> {
        eval::eval_script_catching_return(self, script)
    }

    /// Evaluate a script with a source name for error reporting: errors carry the source name and the line (in
    /// `script`) of the innermost command that failed, where it is known.
    pub fn eval_source(&mut self, script: &str, source: &str) -> Result<TclValue, TclError> {
        let saved_source = self.source.replace(source.to_string());
        let saved_frames = std::mem::take(&mut self.line_frames);
        let result = self.eval(script);
        self.line_frames = saved_frames;
        self.source = saved_source;
        result
    }

    /// Evaluate a body (of `if`, `while`, ...) without catching `return`, `break` or `continue`.
    pub(crate) fn eval_body(&mut self, script: &str) -> Result<TclValue, TclError> {
        eval::eval_script(self, script)
    }

    /// Limit the number of commands that may still run (`None`: no limit). Once the limit is passed, every
    /// further command fails with "command limit exceeded", so the error cannot be caught and ignored.
    pub fn set_command_limit(&mut self, limit: Option<u64>) {
        self.limits.commands = limit;
        self.limits.used = 0;
    }

    /// Fail every command after `deadline` (`None`: no deadline) with "time limit exceeded".
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.limits.deadline = deadline;
    }

    /// Count one command against the limits.
    pub(crate) fn count_step(&mut self) -> Result<(), TclError> {
        self.limits.used = self.limits.used.saturating_add(1);
        if self.limits.commands.is_some_and(|max| self.limits.used > max) {
            return Err(TclError::new("command limit exceeded"));
        }
        if self.limits.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(TclError::new("time limit exceeded"));
        }
        Ok(())
    }

    /// Remove a command (for example to restrict an interpreter); returns whether it existed.
    pub fn remove_command(&mut self, name: &str) -> bool {
        self.commands.remove(name).is_some()
    }

    /// Set a variable in the current scope.
    /// Context-qualified names (ctx::var) are always written to global scope
    /// and validated against the context's type declarations.
    pub fn set_var(&mut self, name: &str, value: TclValue) -> Result<(), TclError> {
        if name.contains("::") {
            let ctx_name = name.split("::").next().unwrap_or("");
            if !self.contexts.contains_key(ctx_name) {
                return Err(TclError::new(format!(
                    "can't set \"{name}\": no such context \"{ctx_name}\""
                )));
            }
            crate::context::check_context_assignment(self, name, &value)?;
            // Always write to global scope where context vars live
            self.scopes[0].vars.insert(name.to_string(), value);
        } else {
            scope::set_var(&mut self.scopes, name, value);
        }
        Ok(())
    }

    /// Get a variable, walking up the scope chain.
    pub fn get_var(&self, name: &str) -> Option<&TclValue> {
        scope::get_var(&self.scopes, name)
    }

    /// Remove a variable from the current scope.
    pub fn unset_var(&mut self, name: &str) -> bool {
        scope::unset_var(&mut self.scopes, name)
    }

    /// Register an external command.
    pub fn register_command(&mut self, name: &str, cmd: Box<dyn TclCommand>) {
        self.commands.insert(name.to_string(), Rc::from(cmd));
    }

    /// Check if a command is registered.
    pub fn has_command(&self, name: &str) -> bool {
        self.commands.contains_key(name)
    }

    /// Get all registered command names.
    pub fn command_names(&self) -> Vec<String> {
        self.commands.keys().cloned().collect()
    }

    /// Get all user-defined proc names.
    pub fn proc_names(&self) -> Vec<String> {
        self.procs.keys().cloned().collect()
    }

    /// Remove a user-defined proc by name.
    pub fn remove_proc(&mut self, name: &str) {
        self.procs.remove(name);
    }

    /// Register a command from a closure.
    pub fn register_fn<F>(&mut self, name: &str, f: F)
    where
        F: Fn(&mut Interpreter, &[TclValue]) -> Result<TclValue, TclError> + Send + 'static,
    {
        self.commands
            .insert(name.to_string(), Rc::new(FnCommand(f)));
    }

    /// Push a new scope onto the scope chain.
    pub fn push_scope(&mut self) {
        self.scopes.push(scope::Scope::new());
    }

    /// Push a new scope linked to a specific parent (for lexical scoping).
    pub(crate) fn push_scope_linked(&mut self, parent: usize) {
        self.scopes.push(scope::Scope::with_parent(parent));
    }

    /// Pop the current scope.
    pub(crate) fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    /// Get captured output (from `puts`).
    pub fn get_output(&self) -> &[String] {
        &self.output
    }

    /// Clear captured output.
    pub fn clear_output(&mut self) {
        self.output.clear();
    }

    /// Define a procedure.
    pub fn define_proc(&mut self, name: String, proc_def: Proc) {
        self.procs.insert(name, proc_def);
    }

    /// Set a variable in the parent scope (for `outer`).
    pub fn set_var_in_parent(
        &mut self,
        name: &str,
        value: TclValue,
        levels: usize,
    ) -> Result<(), TclError> {
        scope::set_var_in_parent(&mut self.scopes, name, value, levels)
    }
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}
