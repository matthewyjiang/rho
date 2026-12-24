//! An AWS login (`aws-login`, provider `aws-bedrock`) the daemon runs for
//! a client through `rho/auth/login`, as it runs any provider's login.
//!
//! The profile and region are `[providers.aws-bedrock]`'s, which the TUI's
//! `/login aws-bedrock`, or a frontend through `rho/config/table/set`,
//! writes first; without it the login signs in to the profile and region
//! the client's AWS settings select. The AWS CLI runs with the asking
//! client's AWS settings, as Bedrock's requests do. When the CLI already
//! exports credentials for the profile the login finishes without a prompt;
//! when the profile's IAM Identity Center session expired it runs
//! `aws sso login --no-browser` (with `--use-device-code` for the device
//! code flow), whose link and code reach the client as the login's prompt
//! (`rho_providers::auth::aws_login`). It saves no credential: it records
//! the profile and region, lists the region's models, and tells every
//! session, as a saved key does (`logins.rs`).

use std::sync::Arc;

use rho_protocol::{LoginFlow, LoginOutcome, LoginRelay, ModelListRefresh};
use rho_providers::{auth::aws_login::AwsLogin, credentials::CredentialStore};
use rho_sdk::CancellationToken;

use super::{
    auth::{credentials_changed, off_workers, repository},
    logins::{drive_login, Slot},
    models::refresh_after_sign_in,
    sessions::Sessions,
};
use crate::{
    app::{
        credential_writes,
        login::relay_wire::{flow_from_wire, prompt_to_wire},
    },
    config::Config,
    credential_store::AppCredentialStore,
};

/// What an AWS login signs in to.
struct Settings {
    profile: Option<String>,
    region: String,
    /// The config already records this profile and region.
    recorded: bool,
}

/// Runs one AWS login to its end and tells its client how it ended: the
/// CLI's checks and any `aws sso login` stop when the login is cancelled
/// or its client leaves; recording it does not.
pub(super) async fn run(
    auth: &'static str,
    credentials: Arc<dyn CredentialStore>,
    flow: LoginFlow,
    cancel: CancellationToken,
    relay: LoginRelay,
    slot: Slot,
    sessions: Arc<Sessions>,
) {
    let cli = AwsLogin::for_store(credentials.as_ref());
    drive_login(
        slot,
        cancel,
        relay,
        auth,
        async |relay: &LoginRelay| {
            let failed = |message: String| LoginOutcome::Failed {
                message: format!("the AWS login failed: {message}"),
            };
            let settings = settings(&cli).await.map_err(failed)?;
            cli.sign_in(
                settings.profile.as_deref(),
                flow_from_wire(flow),
                |prompt| relay.prompt(prompt_to_wire(prompt)),
            )
            .await
            .map_err(|error| failed(error.to_string()))?;
            Ok(settings)
        },
        async |settings| {
            record(auth, settings, credentials.as_ref(), &sessions)
                .await
                .map_err(|message| LoginOutcome::Failed { message })
        },
    )
    .await;
}

/// The profile and region `[providers.aws-bedrock]` records, the region
/// falling back to the one the AWS settings select for the profile.
async fn settings(cli: &AwsLogin) -> Result<Settings, String> {
    let config = off_workers(|| repository().load())
        .await
        .map_err(|error| error.message)?
        .map_err(|error| format!("could not load config: {error:#}"))?;
    let (region, profile) = config
        .providers
        .bedrock_login()
        .map(|(region, profile)| (region.map(str::to_owned), profile.map(str::to_owned)))
        .unwrap_or_default();
    if let Some(region) = region {
        return Ok(Settings {
            profile,
            region,
            recorded: true,
        });
    }
    let region = cli.default_region(profile.as_deref()).await.ok_or(
        "no AWS region; choose one with /login aws-bedrock, set region under [providers.aws-bedrock], or set AWS_REGION",
    )?;
    Ok(Settings {
        profile,
        region,
        recorded: false,
    })
}

/// Records the login as `[providers.aws-bedrock]`, unless it is already,
/// lists the region's models with it, and tells every session. The
/// fetches' reports once recorded, or why recording failed, for a person.
async fn record(
    auth: &'static str,
    settings: Settings,
    credentials: &dyn CredentialStore,
    sessions: &Sessions,
) -> Result<Vec<ModelListRefresh>, String> {
    let recorded = off_workers(move || -> anyhow::Result<Config> {
        credential_writes::load_config_and_store(&repository())?;
        if !settings.recorded {
            repository().update(|config| {
                config
                    .providers
                    .set_bedrock_aws_login(settings.profile.as_deref(), &settings.region)
            })??;
        }
        // Sessions build from config, and its record may be the one this
        // login checked; either way they sign in again.
        AppCredentialStore::note_changed();
        repository().load()
    })
    .await;
    let recorded = match recorded {
        Ok(Ok(config)) => {
            tracing::info!(auth, "AWS login recorded");
            Ok(refresh_after_sign_in(auth, credentials, &config).await)
        }
        Ok(Err(error)) => {
            tracing::warn!(auth, "could not record an AWS login: {error:#}");
            Err(format!("could not record the AWS login: {error:#}"))
        }
        Err(error) => Err(error.message),
    };
    credentials_changed(sessions).await;
    recorded
}
