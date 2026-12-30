//! One pending replacement per Discord association. The file id also
//! identifies the save, even when two saves chose identical pixels.

use std::time::{Duration, SystemTime};

use rho_gateways::discord::api::ApiError;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    connection::{MAX_PAUSE, MIN_PAUSE},
    picture_file,
    service::{Bots, Refused},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Upload {
    Pending,
    Retry { after: SystemTime, why: String },
    Refused(String),
}

impl Upload {
    pub(super) fn reason(&self) -> String {
        match self {
            Self::Pending => "Updating the Discord picture".to_owned(),
            Self::Retry { why, .. } | Self::Refused(why) => why.clone(),
        }
    }

    pub(super) fn request(&mut self) {
        if matches!(self, Self::Refused(_)) {
            *self = Self::Pending;
        }
    }
}

impl Bots {
    fn pending_picture(&self) -> Option<(Uuid, Duration)> {
        let state = self.state();
        let bot = state.record.bot.as_ref()?;
        let wait = match bot.discord.as_ref()?.upload.as_ref()? {
            Upload::Pending => Duration::ZERO,
            Upload::Retry { after, .. } => {
                after.duration_since(SystemTime::now()).unwrap_or_default()
            }
            Upload::Refused(_) => return None,
        };
        Some((bot.picture?, wait))
    }

    pub(super) async fn pictures(&self) {
        let mut pause = MIN_PAUSE;
        loop {
            let changed = self.changed();
            let Some((id, wait)) = self.pending_picture() else {
                pause = MIN_PAUSE;
                changed.await;
                continue;
            };
            if !wait.is_zero() {
                tokio::select! {
                    () = changed => continue,
                    () = tokio::time::sleep(wait) => {}
                }
            }
            let _uploading = self.0.uploading.lock().await;
            if self.pending_picture() != Some((id, Duration::ZERO)) {
                continue;
            }
            let result = self.send_picture(id).await;
            let next = match result {
                Ok(()) => None,
                Err(error) => {
                    let why = error.to_string();
                    let delay = match error {
                        Refused::Discord(ApiError::TooSoon(delay)) => Some(delay),
                        Refused::Discord(ApiError::Unreachable(_)) | Refused::TokenNotRead(_) => {
                            let delay = pause;
                            pause = (pause * 2).min(MAX_PAUSE);
                            Some(delay)
                        }
                        _ => None,
                    };
                    Some(
                        match delay.and_then(|delay| SystemTime::now().checked_add(delay)) {
                            Some(after) => Upload::Retry { after, why },
                            None => Upload::Refused(why),
                        },
                    )
                }
            };
            drop(_uploading);
            self.save_outcome(id, next).await;
        }
    }

    // A disk error must retry the record write, not a completed PATCH.
    async fn save_outcome(&self, id: Uuid, next: Option<Upload>) {
        loop {
            let changed = self.changed();
            let saved = self.change(|record, _| {
                if let Some(bot) = record.bot.as_mut().filter(|bot| bot.picture == Some(id)) {
                    if let Some(discord) = bot
                        .discord
                        .as_mut()
                        .filter(|discord| discord.upload.is_some())
                    {
                        discord.upload.clone_from(&next);
                    }
                }
                Ok(())
            });
            match saved {
                Err(Refused::NotSaved(why)) => {
                    tracing::warn!(%why, "could not save Discord picture status");
                    tokio::select! {
                        () = tokio::time::sleep(MIN_PAUSE) => {},
                        () = changed => {},
                    }
                }
                _ => return,
            }
        }
    }

    async fn send_picture(&self, id: Uuid) -> Result<(), Refused> {
        let account = self.state().record.discord()?.account;
        let png = picture_file::read(&self.0.identity, id)?;
        let api = self.api().await?;
        let current = || {
            self.pending_picture()
                .is_some_and(|(pending, _)| pending == id)
        };
        api.replace_picture(account, &png, &current).await?;
        Ok(())
    }
}
