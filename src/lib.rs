//! `subcheck` finds maximal-length substrings that parse according to a given parser.
//!
//! The crate provides:
//! - a small [`Parser`] trait for plugging in any syntax/validation logic,
//! - built-in parser adapters ([`FnParser`], [`PythonParser`], [`PythonCompileParser`], [`PythonCodeParser`], [`PythonWouldRunParser`], [`JavaScriptParser`], [`CommandParser`], [`TempFileCommandParser`], [`MarkdownParser`]),
//! - a finder that returns maximal parseable substrings ([`find_maximal_substrings`]).
//!
//! ## What "maximal" means
//!
//! A match is *maximal* when it is parseable and is not properly contained inside any
//! larger parseable substring. This means the finder may return overlapping matches when
//! two different parseable regions cannot be extended into one another.
//!
//! ## Example
//!
//! ```rust
//! use subcheck::{find_maximal_substrings, FnParser};
//!
//! let digits = FnParser::new("digits", |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
//! let matches = find_maximal_substrings(&digits, "a12b345c");
//!
//! let texts: Vec<&str> = matches.iter().map(|m| m.text.as_str()).collect();
//! assert_eq!(texts, vec!["12", "345"]);
//! ```
//!
//! ## External parsers
//!
//! You can delegate parsing to an external command. The command receives the candidate on
//! stdin and is considered to accept it on exit code 0.
//!
//! ```no_run
//! use subcheck::{find_maximal_substrings, CommandParser};
//!
//! let bash = CommandParser::bash(); // bash -n /dev/stdin
//! let matches = find_maximal_substrings(&bash, "echo hi; if then fi; echo ok");
//! for m in matches {
//!     println!("{}..{}: {}", m.start(), m.end(), m.text);
//! }
//! ```
//!
//! ## Performance note
//!
//! The finder checks candidate substrings over character boundaries and may perform up to
//! O(n^2) parser calls for an input with n characters. For expensive parsers (like shelling
//! out to a compiler), keep inputs small or use a parser that caches results.

use anyhow::{Context, Result, bail};
use oxc_allocator::Allocator;
use oxc_parser::Parser as OxcParser;
use oxc_span::SourceType;
use rayon::prelude::*;
use rustpython_compiler::{CompileOpts, Mode as CompileMode, compile};
use rustpython_parser::{Mode, parse};
use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::process::Command;

/// A match found in the input: a maximal-length substring that parses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Byte range in the original input.
    pub range: Range<usize>,
    /// The matched substring.
    pub text: String,
}

impl Match {
    /// Start byte offset (inclusive).
    pub fn start(&self) -> usize {
        self.range.start
    }

    /// End byte offset (exclusive).
    pub fn end(&self) -> usize {
        self.range.end
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Whether the match is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

impl fmt::Display for Match {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.text)
    }
}

/// A parser that can validate whether a string is syntactically valid.
///
/// Implement this trait to plug in any parser (a Rust function, a third-party library,
/// or an external command wrapper).
pub trait Parser {
    /// Returns `true` if `input` is accepted by this parser.
    fn parse(&self, input: &str) -> bool;

    /// Optional human-readable name for diagnostics/logging.
    fn name(&self) -> &str {
        "parser"
    }
}

/// A parser implemented as a Rust closure/function.
///
/// # Example
///
/// ```rust
/// use subcheck::{FnParser, Parser};
///
/// let p = FnParser::new("digits", |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
/// assert!(p.parse("123"));
/// assert!(!p.parse("12a"));
/// ```
pub struct FnParser<F>
where
    F: Fn(&str) -> bool,
{
    name: String,
    func: F,
}

/// A Python syntax parser implemented in pure Rust via `rustpython-parser`.
///
/// This is the preferred Python parser: it parses in-process, is `Sync`, and does
/// not spawn `python3` for every candidate substring. Source is parsed as a Python
/// module, matching `ast.parse(...)` in `exec` mode. If you need validation from a
/// specific installed Python interpreter, use [`CommandParser::python_external`] instead.
///
/// # Example
///
/// ```rust
/// use subcheck::{Parser, PythonParser};
///
/// let p = PythonParser;
/// assert!(p.parse("x = 1\n"));
/// assert!(!p.parse("def broken("));
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct PythonParser;

impl Parser for PythonParser {
    fn parse(&self, input: &str) -> bool {
        parse(input, Mode::Module, "<subcheck>").is_ok()
    }

    fn name(&self) -> &str {
        "python-ast"
    }
}

/// A Python compile-check parser implemented in pure Rust via RustPython.
///
/// Unlike [`PythonParser`], which only checks grammar, this parser builds a bytecode
/// code object in `exec` mode. That catches compile-time errors that parsing alone
/// misses, such as a `return` outside a function or `break` outside a loop.
///
/// It runs in-process and is `Sync`, so it works with the parallel finder. The grammar
/// and compile checks follow RustPython, not a specific CPython release; use
/// [`CommandParser::python_compile`] if you need CPython's exact `compile()` behavior.
///
/// # Example
///
/// ```rust
/// use subcheck::{Parser, PythonCompileParser};
///
/// let p = PythonCompileParser;
/// assert!(p.parse("x = 1\n"));
/// assert!(!p.parse("return 1\n"));
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct PythonCompileParser;

impl Parser for PythonCompileParser {
    fn parse(&self, input: &str) -> bool {
        compile(
            input,
            CompileMode::Exec,
            "<subcheck>".to_string(),
            CompileOpts::default(),
        )
        .is_ok()
    }

    fn name(&self) -> &str {
        "python-bytecode-compile"
    }
}

