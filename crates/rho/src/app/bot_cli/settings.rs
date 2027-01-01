//! The settings pages keep one selected bot. Each page rereads its values after an edit.

use anyhow::Context as _;
use clap::ValueEnum as _;
use rho_other_agents::permission::PermissionMode;
use rho_protocol::{
    methods, AgentRuntime, BotChannelCanReadParams, BotChannelLeadParams, Notifications,
    PermissionMode as Wire, SessionId, SessionListParams,
};
use rho_sessions::agent::LEAD_AGENT_ID;
use rho_tui::{pick_config, ConfigChoice};
use std::{collections::BTreeSet, path::PathBuf};

use super::{
    add_discord, added, apply, bot, can_read, choose_access, face, shown_folder, typed,
    BotChannelCommand, BotCommand, BotFaceName, BotLooks, BotServiceName, Selected, RESTART,
};
use crate::cli::{BotApprovalName, BotModeName};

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

async fn pick<T>(
    title: &str,
    choices: Vec<(ConfigChoice, T)>,
    current: &mut usize,
) -> anyhow::Result<Option<T>> {
    let (rows, mut actions): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
    let Some(index) = pick_config(title, rows, *current).await? else {
        return Ok(None);
    };
    *current = index;
    Ok(Some(actions.swap_remove(index)))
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
        let command = match pick(&title, rows, &mut current).await? {
            None => return Ok(()),
            Some(Setting::Name) => {
                let name = typed("Name: ").await?;
                if name.is_empty() {
                    continue;
                }
                BotCommand::Set {
                    looks: BotLooks {
                        name: Some(name),
                        face: None,
                    },
                }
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
                BotCommand::Set {
                    looks: BotLooks {
                        name: None,
                        face: Some(face),
                    },
                }
            }
            Some(Setting::Discord) => {
                let connected = bot.discord.is_some();
                let action = if connected {
                    "Disconnect Discord"
                } else {
                    "Connect Discord"
                };
                if pick_config("Discord", vec![row(action)], /*selected*/ 0)
                    .await?
                    .is_none()
                {
                    continue;
                }
                if !connected {
                    add_discord(client.rpc, Some(client.clone()), notifications).await?;
                    continue;
                }
                BotCommand::Rm {
                    service: Some(BotServiceName::Discord),
                    yes: false,
                }
            }
            Some(Setting::AddChannel) => BotCommand::Channel {
                command: Some(BotChannelCommand::Add { channel: None }),
            },
            Some(Setting::Channel(id)) => {
                channel_settings(client, &id).await?;
                continue;
            }
        };
        apply(client, command).await?;
    }
}

enum ChannelSetting {
    People,
    Approval(BotApprovalName, bool),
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
        let channel = ch.id;
        let work = ch.work_approval.is_none_or(|s| s.required);
        let posts = ch.post_approval.is_none_or(|s| s.required);
        let mode = ch.default_mode.unwrap_or(Wire::Auto);
        let shell = ch.shell_access.unwrap_or_default();
        let web = ch.web_access.unwrap_or_default();
        let bot_id = client.id.clone().context(RESTART)?;
        let status = BotChannelLeadParams::Status {
            bot_id,
            channel: channel.clone(),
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
                Edit::Approval(BotApprovalName::Work, !work),
            ),
            (
                toggle("Ask before posting", posts),
                Edit::Approval(BotApprovalName::Posts, !posts),
            ),
            (value("Default mode", mode_label(mode)), Edit::Mode),
            (toggle("Shell access", shell), Edit::Shell(!shell)),
            (toggle("Web access", web), Edit::Web(!web)),
            (value("Lead", lead_title), Edit::Lead),
            (
                value("Folders", ch.can_read.len().to_string()),
                Edit::Folders,
            ),
            (row("Remove channel"), Edit::Remove),
        ];
        let command = match pick(&title, rows, &mut current).await? {
            None => return Ok(()),
            Some(Edit::People) => {
                choose_access(client, id).await?;
                continue;
            }
            Some(Edit::Approval(what, required)) => BotCommand::Approval {
                channel,
                what: Some(what),
                required: Some(required),
            },
            Some(Edit::Mode) => {
                let modes = BotModeName::value_variants();
                let mut on = modes
                    .iter()
                    .position(|m| Wire::from(*m) == mode)
                    .unwrap_or_default();
                let choices = modes
                    .iter()
                    .map(|m| (row(mode_label((*m).into())), *m))
                    .collect();
                let Some(mode) = pick("Default mode", choices, &mut on).await? else {
                    continue;
                };
                BotCommand::Mode {
                    channel,
                    mode: Some(mode),
                }
            }
            Some(Edit::Shell(allowed)) => BotCommand::Shell {
                channel,
                allowed: Some(allowed),
            },
            Some(Edit::Web(allowed)) => BotCommand::Web {
                channel,
                allowed: Some(allowed),
            },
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
                BotCommand::Lead {
                    channel,
                    rm: next.is_none(),
                    session: next.map(|id| id.as_str().to_owned()),
                }
            }
            Some(Edit::Folders) => {
                catalog.folders(client, id).await?;
                continue;
            }
            Some(Edit::Remove) => {
                return apply(
                    client,
                    BotCommand::Channel {
                        command: Some(BotChannelCommand::Rm {
                            channel,
                            yes: false,
                        }),
                    },
                )
                .await
            }
        };
        apply(client, command).await?;
    }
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
