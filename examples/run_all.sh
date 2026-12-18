#!/usr/bin/env bash
set -euo pipefail

# Run from anywhere
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

run() {
  echo
  echo "== subcheck $* =="
  cargo run --quiet -- "$@"
}

run_maybe() {
  echo
  echo "== subcheck $* =="
  if ! cargo run --quiet -- "$@"; then
    echo "(command failed; tool may be missing)"
  fi
}

echo "Building/running examples with: cargo run --quiet --"
echo "(Some parsers require external tools: python3/PyYAML/tomli for YAML/TOML/custom cmd, Rscript, pwsh, rustc, quarto)"
echo "(The built-in Python, Python-compile, and JavaScript parsers are in-process Rust and do not require Python or Node.js.)"

run --text 'echo hello; if then fi; echo ok' -p bash --offsets
run examples/inputs/mixed_bash.txt -p bash --offsets
run examples/inputs/mixed_bash.txt -p bash --offsets --threads 2

# Python built-in parser now uses rustpython-parser in-process (no python3 process).
run examples/inputs/mixed_python.txt -p python-ast --offsets
run --text $'import os\n\nBROKEN(' -p python-ast --offsets

# Python compile check also runs in-process, but rejects module-level return/break.
run examples/inputs/mixed_python_compile.py -p python-bytecode-compile --offsets
run --text $'return 1\n' -p python-bytecode-compile --offsets
run --text $'python\nimport time\nprint(time.time())\n' -p python-script-ast --offsets
run --text $'python\nimport time\nprint(time.time())\n' -p python-static-exec --offsets

# JavaScript built-in parser uses Oxc in-process (no node process).
run examples/inputs/mixed_javascript.js -p javascript --offsets
run --text $'const ok = 1;\n\nconst = ;\n' -p javascript --offsets

run examples/inputs/mixed_rust.rs -p rust --offsets

run examples/inputs/mixed_json.txt -p json --offsets
run --text $'# Hello\n\nThis is *markdown*.\n' -p markdown --offsets
run examples/inputs/mixed_markdown.md -p markdown --offsets

# YAML, TOML, R, and Quarto depend on external tools.
run_maybe examples/inputs/mixed_yaml.txt -p yaml --offsets
run_maybe examples/inputs/mixed_toml.toml -p toml --offsets
if command -v Rscript >/dev/null 2>&1; then
  run examples/inputs/mixed_r.R -p r --offsets
else
  echo
  echo "== r (skipped: Rscript not installed) =="
fi
# Quarto parsing renders every candidate with `quarto render`, so keep it opt-in.
if [ "${SUBCHECK_RUN_QUARTO_DEMO:-0}" = "1" ]; then
  run_maybe examples/inputs/mixed_quarto.qmd -p quarto --offsets
else
  echo
  echo "== quarto (skipped by default; set SUBCHECK_RUN_QUARTO_DEMO=1 to run) =="
fi

# PowerShell example (only if pwsh is installed)
if command -v pwsh >/dev/null 2>&1; then
  run --text $'Write-Output "hi"\nif ($true) { Write-Output "ok" }' -p powershell --offsets
else
  echo
  echo "== powershell (skipped: pwsh not installed) =="
fi

# Custom parser example: only accept lines made of digits
run --text $'a12b345c' --cmd "python3 -c 'import sys; s=sys.stdin.read(); sys.exit(0 if s.isdigit() and s!=\"\" else 1)'" --offsets
