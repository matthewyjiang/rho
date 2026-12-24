//! `/login aws-bedrock`: Bedrock sets up from `/login` as other providers
//! do, writing `[providers.aws-bedrock]` the way Ollama's login writes its
//! endpoint.
//!
//! "AWS login" picks a profile of the AWS CLI, then a region, records both
//! here, and has the daemon run the login, which checks the profile's
//! credentials and runs `aws sso login` when its SSO session expired; that
//! prompt shows as any device-code login's does (`daemon_login.rs`).
//! "Bedrock API key" picks a region, records it here, then takes the key as
//! every API key login does. Both list the region's models when they
//! finish. The profiles come from this process's AWS CLI, which runs with
//! the AWS settings the daemon's login and this session's requests use.

use rho_providers::{
    auth::{
        aws_login::AwsLogin, browser::BrowserAvailability, login_dispatch::InteractiveLoginMode,
    },
    model::catalog::LoginTarget,
    provider::{resolve_auth_mode, ProviderAuthKind},
};

use super::{App, ComposerMode, DefaultTerminal, Entry, PickerItem, PickerKeyHints, UiPicker};

/// Picker value for "no profile": the CLI's default credentials, or the
/// profile `AWS_PROFILE` selects. A listed profile of this very name is
/// left out of the picker rather than mistaken for it.
const ENVIRONMENT_PROFILE: &str = "_environment";

/// The region offered when nothing names one.
const FALLBACK_REGION: &str = "us-east-1";

/// Regions offered in the picker, besides the ones the AWS settings and
/// config name, which come first. Bedrock runs in more of them over time;
/// a region missing here is picked by setting `AWS_REGION` first.
const REGIONS: &[&str] = &[
    "us-east-1",
    "us-east-2",
    "us-west-2",
    "us-west-1",
    "ca-central-1",
    "sa-east-1",
    "mx-central-1",
    "eu-west-1",
    "eu-west-2",
    "eu-west-3",
    "eu-central-1",
    "eu-central-2",
    "eu-north-1",
    "eu-south-1",
    "eu-south-2",
    "ap-northeast-1",
    "ap-northeast-2",
    "ap-northeast-3",
    "ap-south-1",
    "ap-south-2",
    "ap-southeast-1",
    "ap-southeast-2",
    "ap-southeast-3",
    "ap-southeast-4",
    "ap-southeast-5",
    "ap-southeast-7",
    "ap-east-2",
    "me-central-1",
    "il-central-1",
    "us-gov-west-1",
    "us-gov-east-1",
];

/// Where a Bedrock login is while its picker is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BedrockStep {
    /// Choosing the AWS CLI profile of an AWS login.
    Profile { target: LoginTarget },
    /// Choosing the region; `profile` is the AWS login's (`None` for the
    /// environment's, and for an API key).
    Region {
        target: LoginTarget,
        profile: Option<String>,
    },
}

/// Whether `target` is an AWS login rather than a Bedrock API key.
fn is_aws_login(target: &LoginTarget) -> bool {
    resolve_auth_mode(&target.auth)
        .is_some_and(|(_, mode)| matches!(mode.auth_kind, ProviderAuthKind::AwsCli { .. }))
}

/// The profile picker's rows: the environment's choice, then each listed
/// profile in the CLI's order.
pub(super) fn profile_items(profiles: &[String]) -> Vec<PickerItem> {
    let mut items = vec![PickerItem {
        detail: Some("The AWS CLI's default credentials, or the profile AWS_PROFILE names.".into()),
        ..PickerItem::new("Default credentials".into(), ENVIRONMENT_PROFILE.into())
    }];
    items.extend(
        profiles
            .iter()
            .filter(|profile| profile.as_str() != ENVIRONMENT_PROFILE)
            .map(|profile| PickerItem::new(profile.clone(), profile.clone())),
    );
    items
}

/// The profile a picker row names: `None` for the environment's.
pub(super) fn profile_from_value(value: &str) -> Option<String> {
    (value != ENVIRONMENT_PROFILE).then(|| value.to_owned())
}

/// The region picker's rows: `first` (what config, then the AWS settings,
/// name), then the built-in list, without repeats.
pub(super) fn region_items(first: &[Option<&str>]) -> Vec<PickerItem> {
    let mut regions: Vec<&str> = Vec::new();
    for region in first
        .iter()
        .flatten()
        .copied()
        .chain(REGIONS.iter().copied())
    {
        if !regions.contains(&region) {
            regions.push(region);
        }
    }
    regions
        .into_iter()
        .map(|region| PickerItem::new(region.into(), region.into()))
        .collect()
}

/// The region a region picker focuses first.
pub(super) fn preferred_region<'a>(first: &[Option<&'a str>]) -> &'a str {
    first
        .iter()
        .flatten()
        .copied()
        .next()
        .unwrap_or(FALLBACK_REGION)
}

/// How `aws sso login` runs when the profile needs it: the browser
/// redirect where this machine has a browser, else the device code.
fn sso_mode() -> InteractiveLoginMode {
    match BrowserAvailability::from_process() {
        BrowserAvailability::Graphical => InteractiveLoginMode::Browser,
        BrowserAvailability::Headless => InteractiveLoginMode::Device,
    }
}

