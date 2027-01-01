//! Resolve once, before any channel prompts or changes, and keep the stable ID.

use anyhow::Context as _;
use crossterm::style::Stylize;
use rho_protocol::{methods, Bot, BotAddParams, BotEntry, BotId, Client, DaemonFeature};
use unicode_width::UnicodeWidthStr;

use super::{
    choose, face, in_terminal, plain, state, typed, BotFaceName, BotTarget, Row, Selected, REMOVED,
    RESTART,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    Chat,
    Existing,
}

impl<'a> Selected<'a> {
    pub(super) async fn create(
        rpc: &'a Client,
        name: Option<String>,
        look: Option<BotFaceName>,
    ) -> anyhow::Result<(Self, String)> {
        let name = match name {
            Some(name) => name,
            None if in_terminal() => typed("Name: ").await?,
            None => anyhow::bail!("name the bot with `rho bot new NAME`"),
        };
        let multiple = rpc.daemon_features().contains(&DaemonFeature::MultipleBots);
        let mut params = BotAddParams::new(name, look.map(face).unwrap_or_default());
        if multiple {
            params = params.additional();
        }
        let added = rpc
            .request::<methods::BotAdd>(&params)
            .await
            .map_err(plain)?;
        let id = if multiple {
            let [entry] = added.bots.as_slice() else {
                anyhow::bail!("daemon didn't return the new bot")
            };
            Some(entry.id.clone())
        } else {
            None
        };
        let selected = Self { rpc, id };
        let name = selected.read_bot(added)?.name;
        Ok((selected, name))
    }

    pub(super) async fn resolve(
        rpc: &'a Client,
        target: BotTarget<'_>,
        pick: Pick,
    ) -> anyhow::Result<Option<Self>> {
        let snapshot = state(rpc).await.map_err(plain)?;
        if !rpc.daemon_features().contains(&DaemonFeature::MultipleBots) {
            match target {
                BotTarget::Id(_) => {
                    anyhow::bail!("the running daemon can't select a bot by ID; {RESTART}")
                }
                BotTarget::Name(name) => anyhow::ensure!(
                    snapshot.bot.as_ref().is_some_and(|bot| !name.is_empty()
                        && bot.name.to_lowercase().starts_with(&name.to_lowercase())),
                    "No bot matches {name}. Run `rho bot list`."
                ),
                BotTarget::Script | BotTarget::Any => {}
            }
            return Ok(snapshot.bot.map(|_| Self { rpc, id: None }));
        }
        let entries = candidates(&snapshot.bots, target)?;
        let id = match entries.as_slice() {
            [] => return Ok(None),
            [(id, _)] => *id,
            _ if in_terminal() => {
                let mut counts = std::collections::HashMap::new();
                let mut width = 0;
                for (_, bot) in &entries {
                    *counts.entry(bot.name.to_lowercase()).or_insert(0) += 1;
                    width = width.max(bot.name.width());
                }
                let mut rows: Vec<_> = entries
                    .iter()
                    .map(|(id, bot)| {
                        let label = if counts[&bot.name.to_lowercase()] > 1 {
                            format!("{id}  {}", bot.name)
                        } else {
                            bot.name.clone()
                        };
                        let detail = if bot.discord.is_some() {
                            format!("{}  Discord", " ".repeat(width - bot.name.width()))
                        } else {
                            String::new()
                        };
                        Row { label, detail }
                    })
                    .collect();
                if pick == Pick::Chat && target == BotTarget::Any {
                    rows.push(Row {
                        label: "+ New bot".into(),
                        ..Default::default()
                    });
                }
                let index = choose(
                    &"Which bot?".bold().to_string(),
                    &mut rows,
                    Clone::clone,
                    |_, _| {},
                )
                .await?;
                let Some((id, _)) = entries.get(index) else {
                    return Ok(None);
                };
                *id
            }
            _ => {
                let ids = entries
                    .iter()
                    .map(|(id, bot)| format!("{} ({id})", bot.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                if let BotTarget::Name(name) = target {
                    anyhow::bail!("Several bots match {name}. Use an ID: {ids}");
                }
                if target == BotTarget::Script {
                    anyhow::bail!("Choose a bot with `rho bot --id <id>`: {ids}");
                }
                anyhow::bail!("Choose a bot by name or ID: {ids}");
            }
        };
        Ok(Some(Self {
            rpc,
            id: Some(id.clone()),
        }))
    }
}

pub(super) fn candidates<'a>(
    entries: &'a [BotEntry],
    target: BotTarget<'_>,
) -> anyhow::Result<Vec<(&'a BotId, &'a Bot)>> {
    let live = entries
        .iter()
        .filter_map(|entry| Some((&entry.id, entry.bot.as_ref()?)));
    let name = match target {
        BotTarget::Script | BotTarget::Any => return Ok(live.collect()),
        BotTarget::Name(name) | BotTarget::Id(name) => name,
    };
    if let Some(entry) = entries.iter().find(|entry| entry.id.as_str() == name) {
        return Ok(vec![(&entry.id, entry.bot.as_ref().context(REMOVED)?)]);
    }
    anyhow::ensure!(
        !matches!(target, BotTarget::Id(_)),
        "unknown bot ID; see `rho bot list`"
    );
    let key = name.to_lowercase();
    let mut exact = Vec::new();
    let mut prefixes = Vec::new();
    for (id, bot) in live {
        let candidate = bot.name.to_lowercase();
        if candidate == key {
            exact.push((id, bot));
        } else if !key.is_empty() && candidate.starts_with(&key) {
            prefixes.push((id, bot));
        }
    }
    if !exact.is_empty() {
        return Ok(exact);
    }
    anyhow::ensure!(
        !prefixes.is_empty(),
        "No bot matches {name}. Run `rho bot list`."
    );
    Ok(prefixes)
}
