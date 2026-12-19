# Examples

Runnable examples for the `subcheck` CLI and library.

## Prerequisites

- Rust toolchain (`cargo`)
- No Node.js or Python installation is needed for the built-in JavaScript and Python checkers; both are in-process Rust.
- Optional external tools for specific built-in checkers:
  - `bash` / `sh` (usually installed)
  - `python3` (for a custom `--cmd` demo, YAML, and TOML; not needed for `-p python`)
  - `PyYAML` (`python3 -m pip install pyyaml`) for `-p yaml`
  - `tomli` (only needed on Python < 3.11) for `-p toml`
  - `Rscript` (R) for `-p r`
  - `rustc` for `-p rust`
  - `quarto` for `-p quarto`
  - `pwsh` (PowerShell 7+) for `-p powershell`

## 1) Run the CLI demo script

From the repo root:

```bash
./examples/run_all.sh
```

This runs `cargo run --quiet -- ...` against sample inputs in `examples/inputs/`. The Quarto demo is skipped by default because it renders many candidate substrings; set `SUBCHECK_RUN_QUARTO_DEMO=1 ./examples/run_all.sh` to include it.

## 2) Run individual CLI examples

```bash
# Bash (default-style syntax check)
cargo run -- --text 'echo hello; if then fi; echo ok' -p bash --offsets
cargo run -- examples/inputs/mixed_bash.txt -p bash --offsets

# Python (in-process static checker; no Python installation required)
cargo run -- examples/inputs/mixed_python.txt -p python --offsets

# JavaScript (in-process Oxc parser; no Node.js installation required)
cargo run -- examples/inputs/mixed_javascript.js -p javascript --offsets

# Rust (compiled as a library crate via rustc)
cargo run -- examples/inputs/mixed_rust.rs -p rust --offsets

# JSON
cargo run -- examples/inputs/mixed_json.txt -p json --offsets
cargo run -- examples/inputs/mixed_json.txt -p json -f json

# Markdown (permissive built-in validator)
cargo run -- examples/inputs/mixed_markdown.md -p markdown --offsets

# YAML (requires python3 + PyYAML)
cargo run -- examples/inputs/mixed_yaml.txt -p yaml --offsets

# TOML (requires python3 + tomllib/tomli)
cargo run -- examples/inputs/mixed_toml.toml -p toml --offsets

# R (requires Rscript)
cargo run -- examples/inputs/mixed_r.R -p r --offsets

# Quarto (requires quarto; best-effort render check)
cargo run -- examples/inputs/mixed_quarto.qmd -p quarto --offsets

# PowerShell (requires pwsh)
cargo run -- --text $'Write-Output "hi"\nif ($true) { Write-Output "ok" }' -p powershell --offsets

# Custom parser via --cmd (candidate is passed on stdin; exit 0 = parses)
cargo run -- --text $'a12b345c' --cmd "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'" --offsets

# Control parallel parse checks (default uses all cores)
cargo run -- examples/inputs/mixed_bash.txt -p bash --offsets --threads 2
```

## 3) Run library examples (Rust)

```bash
cargo run --example custom_checker
cargo run --example python_checker
cargo run --example javascript_checker
cargo run --example command_checker
cargo run --example config
```

- `custom_checker`: uses a closure (`FnChecker`) to accept digit-only substrings.
- `python_checker`: uses `PythonChecker` (in-process RustPython) to find maximal Python code fragments with static "would-run" heuristics (no execution).
- `javascript_checker`: uses `JavaScriptChecker` (powered by Oxc) to find maximal JavaScript-accepted fragments in-process.
- `command_checker`: uses an external command checker (`CommandChecker::bash()`) to show subprocess-based checking.
- `config`: shows `FinderConfig` options (`min_len`, `ignore_whitespace_only`) and the parallel API.

## Sample inputs

See `examples/inputs/` for small mixed valid/invalid files used by the demos.
