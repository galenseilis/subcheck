use subcheck::{JavaScriptChecker, Checker, find_maximal_substrings};

fn main() {
    // The built-in JavaScript parser is implemented in Rust via Oxc.
    // It parses in-process, so it does not spawn Node.js for each candidate.
    let checker = JavaScriptChecker;

    let input = r#"
const good = 42;

const = ;

function add(a, b) {
  return a + b;
}
"#;

    let matches = find_maximal_substrings(&checker, input);
    println!("Parser: {}", checker.name());
    for m in matches {
        println!("--- {}..{} ---", m.start(), m.end());
        println!("{}", m.text);
    }
}
