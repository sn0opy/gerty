const MAX_NAME_LEN: usize = 253;
const MAX_LABEL_LEN: usize = 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Exact,
    WithSubdomains,
    SubdomainsOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub name: Box<str>,
    pub scope: Scope,
}

impl Pattern {
    /// `*.example.com` matches subdomains only; a bare name gets `bare_scope`.
    pub fn parse(text: &str, bare_scope: Scope) -> Option<Self> {
        let text = text.trim();
        let (rest, scope) = match text.strip_prefix("*.") {
            Some(rest) => (rest, Scope::SubdomainsOnly),
            None => (text, bare_scope),
        };
        Some(Self {
            name: normalize(rest)?.into(),
            scope,
        })
    }
}

/// Lowercases and strips the root dot; `None` unless every label is a plausible DNS label.
pub fn normalize(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name);
    is_valid_name(name).then(|| name.to_ascii_lowercase())
}

/// Lowercases a query name and strips the root dot. Unlike `normalize` it accepts any label,
/// so a name such as `-x.ads.example` cannot slip past the filter; the root becomes `.`.
pub fn lookup_key(name: &str) -> String {
    match name.strip_suffix('.').unwrap_or(name) {
        "" => ".".into(),
        name => name.to_ascii_lowercase(),
    }
}

/// Case-insensitive check without allocating; the root dot must already be stripped.
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= MAX_LABEL_LEN
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// The name itself followed by every parent domain: `a.b.c`, `b.c`, `c`.
pub fn suffixes(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), |rest| {
        rest.split_once('.').map(|(_, parent)| parent)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wildcards_and_bare_names() {
        let wildcard = Pattern::parse("*.Example.com.", Scope::Exact).unwrap();
        assert_eq!(&*wildcard.name, "example.com");
        assert_eq!(wildcard.scope, Scope::SubdomainsOnly);
        let bare = Pattern::parse("ads.example.com", Scope::WithSubdomains).unwrap();
        assert_eq!(bare.scope, Scope::WithSubdomains);
    }

    #[test]
    fn rejects_garbage() {
        for text in [
            "",
            "*.",
            "exa mple.com",
            "-bad.com",
            "a..b",
            "http://x.com",
            "*.*.x.com",
        ] {
            assert!(Pattern::parse(text, Scope::Exact).is_none(), "{text}");
        }
    }

    #[test]
    fn lookup_keys_accept_any_label() {
        assert_eq!(lookup_key("-X.Ads.example."), "-x.ads.example");
        assert_eq!(lookup_key("*.ads.example"), "*.ads.example");
        assert_eq!(lookup_key("."), ".");
    }

    #[test]
    fn walks_suffixes() {
        let all: Vec<_> = suffixes("a.b.c").collect();
        assert_eq!(all, ["a.b.c", "b.c", "c"]);
    }
}
