use super::management_root;

// Covers: setup must never redirect the management key to an inferred or ambiguous root.
// Owner: operator input boundary, including values read back from the credential store.
#[test]
fn accept_only_explicit_secure_v8_management_roots() {
    for root in [
        "https://example.invalid/team/v8/management",
        "http://[::1]:8317/v8/management",
        "http://127.0.0.1/v8/management",
    ] {
        assert_eq!(management_root(&format!("{root}/")).unwrap().as_str(), root);
    }
    for root in [
        "http://example.invalid",
        "http://localhost",
        "http://127.1",
        "https://x@y",
        "https://example.invalid/a/..",
        "https://example.invalid?prefix=",
        "https://example.invalid#fragment",
        "https://example.invalid/%2f",
    ] {
        assert!(
            management_root(&format!("{root}/v8/management")).is_none(),
            "{root}"
        );
    }
    assert!(management_root("https://example.invalid/v0/management").is_none());
}

// Covers: a dashboard preview preserves the proxy prefix but never its hash route.
// Owner: shared management input parser.
#[test]
fn dashboard_is_only_an_alias_at_setup() {
    let prefix = "https://example.invalid/team";
    let dashboard = format!("{prefix}/management.html#/quota");
    assert_eq!(
        super::destination(&dashboard).unwrap().as_str(),
        format!("{prefix}/v8/management")
    );
    assert!(management_root(&dashboard).is_none());
    for suffix in [
        "",
        "/",
        "/management.html?secret",
        "/../management.html",
        "/v8/management#/quota",
    ] {
        assert!(super::destination(&format!("{prefix}{suffix}")).is_none());
    }
}