/// A stricter Python "code" parser for extracting script-like Python fragments.
///
/// This is more rigid than [`PythonCompileParser`]: it requires the input to parse as
/// a Python module and rejects inputs that are empty/comments-only or consist only of
/// top-level bare expression statements that look accidental in prose (e.g. Name,
/// Constant, Compare, BoolOp, BinOp, UnaryOp, Attribute, Subscript, Lambda, etc.).
///
/// Top-level executable/declarative statements are accepted (`import`, `def`, `class`,
/// assignments, control flow, `print(...)` calls, etc.).
///
/// Use this when scanning mixed prose/markdown for Python code; use
/// [`PythonCompileParser`] when you want CPython/RustPython compile-acceptance.
#[derive(Debug, Clone, Copy, Default)]
pub struct PythonCodeParser;

impl Parser for PythonCodeParser {
    fn parse(&self, input: &str) -> bool {
        let Ok(ast) = parse(input, Mode::Module, "<subcheck>") else {
            return false;
        };
        let rustpython_parser::ast::Mod::Module(module) = ast else {
            return false;
        };
        if module.body.is_empty() {
            return false;
        }

        let mut has_meaningful = false;
        for stmt in &module.body {
            use rustpython_parser::ast::Stmt;
            match stmt {
                Stmt::Expr(expr_stmt) => {
                    if is_meaningful_python_expr(&expr_stmt.value) {
                        has_meaningful = true;
                    } else if is_disallowed_top_level_python_expr(&expr_stmt.value) {
                        // Bare/prose-like top-level expression (e.g. `python`, `that`, comparisons).
                        return false;
                    }
                    // else neutral expression (string constant/docstring-like) is allowed.
                }
                Stmt::Pass(_) => return false,
                _ => {
                    has_meaningful = true;
                }
            }
        }
        has_meaningful
    }

    fn name(&self) -> &str {
        "python-script-ast"
    }
}

fn is_meaningful_python_expr(expr: &rustpython_parser::ast::Expr) -> bool {
    use rustpython_parser::ast::Expr;
    matches!(
        expr,
        Expr::Call(_) | Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) | Expr::NamedExpr(_)
    )
}

fn is_disallowed_top_level_python_expr(expr: &rustpython_parser::ast::Expr) -> bool {
    // Reject prose-like/bare expressions as standalone top-level statements.
    // Allow docstring-like string constants as neutral, and executable expressions as meaningful.
    use rustpython_parser::ast::{Constant, Expr};
    if is_meaningful_python_expr(expr) {
        return false;
    }
    match expr {
        Expr::Constant(c) => !matches!(c.value, Constant::Str(_) | Constant::Bytes(_)),
        // Joined strings can appear as docstrings in some forms; treat as neutral.
        Expr::JoinedStr(_) => false,
        _ => true,
    }
}

/// A very strict Python parser meant for "would likely run" code extraction.
///
/// Static/no-exec checks:
/// - compiles as Python `exec` (RustPython compiler)
/// - parses as a non-empty module
/// - rejects prose-like top-level expression statements (only allows call/await/yield/yield-from/named expr)
/// - rejects modules that reference obviously undefined names at module scope
///   (best-effort heuristic; common builtins are allowed)
///
/// This is intentionally conservative/heuristic: it cannot prove runtime success,
/// but it filters common false positives from `python`/`python-compile` (e.g. `that`, `python`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PythonWouldRunParser;

