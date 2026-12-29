//! Deleting the bot, or a part of it, with all that Rho holds of it.
//!
//! What goes leaves the bot's record in one saved change, which notes it as a
//! [`Removal`]. The daemon then deletes it
//! (`daemon_host::sessions::bot_removal`), and the note goes last: so a
//! removal cut short is finished later, and nothing is added meanwhile that it
//! would take along. The note names sessions and channels and no path, so
//! nothing in it can lead out of the bot's folder.

use rho_gateways::discord::ids::{ApplicationId, ChannelId};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::{BotPart, BotRemoval};
use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use super::{
    memory,
    record::{Channel, Record},
    service::{Bots, Live, Refused},
    setup::id,
};
use crate::{
    control_chars::{escape_controls, LineBreaks},
    credential_store::read_off_workers,
    paths::BotPlace,
};

/// The most files a question names; it counts the others.
//
// Enough to recognize one's own files, and still a question of a few lines.
const NAMED_FILES: usize = 5;

/// What can be deleted by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Whole,
    Discord,
    Channel(ChannelId),
}

impl TryFrom<&BotPart> for Part {
    type Error = Refused;

    fn try_from(part: &BotPart) -> Result<Self, Refused> {
        match part {
            BotPart::Whole => Ok(Self::Whole),
            BotPart::Discord => Ok(Self::Discord),
            BotPart::Channel { channel } => Ok(Self::Channel(id(channel)?)),
            _ => Err(Refused::UnknownPart),
        }
    }
}

/// What left the record and is still to be deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removal {
    /// The bot itself went, and so does its whole folder.
    pub(crate) whole: bool,
    pub(crate) token: bool,
    /// Reserved until the old token and sessions are gone, even across restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) application: Option<ApplicationId>,
    /// The session of the private chat.
    chat: Option<String>,
    /// The channels, whose folders go, each with all its sessions.
    channels: BTreeMap<ChannelId, BTreeSet<String>>,
}

impl Removal {
    /// The sessions that go.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = &String> {
        self.chat.iter().chain(self.channels.values().flatten())
    }

    fn take_channels(&mut self, channels: impl IntoIterator<Item = (ChannelId, Channel)>) {
        for (id, channel) in channels {
            let talk = channel.talk.into_iter().map(|talk| talk.session);
            // One that was added again may still have some of before.
            let sessions = self.channels.entry(id).or_default();
            sessions.extend(talk.chain(channel.earlier));
        }
    }

    /// The places whose folders go.
    fn places(&self) -> Vec<BotPlace> {
        match self.whole {
            // The channels' are in it.
            true => vec![BotPlace::Chat],
            false => self.channels.keys().copied().map(BotPlace::from).collect(),
        }
    }
}

impl Record {
    /// Takes `part` out and notes what is to be deleted of it, besides what
    /// already is.
    fn remove(&mut self, part: Part) -> Result<(), Refused> {
        let mut removal = self.removal.take().unwrap_or_default();
        match part {
            Part::Whole => {
                let bot = self.bot.take().ok_or(Refused::NoBot)?;
                removal.whole = true;
                removal.chat = bot.chat;
                if let Some(discord) = bot.discord {
                    removal.token = true;
                    removal.application = Some(discord.application);
                    removal.take_channels(discord.channels);
                }
            }
            Part::Discord => {
                let bot = self.bot.as_mut().ok_or(Refused::NoBot)?;
                let discord = bot.discord.take().ok_or(Refused::NotOnDiscord)?;
                removal.token = true;
                removal.application = Some(discord.application);
                removal.take_channels(discord.channels);
            }
            Part::Channel(id) => {
                let channels = &mut self.discord_mut()?.channels;
                let channel = channels.remove(&id).ok_or(Refused::NotAdded)?;
                removal.take_channels([(id, channel)]);
            }
        }
        self.removal = Some(removal);
        Ok(())
    }

