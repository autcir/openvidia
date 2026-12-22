//! Secret masking, same rule as `config.mask_key` (`openvidia/config.py:284`).

/// Short values are shown as they are; longer ones keep 5 leading and 4 trailing characters.
pub fn mask_key(key: &str) -> String {
    let count = key.chars().count();
    if count <= 12 {
        return key.to_string();
    }
    let head: String = key.chars().take(5).collect();
    let tail: String = key.chars().skip(count - 4).collect();
    format!("{head}…{tail}")
}

/// Replace every occurrence of a secret in `text` with its masked form.
/// Secrets of 12 characters or fewer are replaced with `***`, since their
/// "mask" would be the secret itself.
///
/// The secrets are sorted by length (descending) before masking so that a
/// shorter secret that is a prefix of a longer one does not overwrite the
/// longer secret's masked form. The order of the input slice therefore does
/// not matter.
pub fn scrub(text: &str, secrets: &[&str]) -> String {
    let mut secrets: Vec<&str> = secrets.iter().copied().filter(|s| !s.is_empty()).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for s in &secrets {
        let masked = if s.chars().count() <= 12 {
            "***".to_string()
        } else {
            mask_key(s)
        };
        out = out.replace(s, &masked);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_matches_python() {
        assert_eq!(mask_key("short"), "short");
        assert_eq!(mask_key("123456789012"), "123456789012");
        assert_eq!(mask_key("nvapi-abcdefghijklmnop"), "nvapi…mnop");
    }

    #[test]
    fn scrub_hides_short_and_long_secrets() {
        assert_eq!(scrub("k=abc", &["abc"]), "k=***");
        assert_eq!(
            scrub(
                "Bearer nvapi-abcdefghijklmnop!",
                &["nvapi-abcdefghijklmnop"]
            ),
            "Bearer nvapi…mnop!"
        );
    }

    #[test]
    fn scrub_order_does_not_matter_with_prefix_secrets() {
        let short = "fake-secret-0001";
        let long = "fake-secret-0001-WXYZ";
        // When short is a prefix of long, sorting by length descending
        // masks the long secret first, so the short one replaces only its own occurrences.
        assert_eq!(
            scrub("a=fake-secret-0001-WXYZ b=fake-secret-0001", &[short, long]),
            "a=fake-…WXYZ b=fake-…0001"
        );
        // Reversing the order should give the same result.
        assert_eq!(
            scrub("a=fake-secret-0001-WXYZ b=fake-secret-0001", &[long, short]),
            "a=fake-…WXYZ b=fake-…0001"
        );
    }
}