impl Parser for PythonWouldRunParser {
    fn parse(&self, input: &str) -> bool {
        if compile(
            input,
            CompileMode::Exec,
            "<subcheck>".to_string(),
            CompileOpts::default(),
        )
        .is_err()
        {
            return false;
        }
        let Ok(ast) = parse(input, Mode::Module, "<subcheck>") else {
            return false;
        };
        let rustpython_parser::ast::Mod::Module(module) = ast else {
            return false;
        };
        if module.body.is_empty() {
            return false;
        }

        let mut has_meaningful = false;
        for stmt in &module.body {
            if !is_runnable_python_stmt(stmt) {
                if matches!(stmt, rustpython_parser::ast::Stmt::Pass(_)) {
                    continue;
                }
                return false;
            }
            if !matches!(stmt, rustpython_parser::ast::Stmt::Pass(_)) {
                has_meaningful = true;
            }
        }
        if !has_meaningful {
            return false;
        }

        // Undefined-name heuristic (module-scope, best-effort).
        use std::collections::HashSet;
        let mut defined: HashSet<String> = [
            "print",
            "len",
            "range",
            "list",
            "dict",
            "set",
            "tuple",
            "int",
            "float",
            "str",
            "bool",
            "bytes",
            "bytearray",
            "object",
            "type",
            "super",
            "isinstance",
            "issubclass",
            "enumerate",
            "zip",
            "map",
            "filter",
            "sorted",
            "reversed",
            "sum",
            "min",
            "max",
            "abs",
            "round",
            "any",
            "all",
            "open",
            "input",
            "iter",
            "next",
            "repr",
            "format",
            "id",
            "hash",
            "getattr",
            "setattr",
            "hasattr",
            "delattr",
            "vars",
            "dir",
            "globals",
            "locals",
            "callable",
            "property",
            "staticmethod",
            "classmethod",
            "Exception",
            "BaseException",
            "ValueError",
            "TypeError",
            "RuntimeError",
            "KeyError",
            "IndexError",
            "NameError",
            "AssertionError",
            "AttributeError",
            "ImportError",
            "OSError",
            "IOError",
            "FileNotFoundError",
            "StopIteration",
            "NotImplementedError",
            "ZeroDivisionError",
            "True",
            "False",
            "None",
            "__name__",
            "__file__",
            "__package__",
            "__debug__",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        for stmt in &module.body {
            collect_defined_names_top_level(stmt, &mut defined);
        }
        // also treat function args as defined when scanning inside function bodies by collecting loads there
        // against a per-scope set; for simplicity we only enforce undefined-name check at module level
        // for module-level statements/expressions.
        let mut loaded: HashSet<String> = HashSet::new();
        for stmt in &module.body {
            collect_module_loaded_names_stmt(stmt, &mut loaded);
        }
        loaded.into_iter().all(|n| defined.contains(&n))
    }

    fn name(&self) -> &str {
        "python-static-exec"
    }
}

fn is_runnable_python_stmt(stmt: &rustpython_parser::ast::Stmt) -> bool {
    use rustpython_parser::ast::{Expr, Stmt};
    match stmt {
        Stmt::Expr(expr_stmt) => matches!(
            &*expr_stmt.value,
            Expr::Call(_)
                | Expr::Await(_)
                | Expr::Yield(_)
                | Expr::YieldFrom(_)
                | Expr::NamedExpr(_)
        ),
        Stmt::Pass(_) => true, // allowed but module can't be pass-only
        _ => true,
    }
}

fn collect_defined_names_top_level(
    stmt: &rustpython_parser::ast::Stmt,
    out: &mut std::collections::HashSet<String>,
) {
    use rustpython_parser::ast::Stmt;
    match stmt {
        Stmt::FunctionDef(f) => {
            out.insert(f.name.to_string());
        }
        Stmt::AsyncFunctionDef(f) => {
            out.insert(f.name.to_string());
        }
        Stmt::ClassDef(c) => {
            out.insert(c.name.to_string());
        }
        Stmt::Import(i) => {
            for alias in &i.names {
                let name = alias.asname.as_ref().unwrap_or(&alias.name);
                let base = name.split('.').next().unwrap_or(name.as_ref());
                out.insert(base.to_string());
            }
        }
        Stmt::ImportFrom(i) => {
            for alias in &i.names {
                if alias.name.as_str() == "*" {
                    continue;
                }
                let name = alias.asname.as_ref().unwrap_or(&alias.name);
                out.insert(name.to_string());
            }
        }
        Stmt::Assign(a) => {
            for t in &a.targets {
                collect_assigned_target_names(t, out);
            }
        }
        Stmt::AnnAssign(a) => collect_assigned_target_names(&a.target, out),
        Stmt::AugAssign(a) => collect_assigned_target_names(&a.target, out),
        Stmt::For(f) => collect_assigned_target_names(&f.target, out),
        Stmt::AsyncFor(f) => collect_assigned_target_names(&f.target, out),
        Stmt::With(w) => {
            for item in &w.items {
                if let Some(v) = &item.optional_vars {
                    collect_assigned_target_names(v, out);
                }
            }
        }
        Stmt::AsyncWith(w) => {
            for item in &w.items {
                if let Some(v) = &item.optional_vars {
                    collect_assigned_target_names(v, out);
                }
            }
        }
        Stmt::Try(t) => {
            for h in &t.handlers {
                let rustpython_parser::ast::ExceptHandler::ExceptHandler(h) = h;
                if let Some(name) = &h.name {
                    out.insert(name.to_string());
                }
            }
        }
        Stmt::TryStar(t) => {
            for h in &t.handlers {
                let rustpython_parser::ast::ExceptHandler::ExceptHandler(h) = h;
                if let Some(name) = &h.name {
                    out.insert(name.to_string());
                }
            }
        }
        _ => {}
    }
}

fn collect_assigned_target_names(
    expr: &rustpython_parser::ast::Expr,
    out: &mut std::collections::HashSet<String>,
) {
    use rustpython_parser::ast::Expr;
    match expr {
        Expr::Name(n) => {
            out.insert(n.id.to_string());
        }
        Expr::Tuple(t) => {
            for e in &t.elts {
                collect_assigned_target_names(e, out);
            }
        }
        Expr::List(l) => {
            for e in &l.elts {
                collect_assigned_target_names(e, out);
            }
        }
        Expr::Starred(s) => collect_assigned_target_names(&s.value, out),
        _ => {}
    }
}

// Best-effort: collect loaded names from module-level executable statements/expressions.
// We intentionally do NOT recurse into function/class bodies (they have their own scopes/params).
fn collect_module_loaded_names_stmt(
    stmt: &rustpython_parser::ast::Stmt,
    out: &mut std::collections::HashSet<String>,
) {
    use rustpython_parser::ast::{Expr, Stmt};
    fn walk_expr(e: &Expr, out: &mut std::collections::HashSet<String>) {
        match e {
            Expr::Name(n) => {
                if matches!(n.ctx, rustpython_parser::ast::ExprContext::Load) {
                    out.insert(n.id.to_string());
                }
            }
            Expr::Call(c) => {
                walk_expr(&c.func, out);
                for a in &c.args {
                    walk_expr(a, out);
                }
                for k in &c.keywords {
                    walk_expr(&k.value, out);
                }
            }
            Expr::Attribute(a) => walk_expr(&a.value, out),
            Expr::Subscript(s) => {
                walk_expr(&s.value, out);
                walk_expr(&s.slice, out);
            }
            Expr::BinOp(b) => {
                walk_expr(&b.left, out);
                walk_expr(&b.right, out);
            }
            Expr::UnaryOp(u) => walk_expr(&u.operand, out),
            Expr::BoolOp(b) => {
                for v in &b.values {
                    walk_expr(v, out);
                }
            }
            Expr::Compare(c) => {
                walk_expr(&c.left, out);
                for v in &c.comparators {
                    walk_expr(v, out);
                }
            }
            Expr::IfExp(i) => {
                walk_expr(&i.test, out);
                walk_expr(&i.body, out);
                walk_expr(&i.orelse, out);
            }
            Expr::Dict(d) => {
                for k in d.keys.iter().flatten() {
                    walk_expr(k, out);
                }
                for v in &d.values {
                    walk_expr(v, out);
                }
            }
            Expr::Set(s) => {
                for v in &s.elts {
                    walk_expr(v, out);
                }
            }
            Expr::List(l) => {
                for v in &l.elts {
                    walk_expr(v, out);
                }
            }
            Expr::Tuple(t) => {
                for v in &t.elts {
                    walk_expr(v, out);
                }
            }
            Expr::Starred(s) => walk_expr(&s.value, out),
            Expr::Slice(s) => {
                if let Some(v) = &s.lower {
                    walk_expr(v, out);
                }
                if let Some(v) = &s.upper {
                    walk_expr(v, out);
                }
                if let Some(v) = &s.step {
                    walk_expr(v, out);
                }
            }
            Expr::Await(a) => walk_expr(&a.value, out),
            Expr::Yield(y) => {
                if let Some(v) = &y.value {
                    walk_expr(v, out);
                }
            }
            Expr::YieldFrom(y) => walk_expr(&y.value, out),
            Expr::NamedExpr(n) => walk_expr(&n.value, out),
            Expr::ListComp(c) => {
                walk_expr(&c.elt, out);
                for g in &c.generators {
                    walk_expr(&g.iter, out);
                    for i in &g.ifs {
                        walk_expr(i, out);
                    }
                }
            }
            Expr::SetComp(c) => {
                walk_expr(&c.elt, out);
                for g in &c.generators {
                    walk_expr(&g.iter, out);
                    for i in &g.ifs {
                        walk_expr(i, out);
                    }
                }
            }
            Expr::DictComp(c) => {
                walk_expr(&c.key, out);
                walk_expr(&c.value, out);
                for g in &c.generators {
                    walk_expr(&g.iter, out);
                    for i in &g.ifs {
                        walk_expr(i, out);
                    }
                }
            }
            Expr::GeneratorExp(c) => {
                walk_expr(&c.elt, out);
                for g in &c.generators {
                    walk_expr(&g.iter, out);
                    for i in &g.ifs {
                        walk_expr(i, out);
                    }
                }
            }
            Expr::Lambda(l) => walk_expr(&l.body, out),
            Expr::FormattedValue(f) => walk_expr(&f.value, out),
            Expr::JoinedStr(_) | Expr::Constant(_) => {}
        }
    }
    fn walk_stmt(s: &Stmt, out: &mut std::collections::HashSet<String>) {
        match s {
            Stmt::Expr(e) => walk_expr(&e.value, out),
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    walk_expr(v, out);
                }
            }
            Stmt::Assign(a) => walk_expr(&a.value, out),
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    walk_expr(v, out);
                }
                walk_expr(a.annotation.as_ref(), out);
            }
            Stmt::AugAssign(a) => walk_expr(&a.value, out),
            Stmt::For(f) => {
                walk_expr(&f.iter, out);
                for b in &f.body {
                    walk_stmt(b, out);
                }
                for b in &f.orelse {
                    walk_stmt(b, out);
                }
            }
            Stmt::AsyncFor(f) => {
                walk_expr(&f.iter, out);
                for b in &f.body {
                    walk_stmt(b, out);
                }
                for b in &f.orelse {
                    walk_stmt(b, out);
                }
            }
            Stmt::While(w) => {
                walk_expr(&w.test, out);
                for b in &w.body {
                    walk_stmt(b, out);
                }
                for b in &w.orelse {
                    walk_stmt(b, out);
                }
            }
            Stmt::If(i) => {
                walk_expr(&i.test, out);
                for b in &i.body {
                    walk_stmt(b, out);
                }
                for b in &i.orelse {
                    walk_stmt(b, out);
                }
            }
            Stmt::With(w) => {
                for item in &w.items {
                    walk_expr(&item.context_expr, out);
                }
                for b in &w.body {
                    walk_stmt(b, out);
                }
            }
            Stmt::AsyncWith(w) => {
                for item in &w.items {
                    walk_expr(&item.context_expr, out);
                }
                for b in &w.body {
                    walk_stmt(b, out);
                }
            }
            Stmt::Raise(r) => {
                if let Some(e) = &r.exc {
                    walk_expr(e, out);
                }
                if let Some(c) = &r.cause {
                    walk_expr(c, out);
                }
            }
            Stmt::Try(t) => {
                for b in &t.body {
                    walk_stmt(b, out);
                }
                for h in &t.handlers {
                    let rustpython_parser::ast::ExceptHandler::ExceptHandler(h) = h;
                    if let Some(ty) = &h.type_ {
                        walk_expr(ty, out);
                    }
                    for b in &h.body {
                        walk_stmt(b, out);
                    }
                }
                for b in &t.orelse {
                    walk_stmt(b, out);
                }
                for b in &t.finalbody {
                    walk_stmt(b, out);
                }
            }
            Stmt::TryStar(t) => {
                for b in &t.body {
                    walk_stmt(b, out);
                }
                for h in &t.handlers {
                    let rustpython_parser::ast::ExceptHandler::ExceptHandler(h) = h;
                    if let Some(ty) = &h.type_ {
                        walk_expr(ty, out);
                    }
                    for b in &h.body {
                        walk_stmt(b, out);
                    }
                }
                for b in &t.orelse {
                    walk_stmt(b, out);
                }
                for b in &t.finalbody {
                    walk_stmt(b, out);
                }
            }
            Stmt::Assert(a) => {
                walk_expr(&a.test, out);
                if let Some(m) = &a.msg {
                    walk_expr(m, out);
                }
            }
            Stmt::Match(m) => {
                walk_expr(&m.subject, out);
                for case in &m.cases {
                    if let Some(g) = &case.guard {
                        walk_expr(g, out);
                    }
                    for b in &case.body {
                        walk_stmt(b, out);
                    }
                }
            }
            // Do not inspect function/class bodies for module-scope undefined names.
            Stmt::FunctionDef(_) | Stmt::AsyncFunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Delete(d) => {
                for t in &d.targets {
                    walk_expr(t, out);
                }
            }
            Stmt::TypeAlias(t) => walk_expr(&t.value, out),
            Stmt::Import(_)
            | Stmt::ImportFrom(_)
            | Stmt::Global(_)
            | Stmt::Nonlocal(_)
            | Stmt::Pass(_)
            | Stmt::Break(_)
            | Stmt::Continue(_) => {}
        }
    }
    walk_stmt(stmt, out);
}

