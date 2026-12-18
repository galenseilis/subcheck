use subcheck::{CommandParser, Parser, find_maximal_substrings};

fn main() {
    // This example demonstrates an external/subprocess parser.
    // It uses `bash -n` and requires `bash` on PATH.
    let parser = CommandParser::bash();

    let input = r#"echo "start"
if then fi
echo "end"
"#;

    let matches = find_maximal_substrings(&parser, input);
    println!("Parser: {}", parser.name());
    for m in matches {
        println!("--- {}..{} ---", m.start(), m.end());
        println!("{}", m.text);
    }
}
