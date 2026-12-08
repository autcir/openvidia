pub fn is_valid_model_id(model: &str) -> bool {
    let mut characters = model.chars();

    match characters.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }

    let mut count = 0usize;
    for character in characters {
        if !(character.is_ascii_alphanumeric()
            || matches!(character, '.' | '_' | '/' | '-'))
        {
            return false;
        }

        count += 1;
        if count > 127 {
            return false;
        }
    }

    true
}

pub fn mask_key(key: &str) -> String {
    let count = key.chars().count();
    if count <= 12 {
        return key.to_string();
    }

    let prefix: String = key.chars().take(5).collect();
    let suffix: String = key.chars().skip(count - 4).collect();
    format!("{prefix}\u{2026}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_model_ids_are_accepted() {
        assert!(is_valid_model_id("nvidia/model-name_1.0"));
        assert!(is_valid_model_id("org/subdir/model"));
    }

    #[test]
    fn invalid_model_ids_are_rejected() {
        assert!(!is_valid_model_id(""));
        assert!(!is_valid_model_id("-starts-with-dash"));
        assert!(!is_valid_model_id("model with space"));
    }

    #[test]
    fn short_keys_are_not_masked() {
        assert_eq!(mask_key("short"), "short");
    }

    #[test]
    fn long_keys_are_masked() {
        assert_eq!(mask_key("12345678901234567890"), "12345\u{2026}7890");
    }
}