/// A JavaScript syntax parser implemented in pure Rust via the Oxc parser.
///
/// This parser runs in-process, is `Sync`, and does not spawn Node.js or any other
/// external tool. Source is parsed as unambiguous JavaScript, so both classic scripts
/// and ES modules are accepted. Syntax errors make a candidate fail validation;
/// JSX/TypeScript syntax is not enabled.
///
/// # Example
///
/// ```rust
/// use subcheck::{JavaScriptParser, Parser};
///
/// let p = JavaScriptParser;
/// assert!(p.parse("const answer = 42;\n"));
/// assert!(p.parse("import x from 'x';\n"));
/// assert!(!p.parse("const = ;\n"));
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct JavaScriptParser;

impl Parser for JavaScriptParser {
    fn parse(&self, input: &str) -> bool {
        let allocator = Allocator::new();
        let source_type = SourceType::unambiguous();
        let result = OxcParser::new(&allocator, input, source_type).parse();
        result.diagnostics.is_empty()
    }

    fn name(&self) -> &str {
        "javascript"
    }
}

/// A permissive Markdown "parser".
///
/// CommonMark treats almost any UTF-8 text as a valid document, so this accepts
/// any non-empty string that does not contain NUL bytes. For stricter validation,
/// use an external command parser (e.g. a Markdown linter/renderer) via [`CommandParser`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkdownParser;

