//! The settings pages keep one selected bot. Each page rereads its values after an edit.

use super::super::inline_rows::{pick, Back, ConfigChoice};
use anyhow::Context as _;
use clap::ValueEnum as _;
use rho_other_agents::permission::PermissionMode;
use rho_protocol::{
    methods, AgentRuntime, BotChannelCanReadParams, BotChannelLeadParams, Notifications,
    PermissionMode as Wire, SessionId, SessionListParams,
};
use rho_sessions::agent::LEAD_AGENT_ID;
use std::{collections::BTreeSet, path::PathBuf};

use super::{
    add_discord, added,
    approval::{self, Approval},
    bot, can_read, choices, choose_access, face, mode, remove_channel, remove_discord, set_looks,
    set_up_channel, shell, shown_folder, typed, web, BotFaceName, Selected, RESTART,
};

fn back(error: anyhow::Error) -> anyhow::Result<()> {
    error.downcast::<Back>().map(drop)
}

fn row(label: impl Into<String>) -> ConfigChoice {
    ConfigChoice {
        label: label.into(),
        ..Default::default()
    }
}

fn value(label: &str, current: impl Into<String>) -> ConfigChoice {
    ConfigChoice {
        value: Some(current.into()),
        ..row(label)
    }
}

enum Setting {
    Name,
    Face,
    Discord,
    AddChannel,
    Channel(String),
}

pub(super) async fn run(
    client: &Selected<'_>,
    notifications: &mut Notifications,
) -> anyhow::Result<()> {
    let mut current = 0;
    loop {
        let bot = bot(client).await?;
        let title = format!("{} · Settings", bot.name);
        let look = bot.look.as_ref().map_or_else(
            || format!("{:?}", bot.face),
            |look| look.shape.as_str().to_owned(),
        );
        let mut rows = vec![
            (value("Name", bot.name), Setting::Name),
            (value("Face", look), Setting::Face),
        ];
        let account = bot.discord.as_ref().map_or_else(
            || "Not connected".to_owned(),
            |discord| format!("Connected as {}", discord.owner),
        );
        rows.push((value("Discord", account), Setting::Discord));
        if let Some(discord) = &bot.discord {
            let channel_row = |label| ConfigChoice {
                section: Some("Channels".into()),
                ..row(label)
            };
            for channel in &discord.channels {
                rows.push((
                    channel_row(format!("#{} · {}", channel.name, channel.server.name)),
                    Setting::Channel(channel.id.clone()),
                ));
            }
            rows.push((channel_row("+ Add channel".into()), Setting::AddChannel));
        }
        let edited = match pick(&title, rows, &mut current).await? {
            None => return Ok(()),
            Some(Setting::Name) => {
                let name = typed("Name: ").await?;
                if name.is_empty() {
                    continue;
                }
                set_looks(client, Some(name), /*look*/ None).await
            }
            Some(Setting::Face) => {
                let faces = BotFaceName::value_variants();
                let mut on = faces
                    .iter()
                    .position(|f| face(*f) == bot.face)
                    .unwrap_or_default();
                let choices = faces.iter().map(|f| (row(format!("{f:?}")), *f)).collect();
                let Some(face) = pick("Face", choices, &mut on).await? else {
                    continue;
                };
                set_looks(client, /*name*/ None, Some(face)).await
            }
            Some(Setting::Discord) => {
                let choices = match bot.discord {
                    Some(_) => vec![
                        (row("Replace token"), Discord::Connect),
                        (row("Disconnect Discord"), Discord::Disconnect),
                    ],
                    None => vec![(row("Connect Discord"), Discord::Connect)],
                };
                match pick("Discord", choices, &mut 0).await? {
                    Some(Discord::Connect) => add_discord(client, notifications).await,
                    Some(Discord::Disconnect) => remove_discord(client).await,
                    None => continue,
                }
            }
            Some(Setting::AddChannel) => match choices(client).await {
                Ok(channels) => set_up_channel(client, channels).await,
                Err(error) => Err(error),
            },
            Some(Setting::Channel(id)) => {
                channel_settings(client, &id).await?;
                continue;
            }
        };
        edited.or_else(back)?;
    }
}

