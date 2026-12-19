use subcheck::{
    FinderConfig, FnChecker, Match, Checker, find_maximal_substrings,
    find_maximal_substrings_with_config,
};

fn assert_invariants<C: Checker + ?Sized>(
    checker: &C,
    input: &str,
    cfg: &FinderConfig,
    ms: &[Match],
) {
    // basic well-formedness
    for m in ms {
        assert!(m.start() <= m.end(), "invalid range: {:?}", m.range);
        assert!(input.is_char_boundary(m.start()));
        assert!(input.is_char_boundary(m.end()));
        assert_eq!(&input[m.range.clone()], m.text.as_str());
        assert!(m.text.len() >= cfg.min_len);
        if cfg.ignore_whitespace_only {
            assert!(
                !m.text.trim().is_empty(),
                "whitespace-only match leaked: {:?}",
                m
            );
        }
        assert!(
            checker.check(&m.text),
            "returned match does not parse: {:?}",
            m
        );
    }

    // sorted + unique
    for w in ms.windows(2) {
        assert!(
            (w[0].start(), w[0].end()) < (w[1].start(), w[1].end()),
            "not strictly sorted/deduped: {:?}",
            ms
        );
    }

    // maximality among returned
    for (i, a) in ms.iter().enumerate() {
        for (j, b) in ms.iter().enumerate() {
            if i == j {
                continue;
            }
            let contained = b.start() <= a.start() && a.end() <= b.end();
            let proper = contained && (b.start() != a.start() || b.end() != a.end());
            assert!(!proper, "match {a:?} is contained by {b:?}");
        }
    }

    // completeness: every parseable char-boundary substring is contained in some returned maximal
    let boundaries: Vec<usize> = input
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(input.len()))
        .collect();
    for (si, &s) in boundaries.iter().enumerate() {
        for &e in boundaries.iter().skip(si + 1) {
            let slice = &input[s..e];
            if slice.len() < cfg.min_len {
                continue;
            }
            if cfg.ignore_whitespace_only && slice.trim().is_empty() {
                continue;
            }
            if checker.check(slice) {
                let covered = ms.iter().any(|m| m.start() <= s && e <= m.end());
                assert!(
                    covered,
                    "parseable substring {:?} at {}..{} not covered by any maximal match {:?}",
                    slice, s, e, ms
                );
                // and if it's exactly maximal by containment among parseables, it should be present
                let is_maximal = !boundaries.iter().enumerate().any(|(osi, &os)| {
                    boundaries.iter().skip(osi + 1).any(|&oe| {
                        let contains = os <= s && e <= oe;
                        let proper = contains && (os != s || oe != e);
                        if !proper {
                            return false;
                        }
                        let oslice = &input[os..oe];
                        if oslice.len() < cfg.min_len {
                            return false;
                        }
                        if cfg.ignore_whitespace_only && oslice.trim().is_empty() {
                            return false;
                        }
                        checker.check(oslice)
                    })
                });
                if is_maximal {
                    assert!(
                        ms.iter().any(|m| m.start() == s && m.end() == e),
                        "maximal parseable {:?} at {}..{} missing from {:?}",
                        slice,
                        s,
                        e,
                        ms
                    );
                }
            }
        }
    }
}

#[derive(Clone)]
struct DigitsParser;
impl Checker for DigitsParser {
    fn check(&self, input: &str) -> bool {
        !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit())
    }
    fn name(&self) -> &str {
        "digits"
    }
}

