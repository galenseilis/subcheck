# subcheck

`subcheck` is a Rust library + CLI that finds **maximal accepted substrings** in a string or file.

Given an input and a checker, it returns substrings that the checker accepts and that are not properly contained inside any larger accepted substring.

## Why

This is useful when you have mixed content and want to extract the largest chunks that are syntactically valid for some language/format (e.g. shell fragments, JSON objects inside noise, Python snippets, etc.).

## Features

- Library API for custom checkers (`Checker` trait, `FnChecker`)
- One built-in checker per language/format (best-effort static validation)
- Python checker is static and in-process (compile + AST filters + undefined-name heuristic; no execution)
- JavaScript checker is static and in-process via Oxc (no Node.js process)
- C/C++/shell/PowerShell/Rust/YAML/TOML/R/Quarto checks via external tools (when installed)
- CLI with text/file input and text/JSON output
- Maximal-substring search over char boundaries
- Parallel checks via Rayon (`--threads` / library parallel APIs)

## Install

### From source (this repo)

Prerequisite: [Rust toolchain](https://rustup.rs/) (`cargo`, `rustc`).

```bash
git clone https://github.com/galenseilis/subcheck.git
cd subcheck
cargo build --release
```

The binary will be at:

```bash
./target/release/subcheck --help
```

Optional (install to your Cargo bin directory):

```bash
cargo install --path .
# then run:
subcheck --help
```

### Run without installing

From the repo root:

```bash
cargo run -- --help
```

## CLI usage

### Basic

```bash
# Scan inline text (default parser: bash)
subcheck --text 'echo hello; if then fi; echo ok' --offsets

# Scan a file (or use '-' for stdin)
subcheck path/to/input.txt -p bash --offsets

# Scan JavaScript without Node.js
subcheck examples/inputs/mixed_javascript.js -p javascript --offsets

# Python (static check: syntax/compile + "would-run" heuristics, no execution)
subcheck mixed.md -p python --offsets
```

### Built-in checkers (`-p` / `--checker`)

One built-in checker per language/format. Checkers are best-effort static validation (syntax/parse/compile checks; no execution). Where "would run" is meaningful (currently Python), the checker also applies conservative static heuristics.

- `bash` – `bash -n /dev/stdin`
- `sh` – `sh -n /dev/stdin`
- `python` – static check (RustPython compile + AST/script filters + no obvious undefined module-scope names; no execution)
- `javascript` – static syntax parse (Oxc, in-process)
- `c` – static syntax check (`gcc -x c -fsyntax-only -`)
- `cpp` – static syntax check (`g++ -x c++ -fsyntax-only -`)
- `powershell` – static syntax check (`pwsh` PSParser tokenization; no execution)
- `rust` – static compile/syntax check (`rustc --crate-type lib` on a temp file)
- `markdown` – permissive structural check (non-empty UTF-8 text without NUL bytes)
- `yaml` – static parse/load check (`python3` + PyYAML `safe_load`)
- `toml` – static parse check (`python3` + `tomllib`/`tomli`)
- `r` – static parse check (`Rscript parse(text=...)`)
- `quarto` – static render/parse check (`quarto render --to markdown` on temp file)
- `json` – structural validity check
- `line` – plain single-line text check (no NUL/newline)

### Custom external checker (`--cmd`)

The command is split shell-style. The candidate substring is sent to **stdin**. Exit code `0` means "parses".

```bash
# Bash explicit command
subcheck --text 'echo ok' --cmd "bash -n /dev/stdin" --offsets

# Python JSON validation via custom command
subcheck --text '{"a":1} junk [2]' \
  --cmd "python3 -c 'import json,sys; json.load(sys.stdin)'" \
  --offsets

# Digits-only checker via python
subcheck --text 'a12b345c' \
  --cmd "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'" \
  -f json
```

### Output formats

```bash
# Text (default): prints each match on its own line
subcheck --text '{"a":1} xx [2]' -p json

# Text with byte offsets: start:end:text (text is escaped)
subcheck --text '{"a":1} xx [2]' -p json --offsets

# JSON
subcheck --text '{"a":1} xx [2]' -p json -f json
```

### Filtering options

- `--min-len <N>`: ignore candidates shorter than `N` bytes
- `--ignore-whitespace-only`: drop matches that are only whitespace
- `--threads <N>` / `-j <N>`: number of worker threads used for checks (default: all available cores). `0` also means all cores.
  - Example: `subcheck examples/inputs/mixed_bash.txt -p bash --offsets --threads 2`

## Library usage

```rust
use subcheck::{find_maximal_substrings, FnChecker, Parser};

let digits = FnChecker::new("digits", |s: &str| {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
});

let matches = find_maximal_substrings(&digits, "a12b345c");
assert_eq!(
    matches.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
    vec!["12", "345"]
);
```

### Python checker (pure Rust)

```rust
use subcheck::{PythonChecker, find_maximal_substrings};

let checker = PythonChecker;
let matches = find_maximal_substrings(&checker, "x = 1\ndef broken(");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

`PythonChecker` compiles candidates in `exec` mode with RustPython, then applies conservative static filters (no execution): it rejects prose-like top-level expressions and obvious undefined module-scope names. It is `Sync`, works with the parallel finder, and does not shell out to Python. It cannot prove runtime success; use `CommandChecker::python_external()` or `--cmd` if you specifically want an installed interpreter.

### JavaScript checker (pure Rust)

```rust
use subcheck::{JavaScriptChecker, find_maximal_substrings};

let checker = JavaScriptChecker;
let matches = find_maximal_substrings(&parser, "const ok = 1;\n\nconst = ;\n");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

`JavaScriptChecker` uses Oxc to parse unambiguous JavaScript (scripts or ES modules) in-process. It is `Sync`, works with the parallel finder, and does not shell out to Node.js. JSX and TypeScript syntax are not enabled.

### External command checker

```rust,no_run
use subcheck::{find_maximal_substrings, CommandChecker};

let checker = CommandChecker::bash(); // stdin -> bash -n
let matches = find_maximal_substrings(&parser, "echo hi; if then fi; echo ok");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

### Temp-file command checker

Some tools need a file path instead of stdin. `TempFileCommandChecker` writes the candidate to a temp file and replaces `{file}` in args.

```rust,no_run
use subcheck::{find_maximal_substrings, TempFileCommandChecker};

let rust = TempFileCommandChecker::rust();
let matches = find_maximal_substrings(&rust, "pub fn ok() {}\n\nfn broken(");
# let _ = matches;
```

### Core API

- `Checker` trait – implement `parse(&str) -> bool`
- `FnChecker` – parser from a closure/function
- `PythonChecker` – in-process Python static checker (RustPython compile + conservative "would-run" filters; no execution)
- `JavaScriptChecker` – fast in-process JavaScript checker (Oxc)
- `MarkdownChecker` – permissive Markdown checker
- `CommandChecker` – stdin-based external command checker
  - constructors: `new`, `bash`, `sh`, `python_external`, `python_compile`, `powershell`, `yaml`, `toml`, `r`
  - helper: `parse_command_spec("...")`
- `TempFileCommandChecker` – file-based external command checker (`{file}` placeholder)
  - constructors: `new`, `rust`, `quarto`
- `find_maximal_substrings` / `find_maximal_substrings_with_config`
- Parallel APIs: `find_maximal_substrings_parallel` / `find_maximal_substrings_parallel_with_config` (require `Parser: Sync`)
- `default_thread_count()` (all available cores, with safe fallback)
- `FinderConfig { min_len, ignore_whitespace_only }`
- `Match { range, text }` with byte offsets

## Maximality semantics

A substring is returned if:
- the parser accepts it, and
- no larger substring containing it is also accepted.

This can produce overlapping matches when two valid regions cannot be merged into a single valid parse.

## Performance

The finder enumerates char-boundary substrings and may make up to `O(n^2)` checker calls. Each candidate parse is independent, so the CLI and library parallel APIs distribute these checks across threads (default: all cores). Python and JavaScript checks use in-process Rust parsers rather than spawning a language runtime for each candidate. For very large inputs, keep in mind the number of checker calls is still quadratic; consider caching in your `Parser` implementation.


## Examples

- CLI demo script: `examples/run_all.sh`
- Example inputs: `examples/inputs/`
- Library examples:
  - `cargo run --example custom_checker`
  - `cargo run --example python_checker`
  - `cargo run --example javascript_checker`
  - `cargo run --example command_checker`
  - `cargo run --example config`

See [`examples/README.md`](examples/README.md) for details.

## Presentation

A Quarto + React.js deck explaining the package is in [`presentations/`](presentations/):

```bash
quarto preview presentations/subcheck.qmd
# or
quarto render presentations/subcheck.qmd
```

See [`presentations/README.md`](presentations/README.md) for details. The deck uses React components loaded from CDNs, so viewing the rendered HTML requires network access (or local copies of the React/Babel scripts).

## Tests

```bash
cargo test
```

Includes unit tests, integration tests for the CLI, and Rustdoc examples.

## Notes / limitations

- `rust` mode validates candidates as a Rust *library crate* (`rustc --crate-type lib`), so bare expressions may not parse by themselves.
- `markdown` mode is intentionally permissive because CommonMark accepts most text; use `--cmd` with a stricter Markdown tool if needed.
- `quarto` mode uses `quarto render` as a best-effort check and may be slower/heavier than pure syntax parsing.
- The built-in `javascript` parser is pure Rust and does not require Node.js. It accepts standard scripts and ES modules, but not JSX or TypeScript syntax.
- The built-in `python` checker follows RustPython compile rules (not a specific CPython version) and applies conservative static "would-run" filters. It can still produce false positives/negatives for runtime success. Use `CommandChecker::python_compile()` to check compilation against an installed CPython.
- External parser availability depends on installed tools (`gcc`/`g++`, `python3` for YAML/TOML and custom `--cmd` examples, `pwsh`, `rustc`, `quarto`, `Rscript`, PyYAML/tomli, etc.).
