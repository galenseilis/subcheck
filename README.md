# subcheck

`subcheck` is a Rust library + CLI that finds **maximal parseable substrings** in a string or file.

Given an input and a parser, it returns substrings that the parser accepts and that are not properly contained inside any larger accepted substring.

## Why

This is useful when you have mixed content and want to extract the largest chunks that are syntactically valid for some language/format (e.g. shell fragments, JSON objects inside noise, Python snippets, etc.).

## Features

- Library API for custom parsers (`Parser` trait, `FnParser`)
- Fast in-process Python syntax checks via `rustpython-parser` (no `python3` process)
- In-process Python compile checks via RustPython (catches module-level `return`/`break`/`continue`)
- Fast in-process JavaScript syntax checks via Oxc (no Node.js process)
- External command parsers (stdin-based or temp-file based)
- Built-in parser presets for common formats/languages
- CLI with text/file input and text/JSON output
- Maximal-substring search over char boundaries
- Parallel parse checks via Rayon (`--threads` / library parallel APIs)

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

# Compile-check Python without Python installed
subcheck examples/inputs/mixed_python_compile.py -p python-bytecode-compile --offsets

# Stricter Python code extraction (rejects prose-like bare names/expressions)
subcheck mixed.md -p python-script-ast --offsets
```

### Built-in parsers (`-p`)

- `bash` – `bash -n /dev/stdin` (default)
- `sh` – `sh -n /dev/stdin`
- `python-ast` (alias `python`) – Python module AST parse (syntax/grammar only; RustPython, in-process, no execution)
- `python-bytecode-compile` (alias `python-compile`) – Python exec-mode bytecode compile check (RustPython; compile/scope errors, no execution)
- `python-script-ast` (alias `python-code`) – Python AST fragment filter for script-like statements (rejects bare/prose top-level expressions)
- `python-static-exec` (alias `python-would-run`) – static “would likely run” heuristic (compile + AST filters + no obvious undefined module-scope names; no execution)
- `javascript` – in-process Rust parser via Oxc (no Node.js installation required)
- `c` – C syntax check via `gcc -x c -fsyntax-only -` (requires gcc)
- `cpp` – C++ syntax check via `g++ -x c++ -fsyntax-only -` (requires g++)
- `powershell` – `pwsh` + `[System.Management.Automation.PSParser]::Tokenize(...)` (PowerShell 7+)
- `rust` – `rustc` compile check on a temp `.rs` file (compiled as a library crate)
- `markdown` – permissive validator (non-empty UTF-8 text with no NUL bytes)
- `yaml` – `python3` + `yaml.safe_load(...)` (requires PyYAML)
- `toml` – `python3` + `tomllib`/`tomli` (requires Python 3.11+ or `tomli`)
  - Example: `subcheck examples/inputs/mixed_toml.toml -p toml --offsets`
- `r` – `Rscript --vanilla -e "parse(text=...)"` (requires R)
- `quarto` – `quarto render --to markdown` on a temp `.qmd` (best-effort parse/render check)
- `json` – built-in JSON structural validator
- `line` – simple demo parser (single line, no NUL/newline)

### Custom external parser (`--cmd`)

The command is split shell-style. The candidate substring is sent to **stdin**. Exit code `0` means "parses".

```bash
# Bash explicit command
subcheck --text 'echo ok' --cmd "bash -n /dev/stdin" --offsets

# Python JSON validation via custom command
subcheck --text '{"a":1} junk [2]' \
  --cmd "python3 -c 'import json,sys; json.load(sys.stdin)'" \
  --offsets

# Digits-only parser via python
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
- `--threads <N>` / `-j <N>`: number of worker threads used for parse checks (default: all available cores). `0` also means all cores.
  - Example: `subcheck examples/inputs/mixed_bash.txt -p bash --offsets --threads 2`

## Library usage

```rust
use subcheck::{find_maximal_substrings, FnParser, Parser};

let digits = FnParser::new("digits", |s: &str| {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
});

let matches = find_maximal_substrings(&digits, "a12b345c");
assert_eq!(
    matches.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
    vec!["12", "345"]
);
```

### Python parser (pure Rust)

```rust
use subcheck::{PythonParser, find_maximal_substrings};

let parser = PythonParser;
let matches = find_maximal_substrings(&parser, "x = 1\n\ndef broken(\n");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

`PythonParser` parses source in `exec`/module mode using `rustpython-parser`. It is `Sync`, works with the parallel finder, and does not shell out to Python.

If you specifically want to validate with an installed Python interpreter, use `CommandParser::python_external()` or `--cmd "python3 -c 'import ast,sys; ast.parse(sys.stdin.read())'"`.

### Python compile check (pure Rust)

```rust
use subcheck::{PythonCompileParser, find_maximal_substrings};

