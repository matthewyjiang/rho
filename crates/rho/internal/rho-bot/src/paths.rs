use rho_other_agents::paths::{canonicalize, is_within, same};
use std::path::{Path, PathBuf};
/// The rho home's folder where the machine's bot works in its private chat.
/// It holds one for each of its channels, named by the channel's id.
pub const BOT: &str = "bot";

/// Where a session of the machine's bot talks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotPlace {
    /// Its private chat with the machine's person.
    Chat,
    /// The Discord channel of this id.
    Channel(u64),
}

/// The original bot stays in place. A new bot's workspace is named by
/// its permanent id, never by a display name or Discord account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BotRoot {
    Legacy,
    Named(uuid::Uuid),
}

impl BotRoot {
    pub fn folder(self, home: &Path) -> PathBuf {
        match self {
            Self::Legacy => moved_first(home).unwrap_or_else(|| home.join(BOT)),
            Self::Named(id) => home.join("bots").join(id.to_string()),
        }
    }
}

/// The first bot's folder once Rho 4.0 moved it into `bots` and left a link.
/// A link to anywhere else is not followed: nothing Rho made is there.
fn moved_first(home: &Path) -> Option<PathBuf> {
    let bot = home.join(BOT);
    if !bot.is_symlink() {
        return None;
    }
    let leads = canonicalize(&bot).ok()?;
    let bots = home.join("bots");
    same(leads.parent()?, &home_as_it_leads(&bots))
        .then(|| bots.join(leads.file_name().unwrap_or_default()))
}

/// `cwd` is resolved. Only the home may have moved and left a link.
pub fn bot_address(cwd: &Path, rho_home: &Path) -> Option<(BotRoot, BotPlace)> {
    let (folder, place) = match cwd.file_name()?.to_str()?.parse::<u64>() {
        Ok(channel) if cwd.file_name()? == channel.to_string().as_str() => {
            (cwd.parent()?, BotPlace::Channel(channel))
        }
        _ => (cwd, BotPlace::Chat),
    };
    if same(folder, &BotRoot::Legacy.folder(&home_as_it_leads(rho_home))) {
        return Some((BotRoot::Legacy, place));
    }
    let parent = folder.parent()?;
    let (home, root) = if folder.file_name()? == BOT {
        (parent, BotRoot::Legacy)
    } else {
        if parent.file_name()? != "bots" {
            return None;
        }
        let name = folder.file_name()?.to_str()?;
        let id = uuid::Uuid::parse_str(name).ok()?;
        if name != id.to_string() {
            return None;
        }
        (parent.parent()?, BotRoot::Named(id))
    };
    same(&home_as_it_leads(home), &home_as_it_leads(rho_home)).then_some((root, place))
}

pub fn bot_place(cwd: &Path, rho_home: &Path) -> Option<BotPlace> {
    bot_address(cwd, rho_home).map(|(_, place)| place)
}

fn home_as_it_leads(home: &Path) -> PathBuf {
    canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
}

/// Whether `cwd` is below the bot's folder in `rho_home`. `cwd` is resolved.
pub fn is_in_bot(cwd: &Path, rho_home: &Path) -> bool {
    let home = home_as_it_leads(rho_home);
    let bot = home.join(BOT);
    (is_within(cwd, &bot) && !same(cwd, &bot)) || is_within(cwd, &home.join("bots"))
}

/// The channel whose folder in `rho_home` `cwd` is (see [`bot_place`]).
pub fn bot_channel(cwd: &Path, rho_home: &Path) -> Option<u64> {
    match bot_place(cwd, rho_home)? {
        BotPlace::Channel(channel) => Some(channel),
        BotPlace::Chat => None,
    }
}

#[cfg(test)]
#[path = "paths_tests.rs"]
mod tests;
