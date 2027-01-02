use pretty_assertions::assert_eq;

use super::SignInTarget;

// Covers: /login claude-code, antigravity and devin route to their external
// runtimes case-insensitively instead of falling through as a provider id
// Owner: login routing
#[test]
fn sign_in_target_routes_external_runtimes_case_insensitively() {
    fn route(target: SignInTarget) -> String {
        match target {
            SignInTarget::ClaudeCode => "claude-code".into(),
            SignInTarget::Antigravity => "antigravity".into(),
            SignInTarget::Devin => "devin".into(),
            SignInTarget::Kiro => "kiro".into(),
            SignInTarget::Provider(provider) => format!("provider:{provider}"),
        }
    }
    for (value, expected) in [
        ("claude-code", "claude-code"),
        (" Claude-Code ", "claude-code"),
        (" Antigravity ", "antigravity"),
        ("DEVIN", "devin"),
        ("Kiro", "kiro"),
        (" anthropic ", "provider:anthropic"),
    ] {
        assert_eq!(route(SignInTarget::parse(value)), expected, "{value:?}");
    }
}
