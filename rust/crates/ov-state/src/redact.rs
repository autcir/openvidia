//! Credential redaction for log lines, ported from the three `re.sub` calls in
//! `proxy_state.ProxyState.log_cb`.

#![forbid(unsafe_code)]

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// ASCII case-insensitive `chars.starts_with(pattern)`.
fn starts_ci(chars: &[char], pattern: &str) -> bool {
    let mut idx = 0;
    for pat in pattern.chars() {
        match chars.get(idx) {
            Some(c) if c.eq_ignore_ascii_case(&pat) => idx += 1,
            _ => return false,
        }
    }
    true
}

fn at_word_boundary(chars: &[char], i: usize) -> bool {
    i == 0 || !is_word(chars[i - 1])
}

/// Port of:
/// `re.sub(r"\b(?:nvapi-|sk-)[A-Za-z0-9_-]+", "[REDACTED]", msg)`
fn redact_tokens(chars: &[char]) -> Vec<char> {
    const REPLACEMENT: &[char] = &['[', 'R', 'E', 'D', 'A', 'C', 'T', 'E', 'D', ']'];
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if at_word_boundary(chars, i) {
            let nvapi = chars[i..].starts_with(&['n', 'v', 'a', 'p', 'i', '-']);
            let sk = chars[i..].starts_with(&['s', 'k', '-']);
            if nvapi || sk {
                let prefix_len = if nvapi { 6 } else { 3 };
                let mut end = i + prefix_len;
                while end < chars.len() {
                    let c = chars[end];
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        end += 1;
                    } else {
                        break;
                    }
                }
                if end > i + prefix_len {
                    out.extend_from_slice(REPLACEMENT);
                    i = end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Port of `re.sub(r"(?i)\bBearer\s+[^\s\"']+", "Bearer [REDACTED]", msg)`.
fn redact_bearer(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let is_bearer = starts_ci(chars.get(i..).unwrap_or(&[]), "bearer");
        if is_bearer && at_word_boundary(chars, i) {
            let mut j = i + 6;
            let mut had_space = false;
            while j < chars.len() && chars[j].is_whitespace() {
                had_space = true;
                j += 1;
            }
            if had_space {
                let mut k = j;
                while k < chars.len()
                    && !chars[k].is_whitespace()
                    && chars[k] != '"'
                    && chars[k] != '\''
                {
                    k += 1;
                }
                if k > j {
                    out.extend("Bearer [REDACTED]".chars());
                    i = k;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Port of `re.sub(r"([?&]token=)[^\s&]+", r"\1[REDACTED]", msg)`.
fn redact_query_token(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let is_prefix = (chars[i] == '?' || chars[i] == '&')
            && chars
                .get(i + 1..)
                .is_some_and(|rest| rest.starts_with(&['t', 'o', 'k', 'e', 'n', '=']));
        if is_prefix {
            let value_start = i + 1 + 6;
            let mut k = value_start;
            while k < chars.len() && !chars[k].is_whitespace() && chars[k] != '&' {
                k += 1;
            }
            if k > value_start {
                out.push(chars[i]);
                out.extend("token=[REDACTED]".chars());
                i = k;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Redact API keys, bearer tokens and query-string tokens from a log line.
pub fn redact_all(message: &str) -> String {
    let step1: String = redact_tokens(&message.chars().collect::<Vec<_>>())
        .into_iter()
        .collect();
    let step2: String = redact_bearer(&step1.chars().collect::<Vec<_>>())
        .into_iter()
        .collect();
    redact_query_token(&step2.chars().collect::<Vec<_>>())
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_redacted() {
        assert_eq!(
            redact_all("using nvapi-abc123 and sk-xyz_9 now"),
            "using [REDACTED] and [REDACTED] now"
        );
    }

    #[test]
    fn bearer_is_redacted_case_insensitively() {
        assert_eq!(
            redact_all("Authorization: bearer   secret-value here"),
            "Authorization: Bearer [REDACTED] here"
        );
    }

    #[test]
    fn query_token_keeps_the_prefix() {
        assert_eq!(
            redact_all("http://x/y?token=abc&z=1"),
            "http://x/y?token=[REDACTED]&z=1"
        );
        assert_eq!(
            redact_all("http://x/y?z=1&token=abc"),
            "http://x/y?z=1&token=[REDACTED]"
        );
    }

    #[test]
    fn an_embedded_prefix_is_not_a_word_boundary() {
        assert_eq!(redact_all("xsk-abc"), "xsk-abc");
    }
}
