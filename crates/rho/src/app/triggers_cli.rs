//! `rho triggers`: the triggers of the running Rho, from a shell.

use std::io::Read as _;

use rho_protocol::{
    methods, Client, ClientError, DaemonFeature, SessionId, Trigger, TriggerList, TriggerTarget,
    TriggersListParams, TriggersPauseParams, TriggersRemoveParams, TriggersRunParams,
    TriggersSaveParams,
};

use anyhow::Context as _;

use super::{
    daemon_cli::{self, Reach},
    sessions_cli,
    triggers::{added, facts, ran, time_of, when, why_failed, Standing},
};
use crate::{
    caller_context::SESSION_ID_ENV, cli::TriggersCommand, daemon::ConnectAs,
    subagent::unix_now_secs,
};

/// Runs `command`; without one, lists, as JSON when `json`.
pub(super) async fn run(command: Option<TriggersCommand>, json: bool) -> anyhow::Result<()> {
    let command = command.unwrap_or(TriggersCommand::List { json });
    let client = connect().await?;
    ask(&client, command)
        .await
        .map_err(|error| match error.downcast::<ClientError>() {
            Ok(error) => anyhow::Error::msg(why_failed(error)),
            Err(error) => error,
        })
}

async fn ask(client: &Client, command: TriggersCommand) -> anyhow::Result<()> {
    match command {
        TriggersCommand::List { json } => {
            let params = TriggersListParams::default();
            let list = client.request::<methods::TriggersList>(&params).await?;
            match json {
                true => println!("{}", serde_json::to_string_pretty(&list)?),
                false => print!("{}", text(&list, unix_now_secs(), &chrono::Local)),
            }
        }
        TriggersCommand::Add {
            name,
            prompt,
            every,
            at,
            once,
            check,
            session,
            daily_limit,
            agent,
            permission_mode,
        } => {
            // Clap takes a prompt immediately after bare --once as its optional
            // timestamp. With no other prompt, a valid time still needs one.
            let (once, prompt) = match (once, prompt.is_empty()) {
                (Some(Some(word)), true)
                    if every.is_some()
                        && check.is_some()
                        && chrono::DateTime::parse_from_rfc3339(&word).is_err() =>
                {
                    (Some(None), word)
                }
                (_, true) => anyhow::bail!("give the trigger a prompt before --once"),
                (once, false) => (once, prompt.join(" ")),
            };
            if once.is_some() {
                needs(
                    client,
                    &DaemonFeature::TriggerOnce,
                    "does not support one-time triggers",
                )?;
            }
            if daily_limit.is_some() {
                needs(
                    client,
                    &DaemonFeature::TriggerDailyLimit,
                    "keeps no trigger's own daily limit",
                )?;
            }
            if agent.is_some() || permission_mode.is_some() {
                needs(
                    client,
                    &DaemonFeature::TriggerAgentAndMode,
                    "takes no agent or permission mode for a trigger",
                )?;
            }
            let folder = std::env::current_dir()?;
            let target = match session {
                Some(prefix) => TriggerTarget::Session {
                    session: SessionId::new(sessions_cli::resolve_candidate(&folder, &prefix)?.id),
                },
                None => TriggerTarget::Workspace { path: folder },
            };
            let mut trigger = Trigger::new(name, prompt, target);
            trigger.when = time_of(
                every.as_deref(),
                at.as_deref(),
                once.as_ref().map(|at| at.as_deref()),
            )
            .map_err(anyhow::Error::msg)?;
            trigger.check = check;
            trigger.daily_limit = daily_limit;
            (trigger.agent, trigger.permission_mode) = (agent, permission_mode);
            let session = calling_session()?;
            if session.is_some() {
                // As the `trigger` tool: one a person paused stays so.
                trigger.paused = is_paused(client, &trigger.name).await?;
            }
            let params = TriggersSaveParams::new(trigger.clone()).asked_by(session);
            let saved = client.request::<methods::TriggersSave>(&params).await?;
            println!("{}", added(&trigger, saved.printed.as_deref()));
        }
        TriggersCommand::Run { name, stdin } => {
            let text = stdin.then(read_stdin).transpose()?;
            let params = TriggersRunParams::new(name, text);
            let answer = client.request::<methods::TriggersRun>(&params).await?;
            println!("{}", ran(&answer));
        }
        TriggersCommand::Pause { name } => {
            pause(client, &name, /*paused*/ true).await?;
            println!("Paused trigger {name}");
        }
        TriggersCommand::Resume { name } => {
            pause(client, &name, /*paused*/ false).await?;
            println!("Resumed trigger {name}");
        }
        TriggersCommand::Rm { name } => {
            let params = TriggersRemoveParams::new(name.clone());
            client.request::<methods::TriggersRemove>(&params).await?;
            println!("Removed trigger {name}");
        }
    }
    Ok(())
}

