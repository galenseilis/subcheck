use subcheck::{Parser, PythonCompileParser, PythonParser, find_maximal_substrings};

fn main() {
    // Syntax parsing accepts `return` at module level, but compilation does not.
    let source = "x = 1\nreturn x\n";

    let syntax = find_maximal_substrings(&PythonParser, source);
    let compiled = find_maximal_substrings(&PythonCompileParser, source);

    println!("{}: {} match(es)", PythonParser.name(), syntax.len());
    for m in syntax {
        println!("  {:?}", m.text);
    }

    println!(
        "{}: {} match(es)",
        PythonCompileParser.name(),
        compiled.len()
    );
    for m in compiled {
        println!("  {:?}", m.text);
    }
}
