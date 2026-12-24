use pretty_assertions::assert_eq;

// Covers: the auth picked among those with credentials (for a session
// whose config names none, and for a model list refresh) keeps the
// preferred auth when available, takes a stored key over keyless access,
// and otherwise an available mode.
// Owner: config auth origin.
#[test]
fn the_auth_with_credentials_follows_the_selection_rules() {
    /// Stands for the provider's default auth, as when config names none.
    const DEFAULT: &str = "";
    for (case, provider, preferred, available, expected) in [
        (
            "active available auth wins",
            "openrouter",
            "openrouter-oauth",
            &["openrouter-api-key", "openrouter-oauth"][..],
            "openrouter-oauth",
        ),
        (
            "stored key beats keyless",
            "ollama",
            "none",
            &["none", "ollama-api-key"][..],
            "ollama-api-key",
        ),
        (
            "a saved Bedrock key beats the AWS login anyone may have",
            "aws-bedrock",
            DEFAULT,
            &["aws-login", "aws-bedrock-api-key"][..],
            "aws-bedrock-api-key",
        ),
        (
            "Bedrock without a key takes the AWS login",
            "aws-bedrock",
            DEFAULT,
            &["aws-login"][..],
            "aws-login",
        ),
        (
            "falls back to an available mode",
            "openrouter",
            "openrouter-api-key",
            &["openrouter-oauth"][..],
            "openrouter-oauth",
        ),
    ] {
        let descriptor = rho_providers::provider::provider_descriptor(provider).unwrap();
        let preferred = match preferred {
            DEFAULT => descriptor.default_auth().id,
            auth => auth,
        };
        let available = available
            .iter()
            .map(|auth| auth.to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            super::provider_auth_with_credentials(descriptor, Some(preferred), &available),
            expected,
            "{case}"
        );
    }
}