#[derive(Clone)]
struct BalancedParenParser;
impl Checker for BalancedParenParser {
    fn check(&self, input: &str) -> bool {
        if input.is_empty() {
            return false;
        }
        let mut depth: i32 = 0;
        for b in input.bytes() {
            match b {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth < 0 {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        depth == 0
    }
}

#[test]
fn empty_input_has_no_matches() {
    let p = DigitsParser;
    let cfg = FinderConfig::default();
    let ms = find_maximal_substrings(&p, "");
    assert!(ms.is_empty());
    assert_invariants(&p, "", &cfg, &ms);
}

#[test]
fn no_parseable_substrings() {
    let p = DigitsParser;
    let cfg = FinderConfig::default();
    let input = "abc";
    let ms = find_maximal_substrings(&p, input);
    assert!(ms.is_empty());
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn whole_input_parseable() {
    let p = DigitsParser;
    let cfg = FinderConfig::default();
    let input = "12345";
    let ms = find_maximal_substrings(&p, input);
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].text, "12345");
    assert_eq!(ms[0].range, 0..5);
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn adjacent_and_separated_matches() {
    let p = DigitsParser;
    let cfg = FinderConfig::default();
    let input = "12a345b6";
    let ms = find_maximal_substrings(&p, input);
    let got: Vec<(usize, usize, &str)> = ms
        .iter()
        .map(|m| (m.start(), m.end(), m.text.as_str()))
        .collect();
    assert_eq!(got, vec![(0, 2, "12"), (3, 6, "345"), (7, 8, "6")]);
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn overlapping_maximal_regions() {
    let p = FnChecker::new("ab-or-bc", |s: &str| s == "ab" || s == "bc");
    let cfg = FinderConfig::default();
    let input = "abc";
    let ms = find_maximal_substrings(&p, input);
    let got: Vec<(usize, usize, &str)> = ms
        .iter()
        .map(|m| (m.start(), m.end(), m.text.as_str()))
        .collect();
    assert_eq!(got, vec![(0, 2, "ab"), (1, 3, "bc")]);
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn nested_parseables_only_maximal_returned() {
    let p = BalancedParenParser;
    let cfg = FinderConfig::default();
    let input = "(())";
    let ms = find_maximal_substrings(&p, input);
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].text, "(())");
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn unicode_char_boundaries() {
    // "é" is 2 bytes in UTF-8; parser accepts ASCII letters only, so it splits around é.
    let p = FnChecker::new("ascii-alpha", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic())
    });
    let cfg = FinderConfig::default();
    let input = "aébc";
    let ms = find_maximal_substrings(&p, input);
    let got: Vec<(usize, usize, &str)> = ms
        .iter()
        .map(|m| (m.start(), m.end(), m.text.as_str()))
        .collect();
    assert_eq!(got, vec![(0, 1, "a"), (3, 5, "bc")]);
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn unicode_multibyte_parseable() {
    let p = FnChecker::new("cjk-or-ascii", |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c == '你' || c == '好' || c.is_ascii_alphabetic())
    });
    let cfg = FinderConfig::default();
    let input = "a你好b";
    let ms = find_maximal_substrings(&p, input);
    let got: Vec<&str> = ms.iter().map(|m| m.text.as_str()).collect();
    // "a你好b" is fully parseable
    assert_eq!(got, vec!["a你好b"]);
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn min_len_filters_small_matches() {
    let p = DigitsParser;
    let cfg = FinderConfig {
        min_len: 2,
        ignore_whitespace_only: false,
    };
    let input = "1a23b456";
    let ms = find_maximal_substrings_with_config(&p, input, &cfg);
    let got: Vec<&str> = ms.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(got, vec!["23", "456"]);
    assert_invariants(&p, input, &cfg, &ms);
}

#[test]
fn ignore_whitespace_only_filters() {
    let p = FnChecker::new("spaces-or-words", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c.is_alphabetic() || c == ' ')
    });
    let cfg = FinderConfig {
        min_len: 1,
        ignore_whitespace_only: true,
    };
    let input = "  hi  ";
    let ms = find_maximal_substrings_with_config(&p, input, &cfg);
    // whole string is parseable and contains letters, so it should be returned
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].text, "  hi  ");
    assert_invariants(&p, input, &cfg, &ms);

    let p2 = FnChecker::new("spaces-only", |s: &str| {
        !s.is_empty() && s.chars().all(|c| c == ' ')
    });
    let ms2 = find_maximal_substrings_with_config(&p2, input, &cfg);
    assert!(ms2.is_empty());
    assert_invariants(&p2, input, &cfg, &ms2);
}
