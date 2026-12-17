use subparse::{CommandParser, Parser, find_maximal_substrings};

fn main() {
    // This example uses Python's AST parser via an external command.
    // Requires `python3` on PATH.
    let parser = CommandParser::python();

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
