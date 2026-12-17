use subparse::{
    CommandParser, FinderConfig, FnParser, MarkdownParser, Parser, PythonParser,
    default_thread_count, find_maximal_substrings, find_maximal_substrings_parallel,
    find_maximal_substrings_parallel_with_config, find_maximal_substrings_with_config,
    parse_command_spec,
};

#[test]
fn fn_parser_basic() {
    let p = FnParser::new("digits", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
    });
    let ms = find_maximal_substrings(&p, "a12b345c");
    let got: Vec<(usize, usize, &str)> = ms
        .iter()
        .map(|m| (m.start(), m.end(), m.text.as_str()))
        .collect();
    assert_eq!(got, vec![(1, 3, "12"), (4, 7, "345")]);
}

#[test]
fn respects_min_len() {
    let p = FnParser::new("digits", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
    });
    let cfg = FinderConfig {
        min_len: 3,
        ignore_whitespace_only: false,
    };
    let ms = find_maximal_substrings_with_config(&p, "a12b345c", &cfg);
    let got: Vec<&str> = ms.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(got, vec!["345"]);
}

#[test]
fn ignores_whitespace_only_matches() {
    let p = FnParser::new("ws-or-word", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_alphabetic() || c.is_whitespace())
    });
    let cfg = FinderConfig {
        min_len: 1,
        ignore_whitespace_only: true,
    };
    let ms = find_maximal_substrings_with_config(&p, "  hi  there  ", &cfg);
    // The whole string is parseable and maximal.
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].text, "  hi  there  ");
}

#[test]
fn markdown_parser_is_permissive() {
    let p = MarkdownParser;
    assert!(p.parse("# hi"));
    assert!(!p.parse(""));
    assert!(!p.parse("a\0b"));
}

#[test]
fn python_parser_uses_rust_parser() {
    let p = PythonParser;
    assert_eq!(p.name(), "python");
    assert!(p.parse("x = 1\n"));
    assert!(p.parse("def ok():\n    return 1\n"));
    assert!(p.parse("# comment only\n"));
    assert!(!p.parse("def broken(\n"));
    assert!(!p.parse("if True\n    pass\n"));
}

#[test]
fn python_parser_finder_returns_whole_valid_program() {
    let input = "x = 1\nprint(x)\n";
    let ms = find_maximal_substrings(&PythonParser, input);
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].text, input);
    assert_eq!(ms[0].range, 0..input.len());
}

#[test]
fn python_parser_parallel_matches_sequential() {
    let input = "x = 1\nprint(x)\n";
    let seq = find_maximal_substrings(&PythonParser, input);
    let par = find_maximal_substrings_parallel(&PythonParser, input, 2);
    assert_eq!(par, seq);
}

#[test]
fn parse_command_spec_splits_quotes() {
    let p = parse_command_spec("python3 -c 'import sys; print(1)'").unwrap();
    assert_eq!(p.program(), "python3");
    assert_eq!(
        p.args(),
        &["-c".to_string(), "import sys; print(1)".to_string()]
    );
}

#[test]
fn command_parser_executes_stdin_command() {
    // Uses python3 which is available in this environment.
    let p = CommandParser::new(
        "python3".to_string(),
        vec![
            "-c".into(),
            "import sys; s=sys.stdin.read(); sys.exit(0 if s=='ok' else 1)".into(),
        ],
    );
    assert!(p.parse("ok"));
    assert!(!p.parse("nope"));
}

#[test]
fn command_parser_toml_constructor_smoke_when_available() {
    let has_py = std::process::Command::new("sh")
        .args(["-c", "command -v python3 >/dev/null 2>&1 && python3 -c 'import sys; sys.exit(0 if sys.version_info >= (3,11) else 1)' >/dev/null 2>&1 || python3 -c 'import tomli' >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_py {
        eprintln!("skipping TOML constructor smoke test (no Python TOML parser available)");
        return;
    }
    let p = CommandParser::toml();
    assert!(p.parse("title = \"demo\"\n"));
    assert!(!p.parse("[broken\n"));
}

#[test]
fn command_parser_r_constructor_smoke_when_available() {
    let has_r = std::process::Command::new("sh")
        .args(["-c", "command -v Rscript >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_r {
        eprintln!("skipping R constructor smoke test (Rscript not installed)");
        return;
    }
    let p = CommandParser::r();
    assert!(p.parse("x <- 1 + 2\n"));
    assert!(!p.parse("x <- (\n"));
}

#[test]
fn unicode_boundaries_are_respected() {
    // Parser accepts strings that are exactly one unicode scalar value 'é' or '🙂' or ascii letters.
    let p = FnParser::new("char", |s: &str| {
        s == "é" || s == "🙂" || s.chars().all(|c| c.is_ascii_alphabetic())
    });
    let input = "aé🙂b";
    let ms = find_maximal_substrings(&p, input);
    let got: Vec<&str> = ms.iter().map(|m| m.text.as_str()).collect();
    // "a", "é", "🙂", "b" are all parseable but adjacent letters don't combine except ascii letters; maximal are "a","é","🙂","b"
    assert_eq!(got, vec!["a", "é", "🙂", "b"]);
}

#[test]
fn empty_input_returns_no_matches() {
    let p = FnParser::new("any", |_s: &str| true);
    let ms = find_maximal_substrings(&p, "");
    assert!(ms.is_empty());
}

#[test]
fn parallel_api_matches_sequential() {
    let p = FnParser::new("digits", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
    });
    let input = "a12b345c";
    let seq = find_maximal_substrings(&p, input);
    for threads in [1, 2, 0] {
        let par = find_maximal_substrings_parallel(&p, input, threads);
        assert_eq!(par, seq, "threads={threads}");
    }
}

#[test]
fn parallel_api_respects_config() {
    let p = FnParser::new("digits", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
    });
    let cfg = FinderConfig {
        min_len: 3,
        ignore_whitespace_only: false,
    };
    let seq = find_maximal_substrings_with_config(&p, "a12b345c", &cfg);
    let par = find_maximal_substrings_parallel_with_config(&p, "a12b345c", &cfg, 2);
    assert_eq!(par, seq);
}

#[test]
fn default_thread_count_is_at_least_one() {
    assert!(default_thread_count() >= 1);
}