async fn connect() -> anyhow::Result<Client> {
    // A frontend's connection, which alone may change what runs by itself.
    let connection = daemon_cli::connect_with(Reach::StartIfNeeded, ConnectAs::Frontend).await?;
    let client = connection.client;
    needs(&client, &DaemonFeature::Triggers, "has no triggers")?;
    Ok(client)
}

/// Refuses a daemon without `feature`, which then `lacks` what was asked.
fn needs(client: &Client, feature: &DaemonFeature, lacks: &str) -> anyhow::Result<()> {
    if !client.daemon_features().contains(feature) {
        anyhow::bail!(
            "the Rho that runs is older than this one and {lacks}; run `rho daemon restart` once its jobs finish, then try again"
        );
    }
    Ok(())
}

async fn pause(client: &Client, name: &str, paused: bool) -> anyhow::Result<()> {
    let params = TriggersPauseParams::new(name, paused).asked_by(calling_session()?);
    client.request::<methods::TriggersPause>(&params).await?;
    Ok(())
}

async fn is_paused(client: &Client, name: &str) -> anyhow::Result<bool> {
    let params = TriggersListParams::default();
    let list = client.request::<methods::TriggersList>(&params).await?;
    let mut triggers = list.triggers.into_iter().map(|listed| listed.trigger);
    Ok(triggers.any(|trigger| trigger.name == name && trigger.paused))
}

/// The session whose agent runs this command, as Rho names it to each command
/// it runs for one; `None` for a person's.
fn calling_session() -> anyhow::Result<Option<SessionId>> {
    match std::env::var(SESSION_ID_ENV) {
        Ok(session) => Ok(Some(SessionId::new(session))),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).context(SESSION_ID_ENV),
    }
}

fn read_stdin() -> anyhow::Result<String> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    if text.trim().is_empty() {
        anyhow::bail!("there was no text on stdin");
    }
    Ok(text)
}

/// Two lines a trigger: its name, when it runs and how it stands, then where
/// it runs and when it does and did. A third says what went wrong, or why it asks.
fn text<Z: chrono::TimeZone>(list: &TriggerList, now: u64, zone: &Z) -> String {
    if list.triggers.is_empty() {
        return "no triggers\n".to_owned();
    }
    let name_width = widest(
        list.triggers
            .iter()
            .map(|listed| listed.trigger.name.as_str()),
    );
    let times: Vec<_> = list
        .triggers
        .iter()
        .map(|listed| when(listed.trigger.when.as_ref()))
        .collect();
    let time_width = widest(times.iter().map(String::as_str));
    let mut text = String::new();
    for (listed, time) in list.triggers.iter().zip(&times) {
        let name = &listed.trigger.name;
        let standing = Standing::of(listed);
        text += &format!(
            "{name:<name_width$}  {time:<time_width$}  {}\n  {}\n",
            standing.label(),
            facts(listed, now, zone).join(" · ")
        );
        if let Some(why) = standing.why(now, zone) {
            text += &format!("  {}\n", why.trim_end().replace('\n', "\n  "));
        }
    }
    text
}

fn widest<'a>(texts: impl Iterator<Item = &'a str>) -> usize {
    texts.map(|text| text.chars().count()).max().unwrap_or(0)
}

#[cfg(test)]
#[path = "triggers_cli_tests.rs"]
mod tests;