let parser = PythonCompileParser;
let matches = find_maximal_substrings(&parser, "x = 1\n\nreturn 1\n");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

`PythonCompileParser` builds a RustPython bytecode object in `exec` mode. This is stricter than `PythonParser`: syntax that parses but cannot compile, such as a module-level `return`, `break`, or `continue`, is rejected. It is `Sync`, works with the parallel finder, and does not shell out to Python. Rules follow RustPython rather than a specific CPython version; use `CommandParser::python_compile()` for an exact check with an installed CPython.

### JavaScript parser (pure Rust)

```rust
use subcheck::{JavaScriptParser, find_maximal_substrings};

let parser = JavaScriptParser;
let matches = find_maximal_substrings(&parser, "const ok = 1;\n\nconst = ;\n");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

`JavaScriptParser` uses Oxc to parse unambiguous JavaScript (scripts or ES modules) in-process. It is `Sync`, works with the parallel finder, and does not shell out to Node.js. JSX and TypeScript syntax are not enabled.

### External command parser

```rust,no_run
use subcheck::{find_maximal_substrings, CommandParser};

let parser = CommandParser::bash(); // stdin -> bash -n
let matches = find_maximal_substrings(&parser, "echo hi; if then fi; echo ok");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

### Temp-file command parser

Some tools need a file path instead of stdin. `TempFileCommandParser` writes the candidate to a temp file and replaces `{file}` in args.

```rust,no_run
use subcheck::{find_maximal_substrings, TempFileCommandParser};

let rust = TempFileCommandParser::rust();
let matches = find_maximal_substrings(&rust, "pub fn ok() {}\n\nfn broken(");
# let _ = matches;
```

### Core API

- `Parser` trait – implement `parse(&str) -> bool`
- `FnParser` – parser from a closure/function
- `PythonParser` – fast in-process Python parser (`rustpython-parser`)
- `PythonCompileParser` – in-process Python compile check (RustPython bytecode compiler)
- `JavaScriptParser` – fast in-process JavaScript parser (Oxc)
- `MarkdownParser` – permissive Markdown validator
- `CommandParser` – stdin-based external command parser
  - constructors: `new`, `bash`, `sh`, `python_external`, `python_compile`, `powershell`, `yaml`, `toml`, `r`
  - helper: `parse_command_spec("...")`
- `TempFileCommandParser` – file-based external command parser (`{file}` placeholder)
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

The finder enumerates char-boundary substrings and may make up to `O(n^2)` parser calls. Each candidate parse is independent, so the CLI and library parallel APIs distribute these checks across threads (default: all cores). Python, Python-compile, and JavaScript checks use in-process Rust parsers rather than spawning a language runtime for each candidate. For very large inputs, keep in mind the number of parser calls is still quadratic; consider caching in your `Parser` implementation.


## Examples

- CLI demo script: `examples/run_all.sh`
- Example inputs: `examples/inputs/`
- Library examples:
  - `cargo run --example custom_parser`
  - `cargo run --example python_parser`
  - `cargo run --example python_compile_parser`
  - `cargo run --example javascript_parser`
  - `cargo run --example command_parser`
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
- The built-in `python-ast` parser is pure Rust and does not require Python. Its grammar follows `rustpython-parser`; if you need to match a specific installed Python version exactly, use `CommandParser::python_external()` or `--cmd`.
- The built-in `javascript` parser is pure Rust and does not require Node.js. It accepts standard scripts and ES modules, but not JSX or TypeScript syntax.
- The built-in `python-bytecode-compile` parser follows RustPython compile rules, not a specific CPython version. Use `CommandParser::python_compile()` to check against an installed CPython.
- The built-in `python-script-ast` parser is stricter than syntax/compile acceptance for prose-scanning: it rejects bare/prose top-level expressions but does not check names.
- The built-in `python-static-exec` parser is a stricter static heuristic (no execution): compile + AST filters + no obvious undefined module-scope names (common builtins allowed). It can still produce false positives/negatives for runtime success.
- External parser availability depends on installed tools (`gcc`/`g++`, `python3` for YAML/TOML and custom `--cmd` examples, `pwsh`, `rustc`, `quarto`, `Rscript`, PyYAML/tomli, etc.).