impl Parser for MarkdownParser {
    fn parse(&self, input: &str) -> bool {
        !input.is_empty() && !input.contains('\0')
    }

    fn name(&self) -> &str {
        "markdown"
    }
}

impl<F> FnParser<F>
where
    F: Fn(&str) -> bool,
{
    /// Create a new function-backed parser.
    pub fn new(name: impl Into<String>, func: F) -> Self {
        Self {
            name: name.into(),
            func,
        }
    }
}

impl<F> Parser for FnParser<F>
where
    F: Fn(&str) -> bool,
{
    fn parse(&self, input: &str) -> bool {
        (self.func)(input)
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// A parser that shells out to an external command.
///
/// The command is invoked as `<program> <args...>`. The candidate input is written to
/// the command's stdin. Exit status `0` means the input parses; any other exit status
/// (or spawn/write error) means it does not parse.
///
/// # Example
///
/// ```no_run
/// use subcheck::{CommandParser, Parser};
///
/// let p = CommandParser::bash();
/// assert!(p.parse("echo hi\n"));
/// assert!(!p.parse("if then fi\n"));
/// ```
#[derive(Debug, Clone)]
pub struct CommandParser {
    name: String,
    program: String,
    args: Vec<String>,
}

impl CommandParser {
    /// Create a parser from a program and argument list.
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        let program = program.into();
        let name = if args.is_empty() {
            program.clone()
        } else {
            format!("{} {}", program, args.join(" "))
        };
        Self {
            name,
            program,
            args,
        }
    }

    /// Bash syntax check via `bash -n /dev/stdin`.
    pub fn bash() -> Self {
        Self::new("bash", vec!["-n".into(), "/dev/stdin".into()])
    }

    /// Shell syntax check via `sh -n /dev/stdin`.
    pub fn sh() -> Self {
        Self::new("sh", vec!["-n".into(), "/dev/stdin".into()])
    }

    /// Python syntax check by spawning `python3` and calling `ast.parse`.
    ///
    /// This is an external/subprocess parser and is much slower than the built-in
    /// [`PythonParser`]. Requires `python3` on `PATH`.
    pub fn python_external() -> Self {
        Self::new(
            "python3",
            vec![
                "-c".into(),
                "import ast,sys; ast.parse(sys.stdin.read())".into(),
            ],
        )
    }

    /// Python compile check by spawning `python3` and calling `compile(..., "exec")`.
    ///
    /// This uses the installed CPython interpreter, so it matches that interpreter's
    /// compile-time rules exactly. It is slower than the in-process
    /// [`PythonCompileParser`] and requires `python3` on `PATH`.
    pub fn python_compile() -> Self {
        Self::new(
            "python3",
            vec![
                "-c".into(),
                "import sys; compile(sys.stdin.read(), '<subcheck>', 'exec')".into(),
            ],
        )
    }

    /// Backwards-compatible alias for [`CommandParser::python_external`].
    ///
    /// Prefer [`PythonParser`] for Python parsing; it is in-process and much faster.
    #[deprecated(note = "use PythonParser (fast, in-process) or CommandParser::python_external()")]
    pub fn python() -> Self {
        Self::python_external()
    }

    /// PowerShell syntax check using `pwsh` and `PSParser::Tokenize`.
    ///
    /// Requires PowerShell 7+ (`pwsh`) on `PATH`.
    pub fn powershell() -> Self {
        Self::new(
            "pwsh",
            vec![
                "-NoProfile".into(),
                "-NoLogo".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                "$t=[Console]::In.ReadToEnd(); $errs=$null; [void][System.Management.Automation.PSParser]::Tokenize($t,[ref]$errs); if($errs.Count -gt 0){ exit 1 }".into(),
            ],
        )
    }

    /// YAML syntax check via `python3` + PyYAML (`yaml.safe_load`).
    ///
    /// Requires `python3` and the `PyYAML` package.
    pub fn yaml() -> Self {
        Self::new(
            "python3",
            vec![
                "-c".into(),
                "import sys,yaml; yaml.safe_load(sys.stdin.read())".into(),
            ],
        )
    }

    /// TOML syntax check via Python.
    ///
    /// Uses `tomllib` (Python 3.11+) when available, falling back to `tomli`.
    /// Requires `python3` and either stdlib `tomllib` or the `tomli` package.
    pub fn toml() -> Self {
        Self::new(
            "python3",
            vec![
                "-c".into(),
                "import sys\ntry:\n import tomllib as toml\nexcept Exception:\n import tomli as toml\ntoml.loads(sys.stdin.read())".into(),
            ],
        )
    }

    /// R syntax check via `Rscript`.
    ///
    /// Uses `parse(text=...)` on stdin content. Requires `Rscript` on `PATH`.
    pub fn r() -> Self {
        Self::new(
            "Rscript",
            vec![
                "--vanilla".into(),
                "-e".into(),
                "parse(text=paste(readLines(file('stdin'), warn=FALSE), collapse='\\n'))".into(),
            ],
        )
    }

    /// C syntax check via `gcc` (reads stdin as C).
    ///
    /// Requires `gcc` on `PATH`.
    pub fn c() -> Self {
        Self::new(
            "gcc",
            vec!["-x".into(), "c".into(), "-fsyntax-only".into(), "-".into()],
        )
    }

    /// C++ syntax check via `g++` (reads stdin as C++).
    ///
    /// Requires `g++` on `PATH`.
    pub fn cpp() -> Self {
        Self::new(
            "g++",
            vec![
                "-x".into(),
                "c++".into(),
                "-fsyntax-only".into(),
                "-".into(),
            ],
        )
    }

    /// The program name passed to [`Command::new`].
    pub fn program(&self) -> &str {
        &self.program
    }

    /// The argument list passed to the command.
    pub fn args(&self) -> &[String] {
        &self.args
    }
}

impl Parser for CommandParser {
    fn parse(&self, input: &str) -> bool {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => return false,
        };

        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            // Ignore write errors (e.g. command exits early / closes stdin). The exit
            // status is the parse verdict.
            let _ = stdin.write_all(input.as_bytes());
        }

        match child.wait() {
            Ok(status) => status.success(),
            Err(_) => false,
        }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// A parser that checks syntax by writing the candidate to a temporary file
/// and invoking a command template.
///
/// The placeholder `{file}` in arguments is replaced with the temp file path.
/// This is useful for parsers that cannot read source from stdin (e.g. `rustc`).
///
/// # Example
///
/// ```no_run
/// use subcheck::{Parser, TempFileCommandParser};
///
/// let rust = TempFileCommandParser::rust();
/// assert!(rust.parse("pub fn hello() -> i32 { 1 }\n"));
/// ```
#[derive(Debug, Clone)]
pub struct TempFileCommandParser {
    name: String,
    program: String,
    args: Vec<String>,
    extension: String,
}

impl TempFileCommandParser {
    /// Create a temp-file parser.
    ///
    /// - `program`/`args`: command to execute (`{file}` in args is replaced with the temp path)
    /// - `extension`: file extension without dot (e.g. `"rs"`)
    pub fn new(
        name: impl Into<String>,
        program: impl Into<String>,
        args: Vec<String>,
        extension: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            program: program.into(),
            args,
            extension: extension.into(),
        }
    }

    /// Rust syntax/type check via a temp file compiled with `rustc`.
    ///
    /// The candidate is compiled as a library crate (`--crate-type lib`).
    /// This means standalone expressions may be rejected unless wrapped in items.
    /// Requires `rustc` on `PATH`.
    pub fn rust() -> Self {
        Self::new(
            "rustc",
            "sh",
            vec![
                "-c".into(),
                // Compile the temp file; write output to a temp dir to avoid clutter.
                // $1 is the source file path.
                "out=$(mktemp -d /tmp/subcheck-rustc.XXXXXX) && trap 'rm -rf \"$out\"' EXIT; rustc --edition 2021 --crate-type lib --emit=dep-info -o \"$out/out\" \"$1\"".into(),
                "subcheck-rustc".into(),
                "{file}".into(),
            ],
            "rs",
        )
    }

    /// Quarto document check via `quarto render --to markdown` on a temp `.qmd` file.
    ///
    /// This is a best-effort parse/render check (Quarto may execute/validate more than
    /// pure Markdown syntax depending on the document). Requires `quarto` on `PATH`.
    pub fn quarto() -> Self {
        Self::new(
            "quarto",
            "sh",
            vec![
                "-c".into(),
                "out=$(mktemp -d /tmp/subcheck-quarto.XXXXXX) && trap 'rm -rf \"$out\"' EXIT; quarto render \"$1\" --to markdown --output-dir \"$out\" --quiet >/dev/null 2>&1".into(),
                "subcheck-quarto".into(),
                "{file}".into(),
            ],
            "qmd",
        )
    }
}

