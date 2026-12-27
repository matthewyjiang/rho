//! `rho bot`: the machine's bot, from a shell.

use std::{
    io::IsTerminal as _,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use crossterm::style::Stylize;
use futures_util::FutureExt as _;
use rho_protocol::{
    methods, Bot, BotAccount, BotAddParams, BotChannel, BotChannelCanReadParams,
    BotChannelLeadParams, BotChannelLevelParams, BotChannelParams, BotChannelWebAccessParams,
    BotChannelsParams, BotConnection, BotDiscord, BotDiscordAddParams, BotDiscordRemoveParams,
    BotFace, BotFolder, BotGetParams, BotId, BotLevel, BotOpenParams, BotPart, BotRemoval,
    BotRemovalParams, BotRemoveParams, BotSetParams, BotState, BotVisibleChannel, Client,
    ClientError, DaemonFeature, DaemonIdentity, DaemonNotification, MeshListParams, Notifications,
    SecretValue, SessionId,
};
use rho_providers::auth::browser::{self, BrowserAvailability};

use super::{
    automation::AutomationExit,
    automation_protocol::TerminalReason,
    bot::Refused,
    daemon_cli::{self, Reach},
    inline_rows::{choose, Turn},
    machines_cli::shown_folder,
    secret_input,
};
use crate::{
    caller_context::SESSION_ID_ENV,
    cli::{BotChannelCommand, BotCommand, BotFaceName, BotLevelName, BotServiceName},
    daemon::{ConnectAs, Connection},
    presentation::label::plural,
    stdio::stdin_is_terminal,
};

mod approval;
mod mode;

/// Where an app is created and its token copied.
const APPS: &str = "https://discord.com/developers/applications";

/// Ends `rho bot add` in a script when the bot is added but not connected
/// yet: `EX_TEMPFAIL` of `sysexits.h`, for what a later try can settle.
const NOT_YET: u8 = 75;

const REMOVED: &str = "the bot was removed meanwhile";

/// Whether a person can choose from rows here.
fn in_terminal() -> bool {
    !of_an_agent() && stdin_is_terminal() && std::io::stdout().is_terminal()
}

/// Whether this runs in the shell of an agent's session, or in what one
/// started, such as a tmux server. The daemon names its sessions there; a
/// `rho run` outside it names none.
fn of_an_agent() -> bool {
    std::env::var_os(SESSION_ID_ENV).is_some()
}

/// What `command` does that only a person may: it lets the bot reach more, or
/// others reach it, or removes what was said. An agent could be talked into
/// it by what it reads. Only the owner may even see a designated lead.
fn for_a_person(command: &BotCommand) -> Option<&'static str> {
    match command {
        BotCommand::Add { service: None, .. } => Some("add a bot"),
        BotCommand::Add {
            service: Some(BotServiceName::Discord),
            ..
        } => Some("put the bot on Discord"),
        BotCommand::Rm { service: None, .. } => Some("delete the bot"),
        BotCommand::Rm {
            service: Some(BotServiceName::Discord),
            ..
        } => Some("take the bot off Discord"),
        BotCommand::Channel {
            command: Some(BotChannelCommand::Add { .. }),
        } => Some("add a channel"),
        BotCommand::Channel {
            command: Some(BotChannelCommand::Rm { .. }),
        } => Some("remove a channel"),
        BotCommand::Access {
            level: Some(BotLevelName::Ask | BotLevelName::Work),
            ..
        } => Some("give someone access"),
        BotCommand::Lead { .. } => Some("see or change a channel's lead"),
        BotCommand::Approval { what: Some(_), .. } => Some("change what needs approval"),
        BotCommand::Mode { mode: Some(_), .. } => Some("change the mode work runs in"),
        BotCommand::Web {
            allowed: Some(_), ..
        } => Some("change web access"),
        BotCommand::CanRead { rm: false, .. } => Some("let the bot read a folder"),
        BotCommand::Access {
            level: Some(BotLevelName::None) | None,
            ..
        }
        | BotCommand::Approval { what: None, .. }
        | BotCommand::Mode { mode: None, .. }
        | BotCommand::Web { allowed: None, .. }
        | BotCommand::CanRead { rm: true, .. }
        | BotCommand::Channel { command: None }
        | BotCommand::List
        | BotCommand::Chat
        | BotCommand::Set { .. } => None,
    }
}

