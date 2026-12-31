//! Secret API-key collection for interactive provider login.

use super::custom_provider_login::ProxySignIn;
use rho_providers::{model::catalog::LoginTarget, provider::AuthMode};
use rho_sessions::app::endpoint_login::HostLogin;

use super::{
    composer_chrome,
    line_editor::LineEditor,
    line_editor_view::EditorPresentation,
    view_composer::{editor_frame, ComposerFrame},
};

/// The login an API-key field is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct KeyLogin {
    pub(super) target: LoginTarget,
    pub(super) blank: BlankKey,
    /// The address collected before the key, saved together with it.
    pub(super) host: Option<Box<HostLogin>>,
}

/// What Enter in the API-key overlay resolved to.
///
/// Blank on an optional field means "do not write a new key": keep a
/// reachable key (store or env), otherwise run keyless. `/logout` is the
/// wipe path. Blank on a field offering a sibling's key copies that key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ApiKeySubmission {
    Proxy {
        login: Box<ProxySignIn>,
        key: String,
    },
    /// Store this key for the target's auth mode.
    Save { login: KeyLogin, key: String },
    /// No new key. Keep a reachable key, or run keyless when none exists.
    LeaveUnset { login: KeyLogin },
    /// Store the key already saved for `source`, an auth profile sharing keys
    /// with the target. `login` no longer offers it, so a refusal asks for
    /// a key of the target's own.
    Reuse { login: KeyLogin, source: AuthMode },
    /// Blank, but this target requires a key.
    Rejected { login: KeyLogin },
}

/// What Enter on a blank API-key field means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlankKey {
    /// The target needs a key.
    Reject,
    /// The host also runs keyless: keep a reachable key or run without one.
    LeaveUnset,
    /// Copy the stored key of a profile that shares keys with the target.
    Reuse(AuthMode),
}

#[derive(Clone, Debug)]
pub(super) struct SecretInput {
    pub(super) editor: LineEditor,
    purpose: KeyPurpose,
}

#[derive(Clone, Debug)]
enum KeyPurpose {
    Credential(KeyLogin),
    Proxy(Box<ProxySignIn>),
}

impl SecretInput {
    #[cfg(test)]
    pub(super) fn new(target: LoginTarget) -> Self {
        Self::with_blank(target, BlankKey::Reject)
    }

    pub(super) fn proxy(login: ProxySignIn) -> Self {
        Self {
            editor: LineEditor::new(""),
            purpose: KeyPurpose::Proxy(Box::new(login)),
        }
    }

    /// The key step of a host whose address was just collected. It also runs
    /// keyless, so blank means "do not set a new key".
    pub(super) fn host(target: LoginTarget, host: HostLogin) -> Self {
        let login = KeyLogin {
            target,
            blank: BlankKey::LeaveUnset,
            host: Some(Box::new(host)),
        };
        Self::for_login(login, "")
    }

    /// The key step of Bedrock's API key, whose region was just collected:
    /// blank keeps a saved key, and is refused when `required` (none is
    /// saved), since Bedrock takes no keyless requests.
    pub(super) fn host_requiring_key(target: LoginTarget, host: HostLogin, required: bool) -> Self {
        let login = KeyLogin {
            target,
            blank: if required {
                BlankKey::Reject
            } else {
                BlankKey::LeaveUnset
            },
            host: Some(Box::new(host)),
        };
        Self::for_login(login, "")
    }

    pub(super) fn with_blank(target: LoginTarget, blank: BlankKey) -> Self {
        let login = KeyLogin {
            target,
            blank,
            host: None,
        };
        Self::for_login(login, "")
    }

    /// The key field of `login`, holding `typed`.
    pub(super) fn for_login(login: KeyLogin, typed: impl Into<String>) -> Self {
        Self {
            editor: LineEditor::new(typed),
            purpose: KeyPurpose::Credential(login),
        }
    }

    pub(super) fn prompt(&self) -> String {
        match &self.purpose {
            KeyPurpose::Proxy(sign_in) => sign_in.login.prompt().into(),
            KeyPurpose::Credential(KeyLogin { target, blank, .. }) => match blank {
                BlankKey::Reject => format!("enter {}", target.label),
                BlankKey::LeaveUnset => "enter API key (optional)".into(),
                BlankKey::Reuse(source) => format!(
                    "enter {} or leave blank to use your {}",
                    target.label, source.login_label
                ),
            },
        }
    }

    pub(super) fn submission(&self) -> ApiKeySubmission {
        let key = self.editor.value.trim().to_string();
        let mut login = match &self.purpose {
            KeyPurpose::Proxy(login) => {
                return ApiKeySubmission::Proxy {
                    login: login.clone(),
                    key,
                }
            }
            KeyPurpose::Credential(login) => login.clone(),
        };
        if !key.is_empty() {
            return ApiKeySubmission::Save { login, key };
        }
        match login.blank {
            BlankKey::Reject => ApiKeySubmission::Rejected { login },
            BlankKey::LeaveUnset => ApiKeySubmission::LeaveUnset { login },
            BlankKey::Reuse(source) => {
                login.blank = BlankKey::Reject;
                ApiKeySubmission::Reuse { login, source }
            }
        }
    }
}

pub(super) fn secret_input_frame(secret: &SecretInput, width: usize) -> ComposerFrame {
    let prompt = format!(
        "{}  {}",
        secret.prompt(),
        composer_chrome::join_footer_parts(["Enter save", "Esc cancel"])
    );
    editor_frame(
        &prompt,
        secret.editor.viewport(EditorPresentation::Masked, width),
        width,
    )
}

#[cfg(test)]
#[path = "login_secret_input_tests.rs"]
mod tests;