impl Parser for TempFileCommandParser {
    fn parse(&self, input: &str) -> bool {
        let mut path = std::env::temp_dir();
        let fname = format!(
            "subcheck-{}-{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            self.extension.trim_start_matches('.')
        );
        path.push(fname);

        if std::fs::write(&path, input.as_bytes()).is_err() {
            return false;
        }

        let args: Vec<String> = self
            .args
            .iter()
            .map(|a| {
                if a == "{file}" {
                    path.to_string_lossy().to_string()
                } else {
                    a.clone()
                }
            })
            .collect();

        let status = Command::new(&self.program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();

        let _ = std::fs::remove_file(&path);
        match status {
            Ok(s) => s.success(),
            Err(_) => false,
        }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// Configuration for the substring search.
#[derive(Debug, Clone)]
pub struct FinderConfig {
    /// Minimum match length in bytes. Defaults to 1.
    pub min_len: usize,
    /// Whether to ignore matches that are only whitespace. Defaults to `false`.
    pub ignore_whitespace_only: bool,
}

impl Default for FinderConfig {
    fn default() -> Self {
        Self {
            min_len: 1,
            ignore_whitespace_only: false,
        }
    }
}

/// Find maximal-length substrings of `input` that are accepted by `parser`.
///
/// This is the single-threaded convenience API. For parallel parsing, use
/// [`find_maximal_substrings_parallel`] or [`find_maximal_substrings_parallel_with_config`].
///
/// "Maximal" means the match is not properly contained within any other substring
/// that also parses. This returns all such maximal parseable substrings, sorted by
/// start position.
///
/// The search considers all char-aligned substrings and performs up to `O(n^2)`
/// parser calls (where `n` is the number of char boundaries). For expensive parsers
/// (e.g. external commands), prefer small inputs or wrap your parser with caching.
pub fn find_maximal_substrings<P: Parser + ?Sized>(parser: &P, input: &str) -> Vec<Match> {
    find_maximal_substrings_with_config(parser, input, &FinderConfig::default())
}

/// Like [`find_maximal_substrings`] but with configurable filtering.
pub fn find_maximal_substrings_with_config<P: Parser + ?Sized>(
    parser: &P,
    input: &str,
    config: &FinderConfig,
) -> Vec<Match> {
    find_maximal_substrings_parallel_fallback(parser, input, config)
}

/// Maximum number of worker threads to use when the CLI/library asks for "all cores".
///
/// Uses `available_parallelism()` and falls back to 1 if the platform cannot report it.
pub fn default_thread_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .max(1)
}

/// Parallel version of [`find_maximal_substrings`].
///
/// `threads` controls how many Rayon worker threads are used for the parse checks.
/// A value of `0` means "use all available cores" (see [`default_thread_count`]).
///
/// The `Parser` must be `Sync` because the same parser object is shared across
/// workers. Each candidate substring parse is independent, so this scales well for
/// expensive external parsers.
pub fn find_maximal_substrings_parallel<P>(parser: &P, input: &str, threads: usize) -> Vec<Match>
where
    P: Parser + Sync + ?Sized,
{
    find_maximal_substrings_parallel_with_config(parser, input, &FinderConfig::default(), threads)
}

/// Parallel version of [`find_maximal_substrings_with_config`].
///
/// `threads` controls how many Rayon worker threads are used for the parse checks.
/// `0` means all available cores.
pub fn find_maximal_substrings_parallel_with_config<P>(
    parser: &P,
    input: &str,
    config: &FinderConfig,
    threads: usize,
) -> Vec<Match>
where
    P: Parser + Sync + ?Sized,
{
    let threads = if threads == 0 {
        default_thread_count()
    } else {
        threads.max(1)
    };

    let pool = match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
        Ok(p) => p,
        Err(_) => return find_maximal_substrings_parallel_fallback(parser, input, config),
    };

    pool.install(|| find_maximal_substrings_rayon(parser, input, config))
}

fn find_maximal_substrings_parallel_fallback<P: Parser + ?Sized>(
    parser: &P,
    input: &str,
    config: &FinderConfig,
) -> Vec<Match> {
    let boundaries: Vec<usize> = input
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(input.len()))
        .collect();
    let n = boundaries.len();
    if n < 2 {
        return Vec::new();
    }
    let mut parseable = Vec::new();
    for s_idx in 0..(n - 1) {
        for e_idx in (s_idx + 1)..n {
            let start = boundaries[s_idx];
            let end = boundaries[e_idx];
            let slice = &input[start..end];
            if slice.len() < config.min_len {
                continue;
            }
            if config.ignore_whitespace_only && slice.trim().is_empty() {
                continue;
            }
            if parser.parse(slice) {
                parseable.push((s_idx, e_idx));
            }
        }
    }
    maximal_from_parseable(input, &boundaries, parseable)
}

