use subcheck::{CommandChecker, Checker, find_maximal_substrings};

fn main() {
    // This example demonstrates an external/subprocess parser.
    // It uses `bash -n` and requires `bash` on PATH.
    let checker = CommandChecker::bash();

    let input = r#"echo "start"
if then fi
echo "end"
"#;

    let matches = find_maximal_substrings(&checker, input);
    println!("Parser: {}", checker.name());
    for m in matches {
        println!("--- {}..{} ---", m.start(), m.end());
        println!("{}", m.text);
    }
}
