use subcheck::{Parser, PythonParser, find_maximal_substrings};

fn main() {
    // The built-in Python parser is implemented in Rust via `rustpython-parser`.
    // It parses in-process, so it does not spawn `python3` for each candidate.
    let parser = PythonParser;

    let input = r#"
def good():
    return 1

def broken(
    return 2

x = 10
"#;

    let matches = find_maximal_substrings(&parser, input);
    println!("Parser: {}", parser.name());
    for m in matches {
        println!("--- {}..{} ---", m.start(), m.end());
        println!("{}", m.text);
    }
}