/// Runs `command`; without one, shows the bot, as JSON when `json`.
pub(super) async fn run(
    command: Option<BotCommand>,
    json: bool,
    id: Option<&str>,
) -> anyhow::Result<()> {
    let refused = command.as_ref().and_then(for_a_person);
    if let Some(what) = refused.filter(|_| of_an_agent()) {
        anyhow::bail!("An agent can't {what}. Do it in Settings, or in a terminal of your own.");
    }
    let mut rho = connect().await?;
    ask(&mut rho, command, json, id)
        .await
        .map_err(|error| match error.downcast::<ClientError>() {
            Ok(error) => plain(error),
            Err(error) => error,
        })
}

/// What helps when the Rho that runs lacks what this one has.
const RESTART: &str = "run `rho daemon restart` once its jobs finish, then try again";

async fn connect() -> anyhow::Result<Connection> {
    // A frontend's connection, which alone may change what others can ask.
    let rho = daemon_cli::connect_with(Reach::StartIfNeeded, ConnectAs::Frontend).await?;
    if !rho.client.daemon_features().contains(&DaemonFeature::Bot) {
        anyhow::bail!("the Rho that runs is older than this one and has no bot; {RESTART}");
    }
    Ok(rho)
}

async fn ask(
    rho: &mut Connection,
    command: Option<BotCommand>,
    json: bool,
    id: Option<&str>,
) -> anyhow::Result<()> {
    let command = command.unwrap_or(BotCommand::List);
    if matches!(command, BotCommand::List) {
        anyhow::ensure!(id.is_none(), "`rho bot list` shows all bots; omit --id");
        let state = state(&rho.client).await?;
        match json {
            true => println!("{}", serde_json::to_string_pretty(&state)?),
            false => print!("{}", text(&state)),
        }
        return Ok(());
    };
    let client = &rho.client;
    let multiple = client
        .daemon_features()
        .contains(&DaemonFeature::MultipleBots);
    if let BotCommand::Add {
        service: None,
        looks,
    } = command
    {
        anyhow::ensure!(id.is_none(), "omit --id to create a new bot");
        let name = match looks.name {
            Some(name) => name,
            None if in_terminal() => typed("Name: ").await?,
            None => anyhow::bail!("name the bot with `--name`"),
        };
        let mut params = BotAddParams::new(name, looks.face.map(face).unwrap_or_default());
        if multiple {
            params = params.additional();
        }
        let added = client.request::<methods::BotAdd>(&params).await?;
        let (bot, chat) = if multiple {
            let [entry] = added.bots.as_slice() else {
                anyhow::bail!("daemon didn't return the new bot")
            };
            (
                entry.bot.as_ref(),
                format!("rho bot --id {} chat", entry.id),
            )
        } else {
            (added.bot.as_ref(), "rho bot chat".to_owned())
        };
        println!("Added {}", bot.context(REMOVED)?.name);
        println!("Talk to it with {}", chat.cyan());
        return Ok(());
    }
    let selected = Selected::resolve(client, id).await?;
    if matches!(
        command,
        BotCommand::Add {
            service: Some(_),
            ..
        }
    ) {
        anyhow::ensure!(
            multiple || selected.is_some(),
            "the running daemon cannot safely create a bot from Discord; {RESTART}"
        );
        return add_discord(client, selected, &mut rho.notifications).await;
    }
    let client = &selected.ok_or(Refused::NoBot)?;
    match command {
        BotCommand::List | BotCommand::Add { .. } | BotCommand::Chat => unreachable!(),
        BotCommand::Set { looks } => {
            let mut params = BotSetParams::new(looks.name, looks.face.map(face));
            if params == BotSetParams::default() {
                anyhow::bail!("say what to change, with `--name` or `--face`");
            }
            params.bot_id = client.id.clone();
            let set = client.rpc.request::<methods::BotSet>(&params).await?;
            println!("Changed {}", bot(client).await?.name);
            if let Some(why) = set.discord_picture_failed {
                println!("Discord didn't take the picture: {why}");
            }
        }
        BotCommand::Rm { service: None, yes } => {
            let name = bot(client).await?.name;
            if yes || agreed(client, BotPart::Whole, &format!("Delete {name}?")).await? {
                let mut params = BotRemoveParams::default();
                params.bot_id = client.id.clone();
                client.rpc.request::<methods::BotRemove>(&params).await?;
                println!("Deleted {name}");
            }
        }
        BotCommand::Rm {
            service: Some(BotServiceName::Discord),
            yes,
        } => {
            let name = bot(client).await?.name;
            let question = format!("Take {name} off Discord?");
            if yes || agreed(client, BotPart::Discord, &question).await? {
                let mut params = BotDiscordRemoveParams::default();
                params.bot_id = client.id.clone();
                client
                    .rpc
                    .request::<methods::BotDiscordRemove>(&params)
                    .await?;
                println!("Took {name} off Discord");
            }
        }
        BotCommand::Channel { command: None } => {
            for channel in visible(client).await? {
                println!("#{}  {}  {}", channel.name, channel.server.name, channel.id);
            }
        }
        BotCommand::Channel {
            command: Some(BotChannelCommand::Add { channel: None }),
        } if in_terminal() => set_up_channel(client, choices(client).await?).await?,
        BotCommand::Channel {
            command: Some(BotChannelCommand::Add { channel }),
        } => {
            let named = channel.context("name the channel; `rho bot channel` lists them")?;
            let visible = visible(client).await?;
            let channel = one_of(&visible, &named, |channel| (&channel.id, &channel.name))?;
            let mut params = BotChannelParams::new(&channel.id);
            params.bot_id = client.id.clone();
            client
                .rpc
                .request::<methods::BotChannelAdd>(&params)
                .await?;
            println!("Added #{}", channel.name);
        }
        BotCommand::Channel {
            command: Some(BotChannelCommand::Rm { channel, yes }),
        } => {
            let channel = added(client, &channel).await?;
            let part = BotPart::Channel {
                channel: channel.id.clone(),
            };
            if yes || agreed(client, part, &format!("Remove #{}?", channel.name)).await? {
                let mut params = BotChannelParams::new(&channel.id);
                params.bot_id = client.id.clone();
                client
                    .rpc
                    .request::<methods::BotChannelRemove>(&params)
                    .await?;
                println!("Removed #{}", channel.name);
            }
        }
        BotCommand::Access {
            channel,
            account,
            level,
        } => {
            let channel = added(client, &channel).await?;
            match (account, level) {
                (Some(account), Some(level)) => {
                    set_access(client, &channel, &account, level).await?
                }
                _ if in_terminal() => choose_access(client, &channel.id).await?,
                _ => {
                    for account in writers(client, &channel.id).await? {
                        println!("{}  {}  {}", account.name, access(&account), account.id);
                    }
                }
            }
        }
        BotCommand::Lead {
            channel,
            session,
            rm,
        } => {
            let channel = added(client, &channel).await?.id;
            let bot_id = client.id.clone().context(RESTART)?;
            let params = match session {
                Some(session) => BotChannelLeadParams::Set {
                    bot_id,
                    channel,
                    session: SessionId::new(session),
                },
                None if rm => BotChannelLeadParams::Remove { bot_id, channel },
                None => BotChannelLeadParams::Status { bot_id, channel },
            };
            let lead = client
                .rpc
                .request::<methods::BotChannelLead>(&params)
                .await?;
            match lead.session {
                Some(session) => println!("{}", session.as_str()),
                None => println!("No lead designated"),
            }
        }
        BotCommand::Approval {
            channel,
            what,
            required,
        } => {
            let set = what.zip(required);
            println!("{}", approval::run(client, &channel, set).await?);
        }
        BotCommand::Mode { channel, mode } => {
            println!("{}", mode::run(client, &channel, mode).await?);
        }
        BotCommand::Web { channel, allowed } => {
            let mut channel = added(client, &channel).await?;
            if let Some(allowed) = allowed {
                let bot = client.id.clone().context(RESTART)?;
                channel.web_access.with_context(|| {
                    format!("the Rho that runs is older than this one; {RESTART}")
                })?;
                let params = BotChannelWebAccessParams::new(bot, &channel.id, allowed);
                client
                    .rpc
                    .request::<methods::BotChannelSetWebAccess>(&params)
                    .await?;
                channel = added(client, &channel.id).await?;
            }
            println!("{}", web_line(&channel));
        }
        BotCommand::CanRead {
            channel,
            folder,
            rm,
        } => {
            let channel = added(client, &channel).await?;
            if rm {
                no_longer_read(client, &channel, &folder).await?;
            } else {
                can_read(client, &channel.id, &folder).await?;
            }
            println!("{}", can_read_line(&added(client, &channel.id).await?));
        }
    }
    Ok(())
}

