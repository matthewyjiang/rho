use pretty_assertions::assert_eq;
use rho_protocol::{AuthKind, ProviderEntry, SignInMethod};
use rho_providers::provider::{self, CustomProviderThreadScope};

use super::{entries, POPULAR};
use crate::app::daemon_host::auth;

/// A custom provider of the daemon's config, which has a keyless mode and
/// an API key.
const CUSTOM: &str = "setup-list-host";

/// Runs `read` with the built-in providers and [`CUSTOM`] visible on this
/// thread alone, so a test elsewhere that installs custom providers does
/// not change what it reads.
fn with_custom_provider<T>(read: impl FnOnce() -> T) -> T {
    let names = provider::intern_custom_openai_compatible_providers([CUSTOM])
        .expect("a valid custom provider name");
    let _scope = CustomProviderThreadScope::enter(names);
    read()
}

fn ids(entries: &[ProviderEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.id.as_str()).collect()
}

#[test]
fn the_popular_entries_lead_in_order_and_no_other_is_popular() {
    let entries = with_custom_provider(entries);
    let popular: Vec<_> = entries
        .iter()
        .filter(|entry| entry.popular)
        .cloned()
        .collect();

    assert_eq!(ids(&popular), ["anthropic", "openai", "xai", "meta"]);
    assert_eq!(ids(&entries[..POPULAR.len()]), ids(&popular));
}

#[test]
fn the_rest_follow_by_name() {
    let entries = with_custom_provider(entries);
    let names: Vec<_> = entries[POPULAR.len()..]
        .iter()
        .map(|entry| entry.name.to_lowercase())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();

    assert_eq!(names, sorted);
}

#[test]
fn entries_offer_each_way_to_sign_in_in_order() {
    let entries = with_custom_provider(entries);
    let display_name = |id: &str| {
        provider::provider_descriptor(id)
            .expect("a built-in provider")
            .display_name
    };
    let custom_key = provider::custom_provider_api_key_auth_id(CUSTOM);
    let expected = [
        ProviderEntry::new(
            "openai",
            display_name("openai"),
            vec![
                SignInMethod::new("codex", "openai-codex", "ChatGPT account", AuthKind::Login),
                SignInMethod::new("api-key", "openai", "API key", AuthKind::ApiKey),
            ],
        )
        .with_popular(),
        ProviderEntry::new(
            "ollama",
            display_name("ollama"),
            vec![
                SignInMethod::new("none", "ollama", "No sign-in", AuthKind::Keyless)
                    .with_needs_endpoint()
                    .with_default_endpoint("http://127.0.0.1:11434/v1"),
                SignInMethod::new("ollama-api-key", "ollama", "API key", AuthKind::ApiKey)
                    .with_needs_endpoint()
                    .with_default_endpoint("http://127.0.0.1:11434/v1"),
            ],
        ),
        ProviderEntry::new(
            CUSTOM,
            CUSTOM,
            vec![
                SignInMethod::new("none", CUSTOM, "No sign-in", AuthKind::Keyless),
                SignInMethod::new(custom_key, CUSTOM, "API key", AuthKind::ApiKey),
            ],
        ),
    ];

    for want in expected {
        let got = entries.iter().find(|entry| entry.id == want.id);
        assert_eq!(got, Some(&want));
    }
}

/// Every method with a credential signs in to a profile `rho/auth/list`
/// offers, as that list classifies it, and every profile it offers that
/// leads to chat models is a method here.
#[test]
fn credential_methods_are_the_chat_profiles_rho_auth_list_offers() {
    let (offered, listed) = with_custom_provider(|| {
        let offered: Vec<_> = entries()
            .into_iter()
            .flat_map(|entry| entry.methods)
            .filter(|method| method.kind != AuthKind::Keyless)
            .map(|method| (method.auth, method.provider, method.kind))
            .collect();
        // What `rho/auth/list` answers when nothing is signed in.
        let listed: Vec<_> = auth::offered(&[])
            .into_iter()
            .filter(|summary| {
                provider::provider_descriptor(&summary.provider)
                    .is_some_and(|descriptor| descriptor.serves_chat())
            })
            .map(|summary| (summary.auth, summary.provider, summary.kind))
            .collect();
        (offered, listed)
    });
    let sorted = |mut methods: Vec<(String, String, AuthKind)>| {
        methods.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
        methods
    };

    assert_eq!(sorted(offered), sorted(listed));
}