impl App {
    /// Starts `target`'s Bedrock login: an AWS login's profile picker, or
    /// an API key's region picker.
    pub(super) async fn start_bedrock_login(
        &mut self,
        target: LoginTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let Some(config) = self.config_or_error() else {
            self.set_status("login failed");
            return Ok(());
        };
        let (configured_region, configured_profile) = config
            .providers
            .bedrock_login()
            .map(|(region, profile)| (region.map(str::to_owned), profile.map(str::to_owned)))
            .unwrap_or_default();
        let cli = AwsLogin::for_store(self.credential_store.as_ref());
        if !is_aws_login(&target) {
            let region = cli.default_region(None).await;
            let first = [configured_region.as_deref(), region.as_deref()];
            self.open_bedrock_picker(
                BedrockStep::Region {
                    target,
                    profile: None,
                },
                region_items(&first),
                preferred_region(&first).to_owned(),
            );
            return Ok(());
        }
        self.set_status("asking the AWS CLI for profiles");
        self.paint(terminal)?;
        let profiles = match cli.profiles().await {
            Ok(profiles) => profiles,
            Err(error) => {
                self.insert_entry(&Entry::Error(format!(
                    "could not read the AWS CLI's profiles: {error}"
                )));
                self.set_status("login failed");
                return Ok(());
            }
        };
        let preferred = configured_profile.unwrap_or_else(|| ENVIRONMENT_PROFILE.to_owned());
        self.open_bedrock_picker(
            BedrockStep::Profile { target },
            profile_items(&profiles),
            preferred,
        );
        Ok(())
    }

    fn open_bedrock_picker(&mut self, step: BedrockStep, items: Vec<PickerItem>, focus: String) {
        let (title, status) = match &step {
            BedrockStep::Profile { .. } => ("Select AWS profile", "select AWS profile"),
            BedrockStep::Region { .. } => ("Select AWS region", "select AWS region for Bedrock"),
        };
        let mut picker =
            UiPicker::bedrock_login(title, items, step).with_key_hints(PickerKeyHints {
                tab: super::TabKey::CompleteFilter,
                ..Default::default()
            });
        App::restore_picker_position(&mut picker, &focus, String::new());
        if matches!(self.input_ui.composer(), ComposerMode::Picker(_)) {
            self.open_child_picker(picker);
        } else {
            self.input_ui.set_composer(ComposerMode::Picker(picker));
        }
        self.set_status(status);
    }

    /// A row of a Bedrock login's picker was chosen.
    pub(super) async fn submit_bedrock_selection(
        &mut self,
        value: &str,
        step: BedrockStep,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match step {
            BedrockStep::Profile { target } => {
                let profile = profile_from_value(value);
                self.set_status("asking the AWS CLI for the profile's region");
                self.paint(terminal)?;
                // The recorded region suits the recorded profile only.
                let configured = self.config_or_error().and_then(|config| {
                    let (region, recorded) = config.providers.bedrock_login()?;
                    (recorded == profile.as_deref())
                        .then(|| region.map(str::to_owned))
                        .flatten()
                });
                let region = AwsLogin::for_store(self.credential_store.as_ref())
                    .default_region(profile.as_deref())
                    .await;
                let first = [configured.as_deref(), region.as_deref()];
                self.open_bedrock_picker(
                    BedrockStep::Region { target, profile },
                    region_items(&first),
                    preferred_region(&first).to_owned(),
                );
                Ok(())
            }
            BedrockStep::Region { target, profile } => {
                self.submit_bedrock_region(target, profile, value.to_owned(), terminal)
                    .await
            }
        }
    }

    /// Records the region, and an AWS login's profile, as
    /// `[providers.aws-bedrock]`, as Ollama's login records its endpoint
    /// here, then signs in: the daemon runs the AWS login, which reads them
    /// back, or checks and saves the API key.
    async fn submit_bedrock_region(
        &mut self,
        target: LoginTarget,
        profile: Option<String>,
        region: String,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let aws_login = is_aws_login(&target);
        let recorded = self.info.services.config_repository.update(|config| {
            if aws_login {
                config
                    .providers
                    .set_bedrock_aws_login(profile.as_deref(), &region)?;
            } else {
                config.providers.set_bedrock_region(&region)?;
            }
            Ok::<_, anyhow::Error>(())
        });
        if let Err(error) = recorded.and_then(|recorded| recorded) {
            self.insert_entry(&Entry::Error(format!(
                "could not save the Bedrock settings: {error:#}"
            )));
            self.set_status("login failed");
            return Ok(());
        }
        crate::credential_store::AppCredentialStore::note_changed();
        let saved = match &profile {
            Some(profile) if aws_login => format!("profile {profile}, region {region}"),
            _ => format!("region {region}"),
        };
        self.insert_entry(&Entry::Notice(format!("saved AWS Bedrock {saved}")));
        if aws_login {
            return self
                .start_daemon_login(target, "AWS", sso_mode(), terminal)
                .await;
        }
        self.start_login_for_target(target, terminal).await
    }
}

#[cfg(test)]
#[path = "bedrock_login_tests.rs"]
mod tests;
