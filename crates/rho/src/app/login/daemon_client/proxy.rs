//! Terminal setup of the explicit CLIProxyAPI profile.

use std::io::{self, IsTerminal, Write};

use rho_protocol::{
    methods::{AuthKey, ModelRefresh},
    AuthKeyParams, ClientEnvironment, ModelRefreshOutcome, ModelRefreshParams, ModelRefreshTarget,
};

use crate::{
    app::{
        config_repository::ConfigRepository, daemon_cli, endpoint_login::ProxyLogin, secret_input,
    },
    config::{Config, ProxySetup},
    credential_store,
};

pub(in crate::app::login) async fn configure_proxy(
    repository: &ConfigRepository,
    config: &Config,
    mut setup: ProxySetup,
) -> anyhow::Result<()> {
    if repository.configured_path()? != Config::default_path()? {
        anyhow::bail!("CLIProxyAPI login requires the daemon's default config; omit --config");
    }
    setup = tokio::task::spawn_blocking(move || {
        if let Some(base) = answer("CLIProxyAPI base URL", setup.base())? {
            setup.set_base(&base)?;
        }
        if let Some(api) = answer("API (responses/chat-completions)", setup.api().as_str())? {
            setup.set_api(&api)?;
        }
        Ok::<_, anyhow::Error>(setup)
    })
    .await??;
    credential_store::activate_from_config(config, &repository.configured_path()?)?;
    let login = ProxyLogin::prepare(repository, setup)?;
    let key = secret_input::read_optional(login.prompt()).await?;
    let needs_store = login.needs_store(&key)?;
    let connection = daemon_cli::connect().await?;
    let client = &connection.client;
    if needs_store {
        super::ensure_store(client).await?;
        credential_store::activate_from_config(
            &repository.load()?,
            &repository.configured_path()?,
        )?;
    }
    let (target, _lock) = login.commit(repository, &key)?;
    let environment = ClientEnvironment::of_this_process();
    let refreshed = if key.is_empty() {
        client
            .request::<ModelRefresh>(&ModelRefreshParams {
                environment,
                only: Some(ModelRefreshTarget {
                    provider: target.provider,
                    auth: target.auth,
                }),
            })
            .await?
            .lists
    } else {
        let saved = client
            .request::<AuthKey>(&AuthKeyParams {
                auth: target.auth,
                key,
                environment,
            })
            .await
            .map_err(|error| login.key_failure(repository, &error.into()))?;
        if let Some(unchecked) = saved.unchecked {
            eprintln!(
                "saved the CLIProxyAPI key without checking it: {}",
                unchecked.message
            );
        }
        saved.refreshed
    };
    match refreshed.first().map(|list| &list.outcome) {
        Some(ModelRefreshOutcome::Refreshed { models }) => {
            eprintln!("configured CLIProxyAPI; {models} models available")
        }
        _ => eprintln!(
            "configured CLIProxyAPI but could not refresh models; check the endpoint and key"
        ),
    }
    Ok(())
}

fn answer(label: &str, default: &str) -> anyhow::Result<Option<String>> {
    if !crate::stdio::stdin_is_terminal() || !io::stderr().is_terminal() {
        anyhow::bail!("CLIProxyAPI setup requires an interactive terminal");
    }
    eprint!("{label} [{default}]: ");
    io::stderr().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 || line.contains('\x1b') {
        anyhow::bail!("cancelled");
    }
    let answer = line.trim();
    Ok((!answer.is_empty()).then(|| answer.to_owned()))
}
