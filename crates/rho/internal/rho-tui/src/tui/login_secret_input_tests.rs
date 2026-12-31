use pretty_assertions::assert_eq;
use rho_providers::{model::catalog, provider};

use super::{ApiKeySubmission, BlankKey, KeyLogin, SecretInput};

// Covers: a field offering a sibling login's key reuses it on a blank Enter,
// while a typed key still wins; the reused key is offered once, so that a
// refused one is not offered again
// Owner: API-key login field
#[test]
fn blank_key_reuses_the_offered_sibling_key() {
    let zen = catalog::login_target_for_auth("opencode-api-key").unwrap();
    let (_, go) = provider::resolve_auth_mode("opencode-go-api-key").unwrap();
    let login = KeyLogin {
        target: zen.clone(),
        blank: BlankKey::Reuse(go),
        host: None,
    };
    let submit = |typed: &str| {
        let mut secret = SecretInput::with_blank(zen.clone(), BlankKey::Reuse(go));
        secret.editor.insert_text(typed);
        secret.submission()
    };

    assert_eq!(
        submit(""),
        ApiKeySubmission::Reuse {
            login: KeyLogin {
                blank: BlankKey::Reject,
                ..login.clone()
            },
            source: go,
        }
    );
    assert_eq!(
        submit(" zen-key "),
        ApiKeySubmission::Save {
            login,
            key: "zen-key".into(),
        }
    );
}