/// Whether the person, asked `question`, wants all of `part` deleted.
async fn agreed(client: &Selected<'_>, part: BotPart, question: &str) -> anyhow::Result<bool> {
    if !in_terminal() {
        anyhow::bail!("this deletes conversations for good; say so with `--yes`");
    }
    let kept = match part {
        BotPart::Whole => "Sessions it started, and everything on Discord",
        _ => "The bot's private chat and memory, sessions it started, and everything on Discord",
    };
    let mut params = BotRemovalParams::new(part);
    params.bot_id = client.id.clone();
    let removal = client
        .rpc
        .request::<methods::BotRemovalRead>(&params)
        .await?;
    println!("{question}");
    let removed = removed_lines(&removal);
    if !removed.is_empty() {
        println!("\nDeleted\n  {}", removed.join("\n  "));
    }
    println!("\nKept\n  {kept}\n");
    let answer = typed("Delete? [y/N] ").await?.to_lowercase();
    Ok(answer == "y" || answer == "yes")
}

/// What `removal` deletes, a line for each kind.
fn removed_lines(removal: &BotRemoval) -> Vec<String> {
    let counted = |count: u64, what| plural(usize::try_from(count).unwrap_or(usize::MAX), what);
    let chat = removal.chat.then(|| "Its chat".to_owned());
    let channels = (removal.channel_conversations > 0)
        .then(|| counted(removal.channel_conversations, "channel conversation"));
    let named = removal.files.join(", ");
    let others = removal.file_count - removal.files.len() as u64;
    let more = (others > 0).then(|| format!(" and {others} more"));
    let files = (removal.file_count > 0).then(|| {
        let files = counted(removal.file_count, "file");
        format!("{files} in its folder: {named}{}", more.unwrap_or_default())
    });
    let memory = removal.memory.then(|| "Its memory".to_owned());
    let token = removal.token.then(|| "Its Discord token".to_owned());
    [chat, channels, memory, token, files]
        .into_iter()
        .flatten()
        .collect()
}

