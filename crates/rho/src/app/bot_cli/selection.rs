//! Resolve once, before any channel prompts or changes, and keep the stable ID.

use anyhow::Context as _;
use rho_protocol::{methods, BotAddParams, BotEntry, Client, DaemonFeature};
use rho_tui::{pick_config, ConfigChoice};

use super::{
    face, in_terminal, plain, state, typed, BotFaceName, BotTarget, Selected, REMOVED, RESTART,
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
                BotTarget::Any => {}
            }
            return Ok(snapshot.bot.map(|_| Self { rpc, id: None }));
        }
        let entries = candidates(&snapshot.bots, target)?;
        let entry = match entries.as_slice() {
            [] => return Ok(None),
            [only] => *only,
            _ if in_terminal() => {
                let mut rows: Vec<_> = entries
                    .iter()
                    .map(|entry| {
                        let bot = entry.bot.as_ref().expect("only live bots are offered");
                        let repeated = entries.iter().any(|other| {
                            other.id != entry.id
                                && other.bot.as_ref().is_some_and(|b| {
                                    b.name.to_lowercase() == bot.name.to_lowercase()
                                })
                        });
                        ConfigChoice {
                            label: bot.name.clone(),
                            value: if repeated {
                                Some(entry.id.to_string())
                            } else {
                                bot.discord.as_ref().map(|_| "Discord".into())
                            },
                            detail: repeated.then(|| entry.id.to_string()),
                        }
                    })
                    .collect();
                if pick == Pick::Chat && target == BotTarget::Any {
                    rows.push(ConfigChoice {
                        label: "+ New bot".into(),
                        ..Default::default()
                    });
                }
                let index = pick_config("Which bot?", rows, /*selected*/ 0)
                    .await?
                    .context("cancelled")?;
                let Some(entry) = entries.get(index) else {
                    return Ok(None);
                };
                *entry
            }
            _ => {
                let ids = entries
                    .iter()
                    .filter_map(|entry| {
                        Some(format!("{} ({})", entry.bot.as_ref()?.name, entry.id))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                if let BotTarget::Name(name) = target {
                    anyhow::bail!("Several bots match {name}. Use an ID: {ids}");
                }
                anyhow::bail!("Choose a bot by name or ID: {ids}");
            }
        };
        Ok(Some(Self {
            rpc,
            id: Some(entry.id.clone()),
        }))
    }
}

fn candidates<'a>(
    entries: &'a [BotEntry],
    target: BotTarget<'_>,
) -> anyhow::Result<Vec<&'a BotEntry>> {
    let name = match target {
        BotTarget::Any => return Ok(entries.iter().filter(|entry| entry.bot.is_some()).collect()),
        BotTarget::Name(name) | BotTarget::Id(name) => name,
    };
    if let Some(entry) = entries.iter().find(|entry| entry.id.as_str() == name) {
        entry.bot.as_ref().context(REMOVED)?;
        return Ok(vec![entry]);
    }
    anyhow::ensure!(
        !matches!(target, BotTarget::Id(_)),
        "unknown bot ID; see `rho bot list`"
    );
    let key = name.to_lowercase();
    let mut exact = Vec::new();
    let mut prefixes = Vec::new();
    for entry in entries {
        let Some(bot) = &entry.bot else { continue };
        let candidate = bot.name.to_lowercase();
        if candidate == key {
            exact.push(entry);
        } else if !key.is_empty() && candidate.starts_with(&key) {
            prefixes.push(entry);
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