#[derive(Clone, Copy)]
enum Discord {
    /// Signs in with a token, in place of any it has.
    Connect,
    Disconnect,
}

enum ChannelSetting {
    People,
    Approval(Approval, bool),
    Mode,
    Shell(bool),
    Web(bool),
    Lead,
    Folders,
    Remove,
}

fn toggle(label: &str, enabled: bool) -> ConfigChoice {
    value(label, if enabled { "On" } else { "Off" })
}

fn mode_label(mode: Wire) -> &'static str {
    PermissionMode::try_from(mode).map_or("Unknown", PermissionMode::label)
}

async fn channel_settings(client: &Selected<'_>, id: &str) -> anyhow::Result<()> {
    use ChannelSetting as Edit;
    let mut current = 0;
    let catalog = Catalog::read(client).await?;
    loop {
        let ch = added(client, id).await?;
        let title = format!("#{} · {}", ch.name, ch.server.name);
        let work = ch.work_approval.as_ref().is_none_or(|s| s.required);
        let posts = ch.post_approval.as_ref().is_none_or(|s| s.required);
        let default_mode = ch.default_mode.unwrap_or(Wire::Auto);
        let has_shell = ch.shell_access.unwrap_or_default();
        let has_web = ch.web_access.unwrap_or_default();
        let bot_id = client.id.clone().context(RESTART)?;
        let status = BotChannelLeadParams::Status {
            bot_id,
            channel: ch.id.clone(),
        };
        let lead = client
            .rpc
            .request::<methods::BotChannelLead>(&status)
            .await?
            .session;
        let lead_title = lead.as_ref().map_or("No lead", |id| {
            catalog
                .leads
                .iter()
                .find(|(_, session)| session == id)
                .map_or(id.as_str(), |(title, _)| title.as_str())
        });
        let rows = vec![
            (value("People", ch.accounts.len().to_string()), Edit::People),
            (
                toggle("Ask before work starts", work),
                Edit::Approval(Approval::Work, !work),
            ),
            (
                toggle("Ask before posting", posts),
                Edit::Approval(Approval::Posts, !posts),
            ),
            (value("Default mode", mode_label(default_mode)), Edit::Mode),
            (toggle("Shell access", has_shell), Edit::Shell(!has_shell)),
            (toggle("Web access", has_web), Edit::Web(!has_web)),
            (value("Lead", lead_title), Edit::Lead),
            (
                value("Folders", ch.can_read.len().to_string()),
                Edit::Folders,
            ),
            (row("Remove channel"), Edit::Remove),
        ];
        match pick(&title, rows, &mut current).await? {
            None => return Ok(()),
            Some(Edit::People) => {
                choose_access(client, id).await.or_else(back)?;
            }
            Some(Edit::Approval(what, required)) => {
                println!("{}", approval::set(client, &ch, what, required).await?);
            }
            Some(Edit::Mode) => {
                let mut on = mode::MODES
                    .iter()
                    .position(|mode| *mode == default_mode)
                    .unwrap_or_default();
                let choices = mode::MODES
                    .iter()
                    .map(|mode| (row(mode_label(*mode)), *mode))
                    .collect();
                let Some(chosen) = pick("Default mode", choices, &mut on).await? else {
                    continue;
                };
                println!("{}", mode::set(client, &ch, chosen).await?);
            }
            Some(Edit::Shell(allowed)) => {
                println!("{}", shell::set(client, &ch, allowed).await?);
            }
            Some(Edit::Web(allowed)) => {
                println!("{}", web::set(client, &ch, allowed).await?);
            }
            Some(Edit::Lead) => {
                let mut choices = vec![(row("No lead"), None)];
                choices.extend(
                    catalog
                        .leads
                        .iter()
                        .map(|(title, id)| (row(title), Some(id.clone()))),
                );
                let mut on = choices
                    .iter()
                    .position(|(_, id)| *id == lead)
                    .unwrap_or_default();
                let Some(next) = pick("Lead", choices, &mut on).await? else {
                    continue;
                };
                if next == lead {
                    continue;
                }
                set_lead(client, ch.id, next).await?;
            }
            Some(Edit::Folders) => {
                catalog.folders(client, id).await?;
            }
            Some(Edit::Remove) => return remove_channel(client, &ch).await,
        }
    }
}

