use rho_providers::model::catalog::LoginTarget;

use crate::tui::tests::test_app;

// Covers: /login must not persist a foreign auth id next to the default provider
// Owner: login
#[test]
fn keyed_custom_login_does_not_write_auth_for_a_different_default_provider() {
    let mut app = test_app();
    let before = app.info.services.config_repository.load().unwrap();

    app.persist_default_login_auth(&LoginTarget {
        provider: "composer".into(),
        auth: "composer-api-key".into(),
        label: "composer API key".into(),
    });

    let saved = app.info.services.config_repository.load().unwrap();
    pretty_assertions::assert_eq!(saved.conversation_model, before.conversation_model);
}

// Covers: the store picker defaults to the first available backend, and keys
// (arrows, digits, letter shortcuts) never select an unavailable one.
// Owner: pure unit (credential store choice)
#[test]
fn credential_store_choice_selects_only_available_backends() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rho_providers::credentials::{CredentialStoreBackend, CredentialStoreProbe};
    use CredentialStoreBackend::{File, Os};

    use super::{credential_store_inline_choice, selected_credential_store_backend};
    use rho_sessions::credential_store::StoreChoiceRequest;

    let cases = [
        (
            "os unavailable",
            false,
            File,
            vec![
                (KeyCode::Up, File),
                (KeyCode::Down, File),
                (KeyCode::Char('1'), File),
                (KeyCode::Char('2'), File),
                (KeyCode::Char('f'), File),
            ],
        ),
        (
            "os available",
            true,
            Os,
            vec![(KeyCode::Down, File), (KeyCode::Char('o'), Os)],
        ),
    ];
    for (case, os_available, initial, steps) in cases {
        let request = StoreChoiceRequest {
            os: CredentialStoreProbe {
                backend: Os,
                available: os_available,
                detail: "os".into(),
            },
            file: CredentialStoreProbe {
                backend: File,
                available: true,
                detail: "ok".into(),
            },
        };
        let mut choice = credential_store_inline_choice(request).expect("file available");
        assert_eq!(
            selected_credential_store_backend(&choice),
            initial,
            "{case}: initial"
        );
        for (key, expected) in steps {
            choice.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert_eq!(
                selected_credential_store_backend(&choice),
                expected,
                "{case}: after {key:?}"
            );
        }
    }
}
