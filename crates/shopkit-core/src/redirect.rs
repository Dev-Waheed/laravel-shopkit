//! Safe in-app redirect targets.

/// Returns `target` when it is a same-origin relative path such as `/settings?tab=1`, and
/// `None` for anything that could leave the app: absolute URLs, protocol-relative `//`
/// URLs, backslash tricks, control characters and `javascript:` style schemes.
pub fn safe_return_path(target: &str) -> Option<&str> {
    let ok = target.starts_with('/')
        && !target.starts_with("//")
        && !target.starts_with("/\\")
        && !target.contains('\\')
        && !target.chars().any(char::is_control)
        && target.len() <= 2048;
    ok.then_some(target)
}

/// Removes the `id_token` parameter from a query string, so it does not end up in
/// redirects, browser history or logs.
pub fn strip_id_token(query: &str) -> String {
    query
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some("id_token"))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_relative_paths() {
        assert_eq!(safe_return_path("/"), Some("/"));
        assert_eq!(safe_return_path("/settings?tab=1"), Some("/settings?tab=1"));
    }

    #[test]
    fn refuses_open_redirects() {
        for target in [
            "https://evil.com",
            "//evil.com",
            "/\\evil.com",
            "/\\/evil.com",
            "\\\\evil.com",
            "javascript:alert(1)",
            "evil.com",
            "",
            "/ok\r\nLocation: https://evil.com",
        ] {
            assert_eq!(safe_return_path(target), None, "{target}");
        }
    }

    #[test]
    fn strips_id_token() {
        assert_eq!(strip_id_token("shop=a&id_token=eyJ&host=x"), "shop=a&host=x");
        assert_eq!(strip_id_token("id_token=eyJ"), "");
    }
}
