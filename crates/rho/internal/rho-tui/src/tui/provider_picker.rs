use super::login_target::LoginPlacement;
use super::{sort_items_by_ascii_label, PickerItem, UiPicker};
use rho_protocol::{ProviderEntry, SetupMethod, SetupPurpose};
use rho_providers::{
    auth::login_dispatch::ProviderAuthentication, credentials::CredentialStore, model::catalog,
    provider,
};
use rho_sessions::config::ProviderConfigs;

/// What a sign-in from the login picker is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoginPurpose {
    /// Any sign-in a person asks for with `/login`.
    AnySignIn,
    /// A model provider for Rho's own agent, which first-run setup and a
    /// prompt held for want of one need. An agent runtime of its own row
    /// cannot run that agent, so it is left out.
    RhoModels,
}

/// The `/login` rows for the providers the daemon offers, by name.
pub(super) fn provider_rows(entries: &[ProviderEntry], purpose: LoginPurpose) -> Vec<PickerItem> {
    let mut items = entries
        .iter()
        .filter_map(|entry| {
            let offer = entry.setup.as_ref()?;
            if purpose == LoginPurpose::RhoModels && offer.purpose == SetupPurpose::Decision {
                return None;
            }
            Some(PickerItem {
                search_terms: search_terms(&entry.id, &offer.methods),
                ..PickerItem::new(entry.name.clone(), entry.id.clone())
            })
        })
        .collect::<Vec<_>>();
    if purpose == LoginPurpose::AnySignIn {
        items.extend(
            super::login_target::external_login_methods()
                .into_iter()
                .filter(|method| method.placement == LoginPlacement::OwnRow)
                .map(external_login_picker_item),
        );
    }
    sort_items_by_ascii_label(&mut items);
    items
}

/// Words that say how a sign-in works, not whose it is. Nearly every
/// provider has them, so they find none.
const SIGN_IN_WORDS: [&str; 7] = [
    "account", "api", "device", "key", "login", "oauth", "sign-in",
];

/// What finds a provider besides its name: the ids `config.toml` uses for
/// it, and the names of its sign-ins ("Gemini", "Muse subscription") without
/// their [`SIGN_IN_WORDS`]. A `+` id is the daemon's own and finds nothing.
fn search_terms(id: &str, methods: &[SetupMethod]) -> Vec<String> {
    let ids = std::iter::once(id)
        .chain(
            methods
                .iter()
                .filter_map(|method| method.provider.as_deref()),
        )
        .filter(|id| !id.starts_with('+'))
        .map(str::to_owned);
    let sign_ins = methods.iter().flat_map(|method| {
        let login = method.auth.as_deref().and_then(provider::resolve_auth_mode);
        [
            Some(method.label.as_str()),
            login.map(|(_, mode)| mode.login_label),
        ]
    });
    let sign_ins = sign_ins.flatten().map(|label| {
        label
            .split_whitespace()
            .filter(|word| !SIGN_IN_WORDS.contains(&word.to_lowercase().as_str()))
            .collect::<Vec<_>>()
            .join(" ")
    });
    let runtimes = runtime_methods(id).flat_map(|method| [method.label(), method.value.into()]);
    ids.chain(sign_ins)
        .chain(runtimes)
        .filter(|term| !term.is_empty())
        .collect()
}

/// One row per auth mode. The value is the auth id, so confirm deletes that mode only.
pub(super) fn logout_method_picker(group: catalog::LoginGroup) -> UiPicker {
    let title = format!("Select {} logout method", group.prompt);
    let items = group
        .methods
        .into_iter()
        .map(|method| PickerItem {
            detail: Some(method.target.label.into()),
            ..PickerItem::new(method.prompt, method.target.auth)
        })
        .collect();
    UiPicker::logout_provider(title, items).with_key_hints(super::PickerKeyHints {
        tab: super::TabKey::CompleteFilter,
        ..Default::default()
    })
}

/// Agent runtimes offered under one login group.
pub(super) fn runtime_methods(
    group_id: &str,
) -> impl Iterator<Item = super::login_target::ExternalLoginMethod> + '_ {
    super::login_target::external_login_methods()
        .into_iter()
        .filter(
            move |method| matches!(method.placement, LoginPlacement::InGroup(id) if id == group_id),
        )
}

