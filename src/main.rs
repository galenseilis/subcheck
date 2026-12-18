use anyhow::{Context, Result};
use clap::{Parser as ClapParser, ValueEnum};
use std::path::PathBuf;
use subcheck::{
    CommandParser, FinderConfig, FnParser, JavaScriptParser, Parser, PythonCodeParser,
    PythonCompileParser, PythonParser, PythonWouldRunParser, TempFileCommandParser,
    default_thread_count, find_maximal_substrings_parallel_with_config, parse_command_spec,
    read_input,
};

#[derive(ClapParser, Debug)]
#[command(name = "subcheck")]
#[command(about = "Find maximal-length substrings that parse according to a given parser")]
struct Cli {
    /// Input file to scan. Use '-' to read from stdin.
    #[arg(value_name = "FILE", conflicts_with = "text")]
    input: Option<PathBuf>,

    /// Input string to scan directly (instead of a file/stdin).
    #[arg(long, short = 't', conflicts_with = "input")]
    text: Option<String>,

    /// Built-in parser to use.
    #[arg(long, short = 'p', value_enum, default_value_t = BuiltinParser::Bash)]
    parser: BuiltinParser,

    /// External parser command. The candidate substring is sent to stdin; exit 0 = parse success.
    /// Example: --cmd "bash -n /dev/stdin" or --cmd "python3 -c 'import json,sys; json.load(sys.stdin)'"
    #[arg(long)]
    cmd: Option<String>,

    /// Minimum match length in bytes.
    #[arg(long, default_value_t = 1)]
    min_len: usize,

    /// Ignore matches that are only whitespace.
    #[arg(long)]
    ignore_whitespace_only: bool,

    /// Output format.
    #[arg(long, short = 'f', value_enum, default_value_t = OutputFormat::Text)]
    format: OutputFormat,

    /// Print byte offsets as "start:end:text" (text format only).
    #[arg(long)]
    offsets: bool,

