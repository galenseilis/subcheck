use subcheck::{FinderConfig, FnChecker, find_maximal_substrings_parallel_with_config};

fn main() {
    // Accept alphabetic words (including spaces) so the whole phrase is parseable,
    // but ignore whitespace-only matches and require at least 2 bytes.
    let checker = FnChecker::new("words", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_alphabetic() || c == ' ')
    });

    let input = "  hello world  --  rust  ";
    let config = FinderConfig {
        min_len: 2,
        ignore_whitespace_only: true,
    };

    // Use 2 worker threads; pass 0 to use all available cores.
    for m in find_maximal_substrings_parallel_with_config(&checker, input, &config, 2) {
        println!("{:?} @ {}..{}", m.text, m.start(), m.end());
    }
}