    /// Refuses to add anything while something is being deleted.
    pub(super) fn refuse_while_removing(&self, live: &Live) -> Result<(), Refused> {
        match (&self.removal, &live.removal_failed) {
            (None, _) => Ok(()),
            (Some(_), None) => Err(Refused::Removing("try again in a moment".to_owned())),
            (Some(_), Some(why)) => Err(Refused::Removing(why.clone())),
        }
    }
}

impl Bots {
    /// Takes `part` out of the record, so that nothing starts there any more,
    /// and notes that it is to be deleted.
    pub(crate) async fn begin_removal(&self, part: Part) -> Result<(), Refused> {
        // A token being saved, or a session being started, is recorded first.
        let _signing = self.signing().await?;
        let _opening = self.opening().await;
        // Before anything goes, rather than with half of it gone.
        for place in self.going(part)?.places() {
            self.own_folder(place).map_err(Refused::Folder)?;
        }
        self.change(|record, _| record.remove(part))?;
        let live = &mut self.state().live;
        match part {
            Part::Whole | Part::Discord => {
                *live = Live::default();
                self.0.signed_in.notify_one();
            }
            Part::Channel(channel) => {
                live.reading.remove(&channel);
                live.unreadable.remove(&channel);
                live.unwritable.remove(&channel);
            }
        }
        Ok(())
    }