/// The session of the bot's private chat, started if there is none yet.
pub(super) async fn open_chat(id: Option<&str>) -> anyhow::Result<SessionId> {
    let rho = connect().await?;
    let client = Selected::resolve(&rho.client, id)
        .await?
        .ok_or(Refused::NoBot)?;
    let mut params = BotOpenParams::default();
    params.bot_id = client.id;
    let opened = rho.client.request::<methods::BotOpen>(&params).await;
    Ok(opened.map_err(plain)?.session)
}

/// `error` as a person reads it.
fn plain(error: ClientError) -> anyhow::Error {
    match error {
        ClientError::Rpc { error, .. } => anyhow::Error::msg(error.message),
        error => error.into(),
    }
}

fn face(named: BotFaceName) -> BotFace {
    match named {
        BotFaceName::Chat => BotFace::Chat,
        BotFaceName::Cat => BotFace::Cat,
        BotFaceName::Bunny => BotFace::Bunny,
        BotFaceName::Cloud => BotFace::Cloud,
        BotFaceName::Shield => BotFace::Shield,
        BotFaceName::Sprout => BotFace::Sprout,
    }
}

/// The line someone types after `label`.
async fn typed(label: &str) -> anyhow::Result<String> {
    let label = label.to_owned();
    let line = tokio::task::spawn_blocking(move || {
        use std::io::Write as _;
        print!("{label}");
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    });
    Ok(line.await??.trim().to_owned())
}