/// Logout targets: stored credentials, plus a host logged in through its
/// endpoint (Ollama), whose login counts with or without a key.
pub(super) fn logout_provider_picker(
    store: &dyn CredentialStore,
    configs: &ProviderConfigs,
    claude_signed_in: bool,
) -> rho_providers::credentials::CredentialResult<UiPicker> {
    let mut targets = Vec::new();
    for target in catalog::login_targets() {
        let endpoint_login =
            provider::provider_descriptor(&target.provider).is_some_and(|descriptor| {
                descriptor.records_login_in_config() && !configs.awaits_endpoint_login(*descriptor)
            });
        if endpoint_login || ProviderAuthentication::has_stored_credentials(store, &target.auth)? {
            targets.push(target);
        }
    }
    let mut picker = provider_picker_for_targets("logout", targets);
    // Claude Code is not a Rho credential. Offer it when the caller already
    // knows the binary reports signed in so logout stays honest about the
    // global effect without probing here.
    if claude_signed_in {
        picker.items.push(PickerItem {
            detail: Some("Sign out of Claude Code everywhere it is used.".into()),
            ..PickerItem::new(
                super::claude_login::CLAUDE_CODE_TARGET.into(),
                super::claude_login::CLAUDE_CODE_TARGET.into(),
            )
        });
        sort_items_by_ascii_label(&mut picker.items);
    }
    Ok(picker)
}

pub(super) fn external_login_picker_item(
    method: super::login_target::ExternalLoginMethod,
) -> PickerItem {
    PickerItem {
        detail: Some(method.detail.into()),
        ..PickerItem::new(method.label(), method.value.into())
    }
}

fn provider_picker_for_targets(verb: &str, targets: Vec<catalog::LoginTarget>) -> UiPicker {
    let mut items = targets
        .into_iter()
        .map(|target| {
            let multi_mode = provider::provider_descriptor(&target.provider)
                .map(|descriptor| {
                    descriptor
                        .auth_modes
                        .iter()
                        .filter(|mode| mode.auth_kind != provider::ProviderAuthKind::None)
                        .count()
                        > 1
                })
                .unwrap_or(false);
            let label = if multi_mode {
                format!("{} · {}", target.provider, target.label)
            } else {
                target.provider.clone()
            };
            PickerItem {
                detail: Some(target.label.into()),
                ..PickerItem::new(label, target.auth)
            }
        })
        .collect::<Vec<_>>();
    sort_items_by_ascii_label(&mut items);

    UiPicker::logout_provider(format!("Select provider to {verb}"), items).with_key_hints(
        super::PickerKeyHints {
            tab: super::TabKey::CompleteFilter,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: a multi-mode provider logout lists each auth id instead of deleting every mode
    // Owner: logout picker
    #[test]
    fn meta_logout_picker_lists_each_auth_id() {
        let picker = logout_method_picker(catalog::login_group("meta").expect("meta login group"));
        let values = picker
            .items
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>();
        pretty_assertions::assert_eq!(values, ["meta-api-key", "meta-muse"]);
    }

    // Covers: a runtime's own row and a decision-only provider are offered to
    // `/login` but not to a sign-in for Rho's own models (first-run setup, a
    // held prompt), which they cannot serve
    // Owner: login picker rows
    #[test]
    fn only_any_sign_in_offers_what_cannot_run_rhos_agent() {
        let entry = |id: &str, purpose| {
            let mut entry = ProviderEntry::new(id, id, vec![]);
            entry.setup = Some(rho_protocol::ProviderOffer::new(purpose, vec![]));
            entry
        };
        let entries = [
            entry("typesafe", SetupPurpose::Decision),
            entry("anthropic", SetupPurpose::Conversation),
        ];
        let values = |purpose| {
            provider_rows(&entries, purpose)
                .into_iter()
                .map(|item| item.value)
                .collect::<Vec<_>>()
        };
        pretty_assertions::assert_eq!(
            values(LoginPurpose::AnySignIn),
            ["anthropic", "devin", "kiro", "typesafe"]
        );
        pretty_assertions::assert_eq!(values(LoginPurpose::RhoModels), ["anthropic"]);
    }
}
