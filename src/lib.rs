//! `subparse` finds maximal-length substrings that parse according to a given parser.
//!
//! The crate provides:
//! - a small [`Parser`] trait for plugging in any syntax/validation logic,
//! - built-in parser adapters ([`FnParser`], [`PythonParser`], [`CommandParser`], [`TempFileCommandParser`], [`MarkdownParser`]),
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
//! use subparse::{find_maximal_substrings, FnParser};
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
//! use subparse::{find_maximal_substrings, CommandParser};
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
use rayon::prelude::*;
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
/// use subparse::{FnParser, Parser};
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
/// use subparse::{Parser, PythonParser};
///
/// let p = PythonParser;
/// assert!(p.parse("x = 1\n"));
/// assert!(!p.parse("def broken("));
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct PythonParser;

impl Parser for PythonParser {
    fn parse(&self, input: &str) -> bool {
        parse(input, Mode::Module, "<subparse>").is_ok()
    }

    fn name(&self) -> &str {
        "python"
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
/// use subparse::{CommandParser, Parser};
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
            // If writing fails (e.g. command exits early), treat as parse failure.
            if stdin.write_all(input.as_bytes()).is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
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
/// use subparse::{Parser, TempFileCommandParser};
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
                "out=$(mktemp -d /tmp/subparse-rustc.XXXXXX) && trap 'rm -rf \"$out\"' EXIT; rustc --edition 2021 --crate-type lib --emit=dep-info -o \"$out/out\" \"$1\"".into(),
                "subparse-rustc".into(),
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
                "out=$(mktemp -d /tmp/subparse-quarto.XXXXXX) && trap 'rm -rf \"$out\"' EXIT; quarto render \"$1\" --to markdown --output-dir \"$out\" --quiet >/dev/null 2>&1".into(),
                "subparse-quarto".into(),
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
            "subparse-{}-{}.{}",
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
