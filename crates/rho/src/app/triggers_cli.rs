//! `rho triggers`: the triggers of the running Rho, from a shell.

use std::io::Read as _;

use rho_protocol::{
    methods, Client, ClientError, DaemonFeature, SessionId, Trigger, TriggerList, TriggerTarget,
    TriggersListParams, TriggersPauseParams, TriggersRemoveParams, TriggersRunParams,
    TriggersSaveParams,
};

use super::{
    daemon_cli::{self, Reach},
    sessions_cli,
    triggers::{added, facts, ran, time_of, when, why_failed, Standing},
};
use crate::{cli::TriggersCommand, daemon::ConnectAs, subagent::unix_now_secs};

/// Runs `command`; without one, lists, as JSON when `json`.
pub(super) async fn run(command: Option<TriggersCommand>, json: bool) -> anyhow::Result<()> {
    let command = command.unwrap_or(TriggersCommand::List { json });
    // Checked before a daemon is asked, or started.
    if let TriggersCommand::Run { stdin: false, .. } = &command {
        if crate::stdio::stdin_is_redirected() {
            anyhow::bail!(
                "stdin is redirected but --stdin was not set; pass --stdin to send it, or add </dev/null to run without it"
            );
        }
    }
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
            check,
            session,
        } => {
            let folder = std::env::current_dir()?;
            let target = match session {
                Some(prefix) => TriggerTarget::Session {
                    session: SessionId::new(sessions_cli::resolve_candidate(&folder, &prefix)?.id),
                },
                None => TriggerTarget::Workspace { path: folder },
            };
            let mut trigger = Trigger::new(name, prompt.join(" "), target);
            trigger.when = time_of(every.as_deref(), at.as_deref()).map_err(anyhow::Error::msg)?;
            trigger.check = check;
            let params = TriggersSaveParams::new(trigger.clone());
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
    if !client.daemon_features().contains(&DaemonFeature::Triggers) {
        anyhow::bail!(
            "the Rho that runs is older than this one and has no triggers; run `rho daemon restart` once its jobs finish, then try again"
        );
    }
    Ok(client)
}

async fn pause(client: &Client, name: &str, paused: bool) -> anyhow::Result<()> {
    let params = TriggersPauseParams::new(name, paused);
    client.request::<methods::TriggersPause>(&params).await?;
    Ok(())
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
/// it runs and when it does and did. A third says what went wrong.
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
