use subparse::{FinderConfig, FnParser, find_maximal_substrings_with_config};

fn main() {
    // Accept alphabetic words (including spaces) so the whole phrase is parseable,
    // but ignore whitespace-only matches and require at least 2 bytes.
    let parser = FnParser::new("words", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_alphabetic() || c == ' ')
    });

    let input = "  hello world  --  rust  ";
    let config = FinderConfig {
        min_len: 2,
        ignore_whitespace_only: true,
    };

    for m in find_maximal_substrings_with_config(&parser, input, &config) {
        println!("{:?} @ {}..{}", m.text, m.start(), m.end());
    }
}