/// Designates `lead` as the one that approved requests from `channel` go to,
/// or nobody.
async fn set_lead(
    client: &Selected<'_>,
    channel: String,
    lead: Option<SessionId>,
) -> anyhow::Result<()> {
    let bot_id = client.id.clone().context(RESTART)?;
    let params = match lead {
        Some(session) => BotChannelLeadParams::Set {
            bot_id,
            channel,
            session,
        },
        None => BotChannelLeadParams::Remove { bot_id, channel },
    };
    let lead = client
        .rpc
        .request::<methods::BotChannelLead>(&params)
        .await?;
    match lead.session {
        Some(session) => println!("{}", session.as_str()),
        None => println!("No lead designated"),
    }
    Ok(())
}

#[derive(Default)]
struct Catalog {
    leads: Vec<(String, SessionId)>,
    projects: BTreeSet<PathBuf>,
}

impl Catalog {
    async fn read(client: &Selected<'_>) -> anyhow::Result<Self> {
        let mut catalog = Self::default();
        let mut params = SessionListParams::default();
        loop {
            let page = client
                .rpc
                .request::<methods::SessionListDetailed>(&params)
                .await?;
            for saved in page.sessions {
                let session = saved.summary;
                if saved.agent.as_deref() == Some(LEAD_AGENT_ID)
                    && matches!(saved.engine, None | Some(AgentRuntime::Rho))
                {
                    let title = session
                        .title
                        .or(session.first_user_message)
                        .unwrap_or_else(|| session.cwd.display().to_string());
                    catalog.leads.push((title, session.session));
                }
                catalog.projects.insert(session.cwd);
            }
            params.cursor = page.next_cursor;
            if params.cursor.is_none() {
                return Ok(catalog);
            }
        }
    }

    async fn folders(&self, client: &Selected<'_>, channel: &str) -> anyhow::Result<()> {
        let home = rho_other_agents::paths::home_dir();
        let mut current = 0;
        loop {
            let shared = added(client, channel).await?.can_read;
            let mut choices = vec![(row("+ Add folder"), None)];
            for folder in &shared {
                let path = shown_folder(&folder.path, home.as_deref());
                let label = folder.machine.as_ref().map_or(path.clone(), |m| {
                    format!("{}:{}", m.name, folder.path.display())
                });
                choices.push((row(format!("Stop sharing {label}")), Some(folder)));
            }
            match pick("Folders", choices, &mut current).await? {
                None => return Ok(()),
                Some(Some(folder)) => {
                    let mut params = BotChannelCanReadParams::new(
                        channel,
                        folder.path.clone(),
                        /*allowed*/ false,
                    );
                    params.bot_id = client.id.clone();
                    if let Some(machine) = &folder.machine {
                        params = params.on(machine.id.clone());
                    }
                    client
                        .rpc
                        .request::<methods::BotChannelCanRead>(&params)
                        .await?;
                }
                Some(None) => {
                    let mut projects = vec![(row("Folder (path or machine:folder)"), None)];
                    projects.extend(
                        self.projects
                            .iter()
                            .filter(|path| {
                                !shared
                                    .iter()
                                    .any(|f| f.machine.is_none() && f.path == **path)
                            })
                            .map(|path| {
                                (
                                    ConfigChoice {
                                        detail: Some(path.display().to_string()),
                                        ..row(shown_folder(path, home.as_deref()))
                                    },
                                    Some(path.clone()),
                                )
                            }),
                    );
                    let path = match pick("+ Add folder", projects, &mut 0).await? {
                        None => continue,
                        Some(Some(path)) => path,
                        Some(None) => {
                            let path = typed("Folder (path or machine:folder): ").await?;
                            if path.is_empty() {
                                continue;
                            }
                            path.into()
                        }
                    };
                    can_read(client, channel, &path).await?;
                }
            }
        }
    }
}
