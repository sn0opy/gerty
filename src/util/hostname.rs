const MAX_LABEL_LEN: usize = 63;

pub fn system_hostname() -> Option<String> {
    sanitize_hostname(
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()?
            .trim(),
    )
}

/// Reduces a client-supplied name to a single lowercase DNS label.
pub fn sanitize_hostname(raw: &str) -> Option<String> {
    let first_label = raw.split('.').next().unwrap_or_default();
    let cleaned: String = first_label
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if is_label_char(c) { c } else { '-' })
        .take(MAX_LABEL_LEN)
        .collect();
    let cleaned = cleaned.trim_matches('-');
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

pub fn is_valid_hostname(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_LABEL_LEN
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .chars()
            .all(|c| is_label_char(c) && !c.is_ascii_uppercase())
}

fn is_label_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostnames_are_sanitized() {
        assert_eq!(
            sanitize_hostname("My_Laptop.local").as_deref(),
            Some("my-laptop")
        );
        assert_eq!(sanitize_hostname("--"), None);
        assert!(is_valid_hostname("nas-01"));
        assert!(!is_valid_hostname("Nas"));
        assert!(!is_valid_hostname("-nas"));
    }
}
