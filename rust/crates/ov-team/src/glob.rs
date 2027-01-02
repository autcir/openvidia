//! Path patterns: `*` and `?` stay inside one folder, `**` crosses folders.

pub fn matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    folders(&pattern, &path)
}

fn folders(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| folders(rest, &path[skip..])),
        Some((first, rest)) => path.split_first().is_some_and(|(name, below)| {
            segment(first.as_bytes(), name.as_bytes()) && folders(rest, below)
        }),
    }
}

fn segment(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| segment(rest, &name[skip..])),
        Some((b'?', rest)) => !name.is_empty() && segment(rest, &name[1..]),
        Some((byte, rest)) => name.first() == Some(byte) && segment(rest, &name[1..]),
    }
}

pub fn is_pattern(text: &str) -> bool {
    text.contains(['*', '?'])
}

/// Whether two entries can name the same file. Two patterns are compared by the
/// text before their first wildcard, so a doubtful pair counts as an overlap.
pub fn overlap(a: &str, b: &str) -> bool {
    match (is_pattern(a), is_pattern(b)) {
        (false, false) => a == b,
        (true, false) => matches(a, b),
        (false, true) => matches(b, a),
        (true, true) => {
            let fixed = |text: &str| text.split(['*', '?']).next().unwrap_or("").to_string();
            let (a, b) = (fixed(a), fixed(b));
            a.starts_with(&b) || b.starts_with(&a)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_stays_in_its_folder_and_two_stars_do_not() {
        assert!(matches("src/*.rs", "src/a.rs"));
        assert!(!matches("src/*.rs", "src/deep/a.rs"));
        assert!(matches("src/**", "src/deep/a.rs"));
        assert!(matches("**/*.rs", "a.rs"));
        assert!(matches("a?.py", "ab.py"));
        assert!(!matches("a.py", "a_py"));
    }

    #[test]
    fn overlap_is_cautious_between_patterns() {
        assert!(overlap("src/*.rs", "src/a.rs"));
        assert!(!overlap("src/*.rs", "docs/a.md"));
        assert!(overlap("src/*.rs", "src/a*.rs"));
        assert!(!overlap("src/*.rs", "docs/*.md"));
    }
}