/// Signs in, and in a terminal goes on to the bot's first channel.
async fn add_discord(
    rpc: &Client,
    selected: Option<Selected<'_>>,
    notifications: &mut Notifications,
) -> anyhow::Result<()> {
    let in_terminal = in_terminal();
    let token = if in_terminal {
        println!("Opening {}", APPS.cyan());
        let _ = browser::try_open(APPS, BrowserAvailability::from_process());
        println!("Create an app and copy its token");
        secret_input::read_prompted("Token", &format!("Token {}: ", "(hidden)".dim())).await?
    } else {
        secret_input::read_or_stdin("the token").await?
    };
    let mut params = BotDiscordAddParams::new(SecretValue::new(token));
    match &selected {
        Some(client) => params.bot_id = client.id.clone(),
        None => params = params.create_only(),
    }
    let added = rpc.request::<methods::BotDiscordAdd>(&params).await?;
    let client = &match selected {
        Some(client) => client,
        None => {
            let [entry] = added.bots.as_slice() else {
                anyhow::bail!("daemon didn't return the new bot");
            };
            Selected {
                rpc,
                id: Some(entry.id.clone()),
            }
        }
    };
    let bot = client.read_bot(added)?;
    let signed_in = format!("Signed in as {}", bot.name);
    let discord = on_discord(bot)?;
    if !in_terminal {
        println!("{signed_in} · yours, {}", discord.owner);
        println!("Add it to a server: {}", discord.invite);
        // So that the next command of a script finds it connected.
        let later = |why: &str| {
            let why = format!("could not connect to Discord yet: {why}. Rho keeps trying");
            Err(AutomationExit::new(NOT_YET, TerminalReason::OtherError, why).into())
        };
        return connected(client, notifications, later).await.map(drop);
    }
    println!("{} · yours, {}\n", signed_in.green(), discord.owner);
    let mut told = false;
    let wait = |why: &str| {
        if !std::mem::replace(&mut told, true) {
            println!("Could not connect to Discord yet: {why}\nRho keeps trying\n");
        }
        Ok(())
    };
    let mut discord = connected(client, notifications, wait).await?;
    let mut channels = visible(client).await?;
    if channels.is_empty() {
        println!("Add it to a server:\n{}", discord.invite.as_str().cyan());
        while discord.servers.is_empty() {
            discord = next(client, notifications).await?;
        }
        channels = choices(client).await?;
    }
    let mut servers: Vec<_> = channels
        .iter()
        .map(|channel| channel.server.name.as_str())
        .collect();
    servers.dedup();
    println!("{}\n", format!("Added to {}", servers.join(", ")).green());
    set_up_channel(client, channels).await
}

/// The bot once it is connected. `offline` hears why each time it could not
/// connect, and decides whether to wait for Rho's next try.
async fn connected(
    client: &Selected<'_>,
    notifications: &mut Notifications,
    mut offline: impl FnMut(&str) -> anyhow::Result<()>,
) -> anyhow::Result<BotDiscord> {
    // What was told by now is older than the answer, and may be of the
    // connection before the bot was added again.
    while let Some(Some(_)) = notifications.recv().now_or_never() {}
    let mut now = unless_refused(on_discord(bot(client).await?)?)?;
    loop {
        match &now.connection {
            BotConnection::Connected => return Ok(now),
            BotConnection::Offline { message } => offline(message)?,
            _ => {}
        }
        now = next(client, notifications).await?;
    }
}

/// The bot after its next change, unless Discord refused it, after which
/// none comes.
async fn next(
    client: &Selected<'_>,
    notifications: &mut Notifications,
) -> anyhow::Result<BotDiscord> {
    loop {
        match notifications.recv().await {
            Some(DaemonNotification::BotChanged(state)) => {
                return unless_refused(on_discord(client.read_bot(state)?)?)
            }
            Some(_) => {}
            None => anyhow::bail!("Rho stopped"),
        }
    }
}

/// Chooses a channel, who has access there and what the bot can read for it.
async fn set_up_channel(
    client: &Selected<'_>,
    mut channels: Vec<BotVisibleChannel>,
) -> anyhow::Result<()> {
    let one_server = channels
        .iter()
        .all(|channel| channel.server == channels[0].server);
    let line = |channel: &BotVisibleChannel| match one_server {
        true => format!("#{}", channel.name),
        false => format!("#{}  {}", channel.name, channel.server.name),
    };
    let chosen = choose("Channel", &mut channels, line, |_, _| {}).await?;
    let channel = &channels[chosen];
    let mut params = BotChannelParams::new(&channel.id);
    params.bot_id = client.id.clone();
    client
        .rpc
        .request::<methods::BotChannelAdd>(&params)
        .await?;
    println!();
    choose_access(client, &channel.id).await?;
    println!();
    choose_folders(client, &channel.id).await?;
    let bot = bot(client).await?;
    println!(
        "\n{} @{} in #{}",
        "Connected.".green(),
        bot.name,
        channel.name
    );
    Ok(())
}

