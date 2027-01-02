use super::login_target::LoginPlacement;
use super::{sort_items_by_ascii_label, PickerItem, UiPicker};
use rho_providers::{
    auth::login_dispatch::ProviderAuthentication, credentials::CredentialStore, model::catalog,
    provider,
};
use rho_sessions::config::ProviderConfigs;

/// Next step after choosing a top-level `/login` provider group.
pub(super) enum LoginGroupNext {
    /// One method only: start that provider login directly.
    Provider(String),
    /// Multiple methods: open the method picker (for example Anthropic API vs Claude Code).
    MethodPicker(Box<UiPicker>),
}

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

pub(super) fn login_group_picker(purpose: LoginPurpose) -> UiPicker {
    let mut items = catalog::login_groups()
        .into_iter()
        .filter(|group| {
            purpose == LoginPurpose::AnySignIn
                || group.methods.iter().any(|method| {
                    provider::provider_descriptor(&method.target.provider)
                        .is_some_and(|descriptor| descriptor.serves_chat())
                })
        })
        .map(|group| PickerItem {
            search_terms: login_group_search_terms(
                &group.id,
                group
                    .methods
                    .iter()
                    .map(|method| method.target.auth.as_str()),
            ),
            ..PickerItem::new(group.prompt, group.id)
        })
        .collect::<Vec<_>>();
    if !items
        .iter()
        .any(|item| item.value == provider::CliProxyApi::NAME)
    {
        items.push(PickerItem::new(
            "CLIProxyAPI".into(),
            provider::CliProxyApi::NAME.into(),
        ));
    }
    items.extend(super::custom_provider_login::login_group_items());
    match purpose {
        LoginPurpose::AnySignIn => items.extend(
            super::login_target::external_login_methods()
                .into_iter()
                .filter(|method| method.placement == LoginPlacement::OwnRow)
                .map(external_login_picker_item),
        ),
        LoginPurpose::RhoModels => {}
    }
    sort_items_by_ascii_label(&mut items);
    UiPicker::login_group("Select provider to login", items).with_key_hints(super::PickerKeyHints {
        tab: super::TabKey::CompleteFilter,
        ..Default::default()
    })
}

/// What a user might type to reach a group through a method nested under it.
///
/// The group's own id, as `config.toml` names the provider, is one. A
/// catalog method contributes the distinctive words of its login label: the
/// label minus its generic auth prompt, so "Gemini API key" under "API Key"
/// yields `gemini`, and "OpenCode Zen API key" shown as "Zen pay-as-you-go"
/// still yields `opencode zen`. An agent runtime contributes its label,
/// value, and aliases. Auth ids stay out, since their `api-key` and `oauth`
/// stems would match nearly every group.
pub(super) fn login_group_search_terms<'a>(
    id: &str,
    auths: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut terms = Vec::new();
    if !id.starts_with('+') {
        terms.push(id.to_owned());
    }
    for auth in auths {
        let Some((_, mode)) = provider::resolve_auth_mode(auth) else {
            continue;
        };
        let generic = catalog::generic_login_method_prompt(auth)
            .unwrap_or_default()
            .to_lowercase();
        let generic = generic.split_whitespace().collect::<Vec<_>>();
        terms.extend(
            mode.login_label
                .split_whitespace()
                .map(str::to_lowercase)
                .filter(|word| !generic.contains(&word.as_str())),
        );
    }
    for method in runtime_methods(id) {
        terms.push(method.label());
        terms.push(method.value.into());
    }
    terms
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

/// Resolve whether a login group continues directly or opens a method picker.
///
/// Built from the same item list the picker would show, so a group with one
/// method short-circuits only when that really is the only way in.
pub(super) fn login_group_next(group: catalog::LoginGroup) -> LoginGroupNext {
    let picker = login_method_picker(group);
    match picker.items.as_slice() {
        [only] => LoginGroupNext::Provider(only.value.clone()),
        _ => LoginGroupNext::MethodPicker(Box::new(picker)),
    }
}

pub(super) fn login_method_picker(group: catalog::LoginGroup) -> UiPicker {
    let title = format!("Select {} login method", group.prompt);
    UiPicker::login_provider(title, login_method_items(group)).with_key_hints(
        super::PickerKeyHints {
            tab: super::TabKey::CompleteFilter,
            ..Default::default()
        },
    )
}

/// Methods for one login group: catalog providers plus any agent runtime
/// offered under the same group.
fn login_method_items(group: catalog::LoginGroup) -> Vec<PickerItem> {
    let group_id = group.id.clone();
    let mut items = group
        .methods
        .into_iter()
        .map(|method| PickerItem::new(method.prompt, method.target.auth))
        .collect::<Vec<_>>();
    items.extend(runtime_methods(&group_id).map(external_login_picker_item));
    items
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

    // Covers: a runtime's own row is offered to `/login` but not to a
    // sign-in for Rho's own models (first-run setup, a held prompt), which
    // it cannot serve; runtimes nested in a provider's group stay there
    // Owner: login group picker
    #[test]
    fn a_runtimes_own_row_is_offered_only_to_any_sign_in() {
        let values = |purpose| {
            login_group_picker(purpose)
                .items
                .into_iter()
                .map(|item| item.value)
                .filter(|value| {
                    ["devin", "anthropic", "google", "typesafe"].contains(&value.as_str())
                })
                .collect::<Vec<_>>()
        };
        pretty_assertions::assert_eq!(
            (
                values(LoginPurpose::AnySignIn),
                values(LoginPurpose::RhoModels)
            ),
            (
                vec![
                    "anthropic".to_owned(),
                    "devin".to_owned(),
                    "google".to_owned(),
                    "typesafe".to_owned()
                ],
                vec!["anthropic".to_owned(), "google".to_owned()],
            )
        );
    }

    // Covers: typing a nested method's distinctive name or an agent runtime
    // at the top level finds the group that owns it, or the runtime's own
    // row, while generic auth words and auth-id stems match no group
    // Owner: login group picker
    #[test]
    fn login_group_filter_finds_groups_by_nested_methods() {
        let mut picker = login_group_picker(LoginPurpose::AnySignIn);
        let mut groups_for = |filter: &str| {
            picker.filter = filter.into();
            picker
                .matching_indices()
                .iter()
                .map(|&index| picker.items[index].value.clone())
                .collect::<Vec<_>>()
        };
        // Only rows whose own visible text says "API" or "key" (custom host
        // details); no group may match through a generic auth word or
        // auth-id stem it nests.
        let custom_hosts = vec![
            super::super::custom_provider_login::NEW_CUSTOM_CHAT_COMPLETIONS_HOST_VALUE,
            super::super::custom_provider_login::NEW_CUSTOM_RESPONSES_HOST_VALUE,
        ];
        for (filter, expected) in [
            ("antigravity", vec!["google"]),
            ("gemini", vec!["google"]),
            ("claude-code", vec!["anthropic"]),
            ("kimi", vec!["moonshot"]),
            ("muse", vec!["meta"]),
            ("zen", vec!["opencode"]),
            ("devin", vec!["devin"]),
            ("kiro", vec!["kiro"]),
            ("runtime", vec!["anthropic", "devin", "google", "kiro"]),
            ("api", [vec!["cliproxyapi"], custom_hosts.clone()].concat()),
            ("key", custom_hosts.clone()),
            ("oauth", vec![]),
        ] {
            pretty_assertions::assert_eq!(groups_for(filter), expected, "{filter:?}");
        }
    }
}
