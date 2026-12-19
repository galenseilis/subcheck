use subcheck::{Checker, PythonChecker, find_maximal_substrings};

fn main() {
    // Built-in Python checker is in-process (RustPython) and static (no execution).
    // It accepts code that compiles and passes conservative "would-run" heuristics.
    let checker = PythonChecker;

    let input = r#"
def good():
    return 1

python
print(undeclared_name)
x = 10
"#;

    let matches = find_maximal_substrings(&checker, input);
    println!("Checker: {}", checker.name());
    for m in matches {
        println!("--- {}..{} ---", m.start(), m.end());
        println!("{}", m.text);
    }
}