    /// Number of worker threads for parse checks. Default: all available cores.
    #[arg(long, short = 'j', value_name = "N")]
    threads: Option<usize>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BuiltinParser {
    /// Bash syntax check via `bash -n /dev/stdin`
    Bash,
    /// Sh syntax check via `sh -n /dev/stdin`
    Sh,
    /// Python module AST parse (syntax/grammar only; RustPython parser, in-process, no execution)
    #[value(name = "python-ast", alias = "python")]
    PythonAst,
    /// Python exec-mode bytecode compile (RustPython compiler; catches compile/scope errors, no execution)
    #[value(name = "python-bytecode-compile", alias = "python-compile")]
    PythonBytecodeCompile,
    /// Python AST fragment filter (accepts script-like statements; rejects bare/prose top-level expressions)
    #[value(name = "python-script-ast", alias = "python-code")]
    PythonScriptAst,
    /// Python static exec heuristic (compile + AST filters + no obvious undefined module-scope names; no execution)
    #[value(name = "python-static-exec", alias = "python-would-run")]
    PythonStaticExec,
    /// JavaScript syntax check via Oxc (in-process Rust; no Node.js required)
    #[value(name = "javascript")]
    JavaScript,
    /// PowerShell syntax check via `pwsh` (PowerShell 7+). Uses PSParser::Tokenize.
    Powershell,
    /// C syntax check via `gcc -x c -fsyntax-only -` (requires gcc)
    C,
    /// C++ syntax check via `g++ -x c++ -fsyntax-only -` (requires g++)
    #[value(name = "cpp", alias = "c++")]
    Cpp,
    /// Rust syntax check via `rustc` on a temp file (compiled as a library crate).
    Rust,
    /// Markdown: accepts any UTF-8 text without NUL bytes (CommonMark is permissive; use --cmd for stricter parsing).
    Markdown,
    /// YAML syntax check via `python3` + PyYAML (`yaml.safe_load`). Requires PyYAML.
    Yaml,
    /// TOML syntax check via Python (`tomllib` on 3.11+, fallback to `tomli`).
    Toml,
    /// R syntax check via `Rscript` (`parse(text=...)`). Requires R.
    R,
    /// Quarto document check via `quarto render --to markdown` on a temp .qmd file. Requires Quarto.
    Quarto,
    /// JSON (RFC 8259-style) structural validation
    Json,
    /// A single line with no newlines/NUL bytes (simple demo parser)
    Line,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OutputFormat {
    /// One match per line
    Text,
    /// JSON array of objects {start,end,text}
    Json,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let input = if let Some(text) = cli.text {
        text
    } else {
        let input_path = cli.input.unwrap_or_else(|| PathBuf::from("-"));
        read_input(&input_path)
            .with_context(|| format!("reading input {}", input_path.display()))?
    };

    let parser: Box<dyn Parser + Sync> = if let Some(cmd) = &cli.cmd {
        Box::new(parse_command_spec(cmd).context("parsing --cmd")?)
    } else {
        match cli.parser {
            BuiltinParser::Bash => Box::new(CommandParser::bash()),
            BuiltinParser::Sh => Box::new(CommandParser::sh()),
            BuiltinParser::PythonAst => Box::new(PythonParser),
            BuiltinParser::PythonBytecodeCompile => Box::new(PythonCompileParser),
            BuiltinParser::PythonScriptAst => Box::new(PythonCodeParser),
            BuiltinParser::PythonStaticExec => Box::new(PythonWouldRunParser),
            BuiltinParser::JavaScript => Box::new(JavaScriptParser),
            BuiltinParser::Powershell => Box::new(CommandParser::powershell()),
            BuiltinParser::C => Box::new(CommandParser::c()),
            BuiltinParser::Cpp => Box::new(CommandParser::cpp()),
            BuiltinParser::Rust => Box::new(TempFileCommandParser::rust()),
            BuiltinParser::Markdown => Box::new(FnParser::new("markdown", |s: &str| {
                // CommonMark accepts essentially any UTF-8 text as a valid document.
                // We only reject NUL bytes. For stricter validation, use --cmd.
                !s.is_empty() && !s.contains('\0')
            })),
            BuiltinParser::Yaml => Box::new(CommandParser::yaml()),
            BuiltinParser::Toml => Box::new(CommandParser::toml()),
            BuiltinParser::R => Box::new(CommandParser::r()),
            BuiltinParser::Quarto => Box::new(TempFileCommandParser::quarto()),
            BuiltinParser::Json => Box::new(FnParser::new("json", |s: &str| json_valid(s))),
            BuiltinParser::Line => Box::new(FnParser::new("line", |s: &str| {
                !s.is_empty() && !s.contains('\0') && !s.contains('\n')
            })),
        }
    };

    let config = FinderConfig {
        min_len: cli.min_len,
        ignore_whitespace_only: cli.ignore_whitespace_only,
    };

    let threads = cli.threads.unwrap_or_else(default_thread_count);
    let matches =
        find_maximal_substrings_parallel_with_config(parser.as_ref(), &input, &config, threads);

    match cli.format {
        OutputFormat::Text => {
            for m in &matches {
                if cli.offsets {
                    let escaped = escape_text(&m.text);
                    println!("{}:{}:{}", m.start(), m.end(), escaped);
                } else {
                    print!("{}", m.text);
                    if !m.text.ends_with('\n') {
                        println!();
                    }
                }
            }
        }
        OutputFormat::Json => {
            print_json(&matches)?;
        }
    }

    Ok(())
}

fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn print_json(matches: &[subcheck::Match]) -> Result<()> {
    print!("[");
    for (i, m) in matches.iter().enumerate() {
        if i > 0 {
            print!(",");
        }
        print!(
            "{{\"start\":{},\"end\":{},\"text\":{}}}",
            m.start(),
            m.end(),
            json_string(&m.text)
        );
    }
    println!("]");
    Ok(())
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Minimal JSON validator (accepts any valid JSON value).
fn json_valid(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    fn skip_ws(bytes: &[u8], i: &mut usize) {
        while *i < bytes.len() && matches!(bytes[*i], b' ' | b'\n' | b'\r' | b'\t') {
            *i += 1;
        }
    }
    fn parse_value(bytes: &[u8], i: &mut usize) -> bool {
        skip_ws(bytes, i);
        if *i >= bytes.len() {
            return false;
        }
        match bytes[*i] {
            b'"' => parse_string(bytes, i),
            b'{' => parse_object(bytes, i),
            b'[' => parse_array(bytes, i),
            b't' => parse_literal(bytes, i, b"true"),
            b'f' => parse_literal(bytes, i, b"false"),
            b'n' => parse_literal(bytes, i, b"null"),
            b'-' | b'0'..=b'9' => parse_number(bytes, i),
            _ => false,
        }
    }
    fn parse_literal(bytes: &[u8], i: &mut usize, lit: &[u8]) -> bool {
        if bytes[*i..].starts_with(lit) {
            *i += lit.len();
            true
        } else {
            false
        }
    }
    fn parse_string(bytes: &[u8], i: &mut usize) -> bool {
        if *i >= bytes.len() || bytes[*i] != b'"' {
            return false;
        }
        *i += 1;
        while *i < bytes.len() {
            match bytes[*i] {
                b'"' => {
                    *i += 1;
                    return true;
                }
                b'\\' => {
                    *i += 1;
                    if *i >= bytes.len() {
                        return false;
                    }
                    match bytes[*i] {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                            *i += 1;
                        }
                        b'u' => {
                            *i += 1;
                            for _ in 0..4 {
                                if *i >= bytes.len() || !bytes[*i].is_ascii_hexdigit() {
                                    return false;
                                }
                                *i += 1;
                            }
                        }
                        _ => return false,
                    }
                }
                c if c < 0x20 => return false,
                _ => {
                    *i += 1;
                }
            }
        }
        false
    }
    fn parse_number(bytes: &[u8], i: &mut usize) -> bool {
        let start = *i;
        if *i < bytes.len() && bytes[*i] == b'-' {
            *i += 1;
        }
        if *i >= bytes.len() {
            return false;
        }
        if bytes[*i] == b'0' {
            *i += 1;
        } else if bytes[*i].is_ascii_digit() {
            while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                *i += 1;
            }
        } else {
            return false;
        }
        if *i < bytes.len() && bytes[*i] == b'.' {
            *i += 1;
            if *i >= bytes.len() || !bytes[*i].is_ascii_digit() {
                return false;
            }
            while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                *i += 1;
            }
        }
        if *i < bytes.len() && (bytes[*i] == b'e' || bytes[*i] == b'E') {
            *i += 1;
            if *i < bytes.len() && (bytes[*i] == b'+' || bytes[*i] == b'-') {
                *i += 1;
            }
            if *i >= bytes.len() || !bytes[*i].is_ascii_digit() {
                return false;
            }
            while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                *i += 1;
            }
        }
        *i > start
    }
    fn parse_array(bytes: &[u8], i: &mut usize) -> bool {
        if *i >= bytes.len() || bytes[*i] != b'[' {
            return false;
        }
        *i += 1;
        skip_ws(bytes, i);
        if *i < bytes.len() && bytes[*i] == b']' {
            *i += 1;
            return true;
        }
        loop {
            if !parse_value(bytes, i) {
                return false;
            }
            skip_ws(bytes, i);
            if *i >= bytes.len() {
                return false;
            }
            if bytes[*i] == b',' {
                *i += 1;
                continue;
            }
            if bytes[*i] == b']' {
                *i += 1;
                return true;
            }
            return false;
        }
    }
    fn parse_object(bytes: &[u8], i: &mut usize) -> bool {
        if *i >= bytes.len() || bytes[*i] != b'{' {
            return false;
        }
        *i += 1;
        skip_ws(bytes, i);
        if *i < bytes.len() && bytes[*i] == b'}' {
            *i += 1;
            return true;
        }
        loop {
            skip_ws(bytes, i);
            if !parse_string(bytes, i) {
                return false;
            }
            skip_ws(bytes, i);
            if *i >= bytes.len() || bytes[*i] != b':' {
                return false;
            }
            *i += 1;
            if !parse_value(bytes, i) {
                return false;
            }
            skip_ws(bytes, i);
            if *i >= bytes.len() {
                return false;
            }
            if bytes[*i] == b',' {
                *i += 1;
                continue;
            }
            if bytes[*i] == b'}' {
                *i += 1;
                return true;
            }
            return false;
        }
    }

    if !parse_value(bytes, &mut i) {
        return false;
    }
    skip_ws(bytes, &mut i);
    i == bytes.len()
}
