use anyhow::{Context, Result};
use clap::{Parser as ClapParser, ValueEnum};
use std::path::PathBuf;
use subcheck::{
    CommandChecker, FinderConfig, FnChecker, JavaScriptChecker, Checker, TempFileCommandChecker,
    default_thread_count, find_maximal_substrings_parallel_with_config, parse_command_spec,
    read_input,
};

#[derive(ClapParser, Debug)]
#[command(name = "subcheck")]
#[command(about = "Find maximal-length substrings that are accepted by a checker")]
struct Cli {
    /// Input file to scan. Use '-' to read from stdin.
    #[arg(value_name = "FILE", conflicts_with = "text")]
    input: Option<PathBuf>,

    /// Input string to scan directly (instead of a file/stdin).
    #[arg(long, short = 't', conflicts_with = "input")]
    text: Option<String>,

    /// Built-in checker to use.
    #[arg(long = "checker", short = 'p', visible_alias = "parser", value_enum, default_value_t = BuiltinChecker::Bash)]
    checker: BuiltinChecker,

    /// External checker command. The candidate substring is sent to stdin; exit 0 = accepted.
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

    /// Number of worker threads for checks. Default: all available cores.
    #[arg(long, short = 'j', value_name = "N")]
    threads: Option<usize>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BuiltinChecker {
    /// Bash static syntax check (`bash -n /dev/stdin`)
    Bash,
    /// Sh static syntax check (`sh -n /dev/stdin`)
    Sh,
    /// Python static check: compile + AST/script filters + no obvious undefined module-scope names (no execution)
    #[value(name = "python")]
    Python,
    /// JavaScript static syntax check (Oxc parser, in-process)
    #[value(name = "javascript")]
    JavaScript,
    /// PowerShell static syntax check (PSParser tokenization, no execution)
    Powershell,
    /// C static syntax check (`gcc -x c -fsyntax-only -`)
    C,
    /// C++ static syntax check (`g++ -x c++ -fsyntax-only -`)
    #[value(name = "cpp", alias = "c++")]
    Cpp,
    /// Rust static syntax/type-check pass (`rustc --crate-type lib` on temp file)
    Rust,
    /// Markdown structural check (UTF-8 text without NUL bytes; permissive by format nature)
    Markdown,
    /// YAML static parse check (`python3` + PyYAML `safe_load`)
    Yaml,
    /// TOML static parse check (`python3` + `tomllib`/`tomli`)
    Toml,
    /// R static parse check (`Rscript parse(text=...)`)
    R,
    /// Quarto static render/parse check (`quarto render --to markdown` on temp file)
    Quarto,
    /// JSON structural validity check
    Json,
    /// Plain single-line text check (no NUL/newline)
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

    let checker: Box<dyn Checker + Sync> = if let Some(cmd) = &cli.cmd {
        Box::new(parse_command_spec(cmd).context("parsing --cmd")?)
    } else {
        match cli.checker {
            BuiltinChecker::Bash => Box::new(CommandChecker::bash()),
            BuiltinChecker::Sh => Box::new(CommandChecker::sh()),
            BuiltinChecker::Python => Box::new(subcheck::PythonChecker),
            BuiltinChecker::JavaScript => Box::new(JavaScriptChecker),
            BuiltinChecker::Powershell => Box::new(CommandChecker::powershell()),
            BuiltinChecker::C => Box::new(CommandChecker::c()),
            BuiltinChecker::Cpp => Box::new(CommandChecker::cpp()),
            BuiltinChecker::Rust => Box::new(TempFileCommandChecker::rust()),
            BuiltinChecker::Markdown => Box::new(FnChecker::new("markdown", |s: &str| {
                // CommonMark accepts essentially any UTF-8 text as a valid document.
                // We only reject NUL bytes. For stricter validation, use --cmd.
                !s.is_empty() && !s.contains('\0')
            })),
            BuiltinChecker::Yaml => Box::new(CommandChecker::yaml()),
            BuiltinChecker::Toml => Box::new(CommandChecker::toml()),
            BuiltinChecker::R => Box::new(CommandChecker::r()),
            BuiltinChecker::Quarto => Box::new(TempFileCommandChecker::quarto()),
            BuiltinChecker::Json => Box::new(FnChecker::new("json", |s: &str| json_valid(s))),
            BuiltinChecker::Line => Box::new(FnChecker::new("line", |s: &str| {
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
        find_maximal_substrings_parallel_with_config(checker.as_ref(), &input, &config, threads);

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
