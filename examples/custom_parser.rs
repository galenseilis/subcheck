use subcheck::{FnChecker, find_maximal_substrings};

fn main() {
    // A tiny custom checker: accepts only non-empty ASCII-digit strings.
    let digits = FnChecker::new("digits", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
    });

    let input = "a12b345c6";
    let matches = find_maximal_substrings(&digits, input);

    for m in matches {
        println!("{}..{} => {}", m.start(), m.end(), m.text);
    }
}