    /// Waits for a sign-in under way, but not for what is being deleted: that
    /// can take until someone unlocks the credential store.
    pub(super) async fn signing(&self) -> Result<MutexGuard<'_, ()>, Refused> {
        if let Ok(signing) = self.0.signing.try_lock() {
            return Ok(signing);
        }
        {
            let state = self.state();
            state.record.refuse_while_removing(&state.live)?;
        }
        Ok(self.0.signing.lock().await)
    }

    /// Held while what was removed is deleted. No bot signs in and nothing
    /// else is removed meanwhile.
    pub(crate) async fn removing(&self) -> MutexGuard<'_, ()> {
        self.0.signing.lock().await
    }

    /// What is still to be deleted.
    pub(crate) fn removal(&self) -> Option<Removal> {
        self.state().record.removal.clone()
    }

    /// It takes long, maybe for the reason `why`, unless a failure is known.
    pub(crate) fn removal_waits(&self, why: &str) {
        let mut state = self.state();
        state
            .live
            .removal_failed
            .get_or_insert_with(|| why.to_owned());
        drop(state);
        self.publish();
    }

    /// A part of it failed, for the reason `why`, while another goes on.
    pub(crate) fn removal_failed(&self, why: &str) {
        self.state().live.removal_failed = Some(why.to_owned());
        self.publish();
    }

    /// Ends the removal once all of it is `deleted`, or keeps why it isn't.
    pub(crate) fn end_removal(&self, deleted: Result<(), String>) -> Result<(), Refused> {
        let ended = deleted.and_then(|()| {
            let saved = self.change(|record, _| {
                Ok(record
                    .removal
                    .take()
                    .and_then(|removed| removed.application))
            });
            if let Some(application) = saved.map_err(|error| error.to_string())? {
                self.release(application);
            }
            Ok(())
        });
        self.state().live.removal_failed = ended.clone().err();
        self.publish();
        ended.map_err(Refused::NotRemoved)
    }

    /// Deletes the token, if one goes with `removal`.
    pub(crate) async fn delete_token(&self, removal: &Removal) -> Result<(), String> {
        if !removal.token && !removal.whole {
            return Ok(());
        }
        let credentials = Arc::clone(&self.0.credentials);
        let key = self.token_key();
        read_off_workers(move || credentials.delete_secret(&key))
            .await
            .and_then(|deleted| deleted)
            .map(drop)
            // A bot that wasn't on Discord has none, unless signing in was cut
            // short.
            .or_else(|error| match removal.token {
                true => Err(format!("its token: {error}")),
                false => {
                    tracing::warn!(%error, "could not look for a token of the bot");
                    Ok(())
                }
            })
    }

    /// Deletes the folders of `removal`. A link in one goes; what it leads to
    /// stays.
    pub(crate) async fn delete_folders(&self, removal: &Removal) -> Result<(), String> {
        let (bots, places) = (self.clone(), removal.places());
        let deleting = tokio::task::spawn_blocking(move || {
            places
                .into_iter()
                .try_for_each(|place| bots.delete_folder(place))
        });
        deleting.await.map_err(|error| error.to_string())?
    }

    /// What goes with `part`, without what is being deleted already.
    fn going(&self, part: Part) -> Result<Removal, Refused> {
        let mut record = self.state().record.clone();
        record.removal = None;
        record.remove(part)?;
        Ok(record.removal.unwrap_or_default())
    }

    /// What deleting `part` would delete.
    pub(crate) async fn would_remove(&self, part: Part) -> Result<BotRemoval, Refused> {
        self.readable()?;
        let removal = self.going(part)?;
        let base = match part {
            Part::Whole | Part::Discord => self.chat_folder(),
            Part::Channel(channel) => self.folder(channel),
        };
        let (bots, places, whole) = (self.clone(), removal.places(), removal.whole);
        let looking = tokio::task::spawn_blocking(move || {
            let mut files = BTreeSet::new();
            for place in places {
                if let Some(folder) = bots.own_folder(place)? {
                    list_files(&folder, &base, &mut files);
                }
            }
            let mut is_there = |file| files.remove(Path::new(file));
            let has_memory = whole && (is_there(memory::FILE) | is_there(memory::LOG));
            Ok((has_memory, files))
        });
        let looked = looking.await.map_err(|error| error.to_string());
        let (has_memory, files) = looked.and_then(|files| files).map_err(Refused::Folder)?;
        let shown = |path: &PathBuf| escape_controls(&path.to_string_lossy(), LineBreaks::Escape);
        let named = files.iter().take(NAMED_FILES).map(shown).collect();
        Ok(BotRemoval::new(
            /*chat*/ removal.chat.is_some(),
            /*channel_conversations*/
            removal.channels.values().map(BTreeSet::len).sum::<usize>() as u64,
            /*memory*/ has_memory,
            /*token*/ removal.token,
            named,
            /*file_count*/ files.len() as u64,
        ))
    }

    /// The folder of `place`; `None` where there is none.
    ///
    /// # Errors
    ///
    /// When it, or the bot's folder it is in, is a link or no folder: nothing
    /// Rho made is there.
    fn own_folder(&self, place: BotPlace) -> Result<Option<PathBuf>, String> {
        let folder = self.folder_in(place);
        let relative = folder
            .strip_prefix(&self.0.rho_home)
            .map_err(|error| error.to_string())?;
        let mut path = self.0.rho_home.clone();
        for component in relative {
            path.push(component);
            match path.symlink_metadata() {
                Ok(found) if found.is_dir() => {}
                Ok(_) => {
                    return Err(format!(
                    "{} is a link or no folder, so Rho deletes nothing there; remove it yourself",
                    path.display()
                ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(format!("{}: {error}", path.display())),
            }
        }
        Ok(Some(folder))
    }

    fn delete_folder(&self, place: BotPlace) -> Result<(), String> {
        match self.own_folder(place)? {
            Some(path) => {
                fs::remove_dir_all(&path).map_err(|error| format!("{}: {error}", path.display()))
            }
            None => Ok(()),
        }
    }
}

/// Adds the files below `folder` to `files`, by their path in `base`. A link
/// is one, and so is a folder that can't be read.
fn list_files(folder: &Path, base: &Path, files: &mut BTreeSet<PathBuf>) {
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let mut add = |path: &Path| files.insert(path.strip_prefix(base).unwrap_or(path).into());
        let Ok(entries) = fs::read_dir(&folder) else {
            add(&folder);
            continue;
        };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(_) | Err(_) => {
                    add(&entry.path());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "removal_tests.rs"]
mod tests;
