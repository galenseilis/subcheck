# subparse

`subparse` is a Rust library + CLI that finds **maximal parseable substrings** in a string or file.

Given an input and a parser, it returns substrings that the parser accepts and that are not properly contained inside any larger accepted substring.

## Why

This is useful when you have mixed content and want to extract the largest chunks that are syntactically valid for some language/format (e.g. shell fragments, JSON objects inside noise, Python snippets, etc.).

## Features

- Library API for custom parsers (`Parser` trait, `FnParser`)
- External command parsers (stdin-based or temp-file based)
- Built-in parser presets for common formats/languages
- CLI with text/file input and text/JSON output
- Maximal-substring search over char boundaries
- Parallel parse checks via Rayon (`--threads` / library parallel APIs)

## Install / build

```bash
cargo build --release
# binary at target/release/subparse
```

Run directly in this repo:

```bash
cargo run -- --help
```

## CLI usage

### Basic

```bash
# Scan inline text (default parser: bash)
subparse --text 'echo hello; if then fi; echo ok' --offsets

# Scan a file (or use '-' for stdin)
subparse path/to/input.txt -p bash --offsets
```

### Built-in parsers (`-p`)

- `bash` – `bash -n /dev/stdin` (default)
- `sh` – `sh -n /dev/stdin`
- `python` – `python3 -c 'import ast,sys; ast.parse(sys.stdin.read())'`
- `powershell` – `pwsh` + `[System.Management.Automation.PSParser]::Tokenize(...)` (PowerShell 7+)
- `rust` – `rustc` compile check on a temp `.rs` file (compiled as a library crate)
- `markdown` – permissive validator (non-empty UTF-8 text with no NUL bytes)
- `yaml` – `python3` + `yaml.safe_load(...)` (requires PyYAML)
- `toml` – `python3` + `tomllib`/`tomli` (requires Python 3.11+ or `tomli`)
- `r` – `Rscript --vanilla -e "parse(text=...)"` (requires R)
- `quarto` – `quarto render --to markdown` on a temp `.qmd` (best-effort parse/render check)
- `json` – built-in JSON structural validator
- `line` – simple demo parser (single line, no NUL/newline)

### Custom external parser (`--cmd`)

The command is split shell-style. The candidate substring is sent to **stdin**. Exit code `0` means "parses".

```bash
# Bash explicit command
subparse --text 'echo ok' --cmd "bash -n /dev/stdin" --offsets

# Python JSON validation via custom command
subparse --text '{"a":1} junk [2]' \
  --cmd "python3 -c 'import json,sys; json.load(sys.stdin)'" \
  --offsets

# Digits-only parser via python
subparse --text 'a12b345c' \
  --cmd "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'" \
  -f json
```

### Output formats

```bash
# Text (default): prints each match on its own line
subparse --text '{"a":1} xx [2]' -p json

# Text with byte offsets: start:end:text (text is escaped)
subparse --text '{"a":1} xx [2]' -p json --offsets

# JSON
subparse --text '{"a":1} xx [2]' -p json -f json
```

### Filtering options

- `--min-len <N>`: ignore candidates shorter than `N` bytes
- `--ignore-whitespace-only`: drop matches that are only whitespace
- `--threads <N>` / `-j <N>`: number of worker threads used for parse checks (default: all available cores). `0` also means all cores.

## Library usage

```rust
use subparse::{find_maximal_substrings, FnParser, Parser};

let digits = FnParser::new("digits", |s: &str| {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
});

let matches = find_maximal_substrings(&digits, "a12b345c");
assert_eq!(
    matches.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
    vec!["12", "345"]
);
```

### External command parser

```rust,no_run
use subparse::{find_maximal_substrings, CommandParser};

let parser = CommandParser::python(); // stdin -> python ast.parse
let matches = find_maximal_substrings(&parser, "x=1\n\ndef broken(");
for m in matches {
    println!("{}..{} => {:?}", m.start(), m.end(), m.text);
}
```

### Temp-file command parser

Some tools need a file path instead of stdin. `TempFileCommandParser` writes the candidate to a temp file and replaces `{file}` in args.

```rust,no_run
use subparse::{find_maximal_substrings, TempFileCommandParser};

let rust = TempFileCommandParser::rust();
let matches = find_maximal_substrings(&rust, "pub fn ok() {}\n\nfn broken(");
# let _ = matches;
```

### Core API

- `Parser` trait – implement `parse(&str) -> bool`
- `FnParser` – parser from a closure/function
- `MarkdownParser` – permissive Markdown validator
- `CommandParser` – stdin-based external command parser
  - constructors: `new`, `bash`, `sh`, `python`, `powershell`, `yaml`, `toml`, `r`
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

The finder enumerates char-boundary substrings and may make up to `O(n^2)` parser calls. Each candidate parse is independent, so the CLI and library parallel APIs distribute these checks across threads (default: all cores). This is especially helpful for expensive external parsers. For very large inputs, keep in mind the number of parser calls is still quadratic; consider caching in your `Parser` implementation.


## Examples

- CLI demo script: `examples/run_all.sh`
- Example inputs: `examples/inputs/`
- Library examples:
  - `cargo run --example custom_parser`
  - `cargo run --example command_parser`
  - `cargo run --example config`

See [`examples/README.md`](examples/README.md) for details.

## Tests

```bash
cargo test
```

Includes unit tests, integration tests for the CLI, and Rustdoc examples.

## Notes / limitations

- `rust` mode validates candidates as a Rust *library crate* (`rustc --crate-type lib`), so bare expressions may not parse by themselves.
- `markdown` mode is intentionally permissive because CommonMark accepts most text; use `--cmd` with a stricter Markdown tool if needed.
- `quarto` mode uses `quarto render` as a best-effort check and may be slower/heavier than pure syntax parsing.
- External parser availability depends on installed tools (`python3`, `pwsh`, `rustc`, `quarto`, `Rscript`, PyYAML/tomli, etc.).