async fn choose_access(client: &Selected<'_>, channel: &str) -> anyhow::Result<()> {
    let before = writers(client, channel).await?;
    let mut accounts = before.clone();
    let names = accounts.iter().map(|account| account.name.chars().count());
    let width = names.max().unwrap_or(0);
    let is_twice = |name: &str| before.iter().filter(|account| account.name == name).count() > 1;
    let line = |account: &BotAccount| {
        // Two may take one name; the id tells them apart.
        let id = match is_twice(&account.name) {
            true => format!(" · {}", account.id),
            false => String::new(),
        };
        format!("{:<width$}  {}{id}", account.name, access(account))
    };
    let header = format!("Access  {}", "←/→".dim());
    choose(&header, &mut accounts, line, |account, turn| {
        if !account.owner {
            account.level = turned(account.level, turn);
        }
    })
    .await?;
    for (account, before) in accounts.iter().zip(&before) {
        if account.level != before.level {
            let mut params = BotChannelLevelParams::new(channel, &account.id, account.level);
            params.bot_id = client.id.clone();
            client
                .rpc
                .request::<methods::BotChannelSetLevel>(&params)
                .await?;
        }
    }
    Ok(())
}

fn turned(level: BotLevel, turn: Turn) -> BotLevel {
    match (level, turn) {
        (BotLevel::Ask, Turn::Left) | (BotLevel::None, Turn::Left) => BotLevel::None,
        (BotLevel::None, Turn::Right) | (BotLevel::Work, Turn::Left) => BotLevel::Ask,
        (BotLevel::Ask, Turn::Right) | (BotLevel::Work, Turn::Right) => BotLevel::Work,
        (other, _) => other,
    }
}

/// Asks for folders, one a line, until an empty one.
async fn choose_folders(client: &Selected<'_>, channel: &str) -> anyhow::Result<()> {
    loop {
        let label = format!("Can read  {}: ", "(a folder, or Enter)".dim());
        let typed = typed(&label).await?;
        if typed.is_empty() {
            return Ok(());
        }
        match can_read(client, channel, Path::new(&typed)).await {
            Ok(()) => println!("{}", can_read_line(&added(client, channel).await?)),
            Err(error) => println!("{}", error.to_string().red()),
        }
    }
}

/// Lets the bot read `folder` for `channel`, on the linked machine it names
/// as `machine:path`, if it names one.
async fn can_read(client: &Selected<'_>, channel: &str, folder: &Path) -> anyhow::Result<()> {
    // One of this machine names no other, also with a drive's `:` in it.
    let may_name_machine = !folder.is_absolute() && folder.to_string_lossy().contains(':');
    let machines = if may_name_machine {
        let asked = MeshListParams::default();
        let listed = client.rpc.request::<methods::MeshList>(&asked);
        listed.await.map_err(plain)?.machines
    } else {
        Vec::new()
    };
    let machines = machines
        .into_iter()
        .map(|machine| DaemonIdentity::new(machine.identity.id, machine.name));
    set_can_read(client, channel, folder, machines, /*allowed*/ true).await
}

/// Lets it no longer. The channel's own folders say which machine is meant,
/// which may be linked no more.
async fn no_longer_read(
    client: &Selected<'_>,
    channel: &BotChannel,
    folder: &Path,
) -> anyhow::Result<()> {
    let folders = channel.can_read.iter();
    let machines = folders.filter_map(|folder| folder.machine.clone());
    set_can_read(
        client,
        &channel.id,
        folder,
        machines,
        /*allowed*/ false,
    )
    .await
}

async fn set_can_read(
    client: &Selected<'_>,
    channel: &str,
    folder: &Path,
    mut machines: impl Iterator<Item = DaemonIdentity>,
    allowed: bool,
) -> anyhow::Result<()> {
    let there = folder.to_str().and_then(|folder| {
        let (name, path) = folder.split_once(':')?;
        Some((machines.find(|machine| machine.name == name)?.id, path))
    });
    let mut params = match there {
        Some((machine, path)) => {
            // An older one would take it for a folder of this machine.
            if !client
                .rpc
                .daemon_features()
                .contains(&DaemonFeature::LinkedBot)
            {
                anyhow::bail!("the Rho that runs is older than this one and reads on no linked machine; {RESTART}");
            }
            BotChannelCanReadParams::new(channel, path.into(), allowed).on(machine)
        }
        None => BotChannelCanReadParams::new(channel, full(folder)?, allowed),
    };
    params.bot_id = client.id.clone();
    let read = client.rpc.request::<methods::BotChannelCanRead>(&params);
    read.await.map(drop).map_err(plain)
}

/// `folder` from the root: a `~` no shell expanded is the home folder.
fn full(folder: &Path) -> anyhow::Result<PathBuf> {
    match (folder.strip_prefix("~"), crate::paths::home_dir()) {
        (Ok(rest), Some(home)) => Ok(home.join(rest)),
        _ => Ok(std::env::current_dir()?.join(folder)),
    }
}

