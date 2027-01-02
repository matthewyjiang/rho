use super::offers::Catalog;
use pretty_assertions::assert_eq;
use rho_protocol::{SetupInput, SetupPurpose};
use rho_providers::{credentials::MemoryCredentialStore, provider};
use rho_sessions::{config::Config, credential_store::StoreSelection};

// Covers: the first sign-in must be possible without a pre-existing profile.
// Popular providers and the preferred way to sign in come first.
// Owner: the daemon's setup projection.
#[test]
fn setup_covers_the_provider_table_and_both_creation_routes() {
    let config = Config::default();
    let _scope = config.providers.thread_scope().unwrap();
    let catalog = Catalog {
        config: &config,
        store: &MemoryCredentialStore::default(),
        selection: StoreSelection::resolve(/*environment*/ None, /*config*/ None),
    };
    let entries = catalog.entries().unwrap();
    let (popular, rest) = entries.split_at(4);
    let ids: Vec<_> = popular.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(ids, ["anthropic", "openai", "xai", "meta"]);
    assert!(popular.iter().all(|entry| entry.popular));
    assert!(rest.iter().all(|entry| !entry.popular));
    assert!(rest.is_sorted_by_key(|entry| entry.name.to_lowercase()));
    let ways: Vec<_> = (popular[1].setup.methods.iter())
        .map(|method| (method.provider.as_deref(), method.label.as_str()))
        .collect();
    assert_eq!(
        ways,
        [
            (Some("openai-codex"), "ChatGPT account"),
            (Some("openai"), "API key"),
        ]
    );
    let offers: Vec<_> = entries.iter().map(|entry| &entry.setup).collect();
    for provider in provider::builtin_providers() {
        for mode in provider.auth_modes() {
            let routes = offers
                .iter()
                .flat_map(|offer| {
                    offer
                        .methods
                        .iter()
                        .map(move |method| (offer.purpose, method))
                })
                .filter(|(_, method)| {
                    method.provider.as_deref() == Some(provider.name)
                        && (method.auth.as_deref() == Some(mode.id)
                            || (mode.id == provider::KEYLESS_AUTH
                                && method.fields.iter().any(|field| {
                                    !field.required && matches!(field.input, SetupInput::Key { .. })
                                })))
                })
                .collect::<Vec<_>>();
            assert_eq!(routes.len(), 1, "{} / {}", provider.name, mode.id);
            assert_eq!(
                routes[0].0 == SetupPurpose::Conversation,
                provider.serves_chat()
            );
        }
    }
    for (id, fields) in [
        ("cliproxyapi", &["address", "api", "key"][..]),
        ("+openai-compatible", &["name", "address", "api", "key"][..]),
    ] {
        let found = entries
            .iter()
            .filter(|entry| entry.id == id)
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "{id}");
        let method = &found[0].setup.methods[0];
        assert_eq!(
            method
                .fields
                .iter()
                .map(|field| field.id.as_str())
                .collect::<Vec<_>>(),
            fields
        );
    }
}