fn find_maximal_substrings_rayon<P>(parser: &P, input: &str, config: &FinderConfig) -> Vec<Match>
where
    P: Parser + Sync + ?Sized,
{
    let boundaries: Vec<usize> = input
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(input.len()))
        .collect();
    let n = boundaries.len();
    if n < 2 {
        return Vec::new();
    }

    // Each start index can be checked independently of every other start index.
    let parseable: Vec<(usize, usize)> = (0..(n - 1))
        .into_par_iter()
        .flat_map_iter(|s_idx| {
            let start = boundaries[s_idx];
            ((s_idx + 1)..n)
                .filter_map(|e_idx| {
                    let end = boundaries[e_idx];
                    let slice = &input[start..end];
                    if slice.len() < config.min_len {
                        return None;
                    }
                    if config.ignore_whitespace_only && slice.trim().is_empty() {
                        return None;
                    }
                    if parser.parse(slice) {
                        Some((s_idx, e_idx))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();

    maximal_from_parseable(input, &boundaries, parseable)
}

fn maximal_from_parseable(
    input: &str,
    boundaries: &[usize],
    parseable: Vec<(usize, usize)>,
) -> Vec<Match> {
    // Keep only ranges not properly contained in any other parseable range.
    let mut maximal: Vec<(usize, usize)> = Vec::new();
    for &(s, e) in &parseable {
        let contained = parseable
            .iter()
            .any(|&(os, oe)| (os <= s && e <= oe) && (os != s || oe != e));
        if !contained && !maximal.iter().any(|&(ms, me)| ms == s && me == e) {
            maximal.push((s, e));
        }
    }

    maximal.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    maximal
        .into_iter()
        .map(|(s_idx, e_idx)| {
            let range = boundaries[s_idx]..boundaries[e_idx];
            Match {
                text: input[range.clone()].to_string(),
                range,
            }
        })
        .collect()
}

/// Read input from a file path or stdin (`"-"`).
pub fn read_input(path: &Path) -> Result<String> {
    if path.as_os_str() == "-" {
        use std::io::Read;
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("failed to read stdin")?;
        Ok(buf)
    } else {
        std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
    }
}

/// Parse a command string like `bash -n /dev/stdin` into a [`CommandParser`].
///
/// This is a minimal shell-words splitter (handles simple quoting and backslash escapes).
pub fn parse_command_spec(spec: &str) -> Result<CommandParser> {
    let parts = shell_words(spec)?;
    if parts.is_empty() {
        bail!("command spec is empty");
    }
    let program = parts[0].clone();
    let args = parts[1..].to_vec();
    Ok(CommandParser::new(program, args))
}

/// Minimal shell-like word splitter supporting single/double quotes and backslash escapes.
fn shell_words(input: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut token_started = false;

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(&next) = chars.peek() {
                        if next == '"' || next == '\\' || next == '$' || next == '`' {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push('\\');
                        }
                    } else {
                        current.push('\\');
                    }
                }
                _ => current.push(c),
            }
            continue;
        }

        match c {
            '\'' => {
                in_single = true;
                token_started = true;
            }
            '"' => {
                in_double = true;
                token_started = true;
            }
            '\\' => {
                token_started = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                } else {
                    bail!("trailing backslash in command spec");
                }
            }
            c if c.is_whitespace() => {
                if token_started {
                    words.push(std::mem::take(&mut current));
                    token_started = false;
                }
            }
            _ => {
                token_started = true;
                current.push(c);
            }
        }
    }

    if in_single || in_double {
        bail!("unterminated quote in command spec");
    }
    if token_started {
        words.push(current);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[derive(Clone, Copy)]
    struct ParenParser;
    impl Parser for ParenParser {
        fn parse(&self, input: &str) -> bool {
            // Valid if balanced parentheses and only () chars.
            let mut depth: i32 = 0;
            if input.is_empty() {
                return false;
            }
            for c in input.chars() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth < 0 {
                            return false;
                        }
                    }
                    _ => return false,
                }
            }
            depth == 0
        }
    }

    #[test]
    fn finds_maximal_balanced_parens() {
        let input = "foo(())bar()baz";
        let matches = find_maximal_substrings(&ParenParser, input);
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].text, "(())");
        assert_eq!(matches[0].range, 3..7);
        assert_eq!(matches[1].text, "()");
        assert_eq!(matches[1].range, 10..12);
    }

    #[test]
    fn maximal_not_contained() {
        // "()" is inside "(())" at same region; only "(())" should be returned for that region.
        let input = "(())";
        let matches = find_maximal_substrings(&ParenParser, input);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].text, "(())");
    }

    #[test]
    fn non_contained_smaller_can_survive() {
        // Two separate valid regions, one larger than other; both maximal relative to containment.
        let input = "(())  ()";
        let matches = find_maximal_substrings(&ParenParser, input);
        assert_eq!(
            matches.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            vec!["(())", "()"]
        );
    }

    #[test]
    fn overlapping_maximal_matches_are_reported() {
        // Parser accepts "ab" and "bc" but not "abc".
        let p = FnParser::new("ab-or-bc", |s: &str| s == "ab" || s == "bc");
        let matches = find_maximal_substrings(&p, "abc");
        assert_eq!(
            matches
                .iter()
                .map(|m| (m.start(), m.end(), m.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(0, 2, "ab"), (1, 3, "bc")]
        );
    }

    #[test]
    fn shell_words_basic() {
        let parts = shell_words("bash -n /dev/stdin").unwrap();
        assert_eq!(parts, vec!["bash", "-n", "/dev/stdin"]);
    }

    #[test]
    fn shell_words_quotes() {
        let parts = shell_words("python -c 'import sys; print(1)'").unwrap();
        assert_eq!(parts, vec!["python", "-c", "import sys; print(1)"]);
    }

    #[test]
    fn shell_words_double_quotes_and_escapes() {
        let parts = shell_words(r#"echo "hello world" foo\ bar"#).unwrap();
        assert_eq!(parts, vec!["echo", "hello world", "foo bar"]);
    }

    #[test]
    fn shell_words_rejects_unterminated_quote() {
        let err = shell_words("echo 'oops").unwrap_err();
        assert!(err.to_string().contains("unterminated quote"));
    }

    #[test]
    fn parse_command_spec_rejects_empty() {
        let err = parse_command_spec("   ").unwrap_err();
        assert!(err.to_string().contains("empty"));
    }

    #[test]
    fn fn_parser_works() {
        let p = FnParser::new("digits", |s: &str| {
            !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
        });
        let ms = find_maximal_substrings(&p, "a12b345c");
        assert_eq!(
            ms.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            vec!["12", "345"]
        );
    }

    #[test]
    fn config_min_len_filters() {
        let p = FnParser::new("digits", |s: &str| {
            !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
        });
        let ms = find_maximal_substrings_with_config(
            &p,
            "a12b345c",
            &FinderConfig {
                min_len: 3,
                ignore_whitespace_only: false,
            },
        );
        assert_eq!(
            ms.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            vec!["345"]
        );
    }

    #[test]
    fn config_ignore_whitespace_only() {
        let p = FnParser::new("nonempty", |s: &str| !s.is_empty());
        let ms = find_maximal_substrings_with_config(
            &p,
            "  a  ",
            &FinderConfig {
                min_len: 1,
                ignore_whitespace_only: true,
            },
        );
        // Full string is parseable and not whitespace-only? it contains 'a', so it's kept.
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].text, "  a  ");

        let p2 = FnParser::new("spaces", |s: &str| {
            !s.is_empty() && s.chars().all(|c| c == ' ')
        });
        let ms2 = find_maximal_substrings_with_config(
            &p2,
            "  a  ",
            &FinderConfig {
                min_len: 1,
                ignore_whitespace_only: true,
            },
        );
        // Only whitespace matches would be "  " etc., but filtered out.
        assert!(ms2.is_empty());
    }

    #[test]
    fn command_parser_name_and_accessors() {
        let p = CommandParser::new("echo", vec!["ok".into()]);
        assert_eq!(p.program(), "echo");
        assert_eq!(p.args(), &["ok".to_string()]);
        assert_eq!(p.name(), "echo ok");
    }

    #[test]
    fn temp_file_command_parser_with_shell() {
        // Uses sh; should be available on Linux.
        let p = TempFileCommandParser::new(
            "file-is-ok",
            "sh",
            vec![
                "-c".into(),
                "grep -q '^ok$' \"$1\"".into(),
                "sh".into(),
                "{file}".into(),
            ],
            "txt",
        );
        assert!(p.parse("ok"));
        assert!(!p.parse("nope"));
    }

    #[test]
    fn markdown_parser_behavior() {
        let p = MarkdownParser;
        assert!(p.parse("hello"));
        assert!(p.parse("# title\n\n- item\n"));
        assert!(!p.parse(""));
        assert!(!p.parse("has\0nul"));
        assert_eq!(p.name(), "markdown");
    }
}