async fn set_access(
    client: &Selected<'_>,
    channel: &BotChannel,
    named: &str,
    level: BotLevelName,
) -> anyhow::Result<()> {
    // An id needs no message of his there.
    let id = match named.parse::<u64>() {
        Ok(_) => named.to_owned(),
        Err(_) => {
            let accounts = writers(client, &channel.id).await?;
            one_of(&accounts, named, |account| (&account.id, &account.name))?
                .id
                .clone()
        }
    };
    let level = match level {
        BotLevelName::None => BotLevel::None,
        BotLevelName::Ask => BotLevel::Ask,
        BotLevelName::Work => BotLevel::Work,
    };
    let mut params = BotChannelLevelParams::new(&channel.id, id, level);
    params.bot_id = client.id.clone();
    client
        .rpc
        .request::<methods::BotChannelSetLevel>(&params)
        .await?;
    println!("{named}: {} in #{}", level_words(level), channel.name);
    Ok(())
}

/// One selection for the whole command, including every prompt and watch update.
struct Selected<'a> {
    rpc: &'a Client,
    id: Option<BotId>,
}

impl<'a> Selected<'a> {
    async fn resolve(rpc: &'a Client, id: Option<&str>) -> anyhow::Result<Option<Self>> {
        let snapshot = state(rpc).await.map_err(plain)?;
        if !rpc.daemon_features().contains(&DaemonFeature::MultipleBots) {
            anyhow::ensure!(
                id.is_none(),
                "the running daemon can't select a bot by ID; {RESTART}"
            );
            return Ok(snapshot.bot.map(|_| Self { rpc, id: None }));
        }
        let entry = match (id, snapshot.bots.as_slice()) {
            (Some(id), bots) => bots
                .iter()
                .find(|bot| bot.id.as_str() == id)
                .context("unknown bot ID; see `rho bot list`")?,
            (None, [only]) => only,
            (None, []) => return Ok(None),
            (None, _) => anyhow::bail!("choose a bot with `rho bot --id <id>`; see `rho bot list`"),
        };
        Ok(Some(Self {
            rpc,
            id: Some(entry.id.clone()),
        }))
    }

    fn read_bot(&self, state: BotState) -> anyhow::Result<Bot> {
        match &self.id {
            Some(id) => state
                .bots
                .into_iter()
                .find(|entry| entry.id == *id)
                .and_then(|entry| entry.bot)
                .context(REMOVED),
            None => Ok(state.bot.ok_or(Refused::NoBot)?),
        }
    }
}

async fn state(client: &Client) -> Result<BotState, ClientError> {
    client
        .request::<methods::BotGet>(&BotGetParams::default())
        .await
}

fn on_discord(bot: Bot) -> anyhow::Result<BotDiscord> {
    Ok(bot.discord.ok_or(Refused::NotOnDiscord)?)
}

fn unless_refused(discord: BotDiscord) -> anyhow::Result<BotDiscord> {
    if let BotConnection::Refused { message } = &discord.connection {
        anyhow::bail!("could not connect to Discord: {message}");
    }
    Ok(discord)
}

async fn bot(client: &Selected<'_>) -> anyhow::Result<Bot> {
    client.read_bot(state(client.rpc).await?)
}

/// The channels to choose from; there is at least one.
async fn choices(client: &Selected<'_>) -> anyhow::Result<Vec<BotVisibleChannel>> {
    let channels = visible(client).await?;
    if channels.is_empty() {
        anyhow::bail!("the bot sees no channel; let its role view one on Discord, then run `rho bot channel add`");
    }
    Ok(channels)
}

async fn visible(client: &Selected<'_>) -> anyhow::Result<Vec<BotVisibleChannel>> {
    let mut params = BotChannelsParams::default();
    params.bot_id = client.id.clone();
    Ok(client
        .rpc
        .request::<methods::BotChannels>(&params)
        .await?
        .channels)
}

async fn writers(client: &Selected<'_>, channel: &str) -> anyhow::Result<Vec<BotAccount>> {
    let mut params = BotChannelParams::new(channel);
    params.bot_id = client.id.clone();
    Ok(client
        .rpc
        .request::<methods::BotChannelWriters>(&params)
        .await?
        .accounts)
}

async fn added(client: &Selected<'_>, named: &str) -> anyhow::Result<BotChannel> {
    let channels = on_discord(bot(client).await?)?.channels;
    one_of(&channels, named, |channel| (&channel.id, &channel.name)).cloned()
}

/// The one of `all` whose id or name is `named`.
fn one_of<'a, T>(
    all: &'a [T],
    named: &str,
    of: impl Fn(&T) -> (&String, &String),
) -> anyhow::Result<&'a T> {
    let name = named.trim_start_matches(['#', '@']);
    // First by id, which no name can take the place of.
    if let Some(found) = all.iter().find(|item| of(item).0 == name) {
        return Ok(found);
    }
    let found: Vec<_> = all.iter().filter(|item| of(item).1 == name).collect();
    match found[..] {
        [one] => Ok(one),
        [] => anyhow::bail!("found no {named}"),
        _ => {
            let ids: Vec<_> = found.iter().map(|item| of(item).0.as_str()).collect();
            anyhow::bail!(
                "{named} is the name of several; give the id: {}",
                ids.join(", ")
            )
        }
    }
}

fn level_words(level: BotLevel) -> &'static str {
    match level {
        BotLevel::None => "No access",
        BotLevel::Ask => "Can ask",
        BotLevel::Work => "Can start work",
        _ => "Unknown",
    }
}

fn access(account: &BotAccount) -> String {
    let bot = if account.bot { " · bot" } else { "" };
    format!("{}{bot}", level_words(account.level))
}

fn can_read_line(channel: &BotChannel) -> String {
    let shown = |folder: &BotFolder| match (&folder.machine, &folder.lead) {
        (Some(machine), Some(lead)) => format!("{lead} (lead on {})", machine.name),
        (Some(machine), None) => format!("{}:{}", machine.name, folder.path.display()),
        (None, Some(lead)) => format!("{lead} (lead)"),
        (None, None) => shown_folder(&folder.path, crate::paths::home_dir().as_deref()),
    };
    let folders: Vec<_> = channel.can_read.iter().map(shown).collect();
    match folders.is_empty() {
        true => "Can read  only its own folder".to_owned(),
        false => format!("Can read  {}", folders.join(", ")),
    }
}

/// The bot, then each channel with who has access there and what the bot can
/// read for it.
fn text(state: &BotState) -> String {
    if !state.bots.is_empty() {
        return state
            .bots
            .iter()
            .map(|entry| {
                format!(
                    "{}  {}",
                    entry.id,
                    summary(entry.bot.as_ref(), entry.removal_waits.as_deref())
                )
            })
            .collect();
    }
    summary(state.bot.as_ref(), state.removal_waits.as_deref())
}

fn summary(bot: Option<&Bot>, removal_waits: Option<&str>) -> String {
    let mut text = bot.map_or_else(|| "no bot\n".to_owned(), text_of);
    if let Some(why) = removal_waits {
        text += &format!("\nNot all deleted yet: {why}\nRho keeps trying\n");
    }
    text
}

fn web_line(channel: &BotChannel) -> &'static str {
    match channel.web_access {
        Some(true) => "Web access  on",
        Some(false) | None => "Web access  off",
    }
}

fn text_of(bot: &Bot) -> String {
    let Some(discord) = &bot.discord else {
        return format!("{}\n", bot.name);
    };
    let connection = match &discord.connection {
        BotConnection::Connecting => "Connecting".to_owned(),
        BotConnection::Connected => "Connected".to_owned(),
        BotConnection::Offline { message } => format!("Offline: {message}"),
        BotConnection::Refused { message } => format!("Refused: {message}"),
        _ => "Unknown".to_owned(),
    };
    let mut text = format!("{}  Discord · {connection}\n", bot.name);
    for channel in &discord.channels {
        let state = match &channel.lacks {
            _ if channel.missing => "  Deleted, or the bot can't see it".to_owned(),
            Some(permission) => format!("  Needs {permission}"),
            None => String::new(),
        };
        text += &format!("\n#{}  {}{state}\n", channel.name, channel.server.name);
        let names = channel
            .accounts
            .iter()
            .map(|account| account.name.chars().count());
        let width = names.max().unwrap_or(0);
        for account in &channel.accounts {
            text += &format!("  {:<width$}  {}\n", account.name, access(account));
        }
        text += &format!("  {}\n", can_read_line(channel));
        text += &format!("  {}\n", approval::line(channel));
        text += &format!("  {}\n", mode::line(channel));
        text += &format!("  {}\n", web_line(channel));
    }
    text
}

#[cfg(test)]
#[path = "bot_cli_tests.rs"]
mod tests;
