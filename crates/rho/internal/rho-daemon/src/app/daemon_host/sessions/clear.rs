//! Clears what deleted sessions left in Rho's databases and job records (see
//! [`rho_sessions::session::clearing`]), while the daemon runs.

use std::{collections::HashSet, path::Path};

use rho_sdk::SessionId;

use super::Sessions;
use crate::app::daemon_host::jobs::JobSubject;
use rho_sessions::{
    session::{
        clearing::{self, Gone},
        Session as StoredSession,
    },
    sqlite_support::is_lock_contention,
};

/// What this daemon knows between passes.
struct Progress {
    /// Whether the databases' logs may hold cleared text, as they may at the
    /// daemon's start.
    logs_hold_text: bool,
    /// Whether clearing what earlier deletes left failed, as for lack of
    /// space. It rewrites whole databases, so only the next daemon tries again.
    skips_leftovers: bool,
}

impl Sessions {
    /// Clears what is left of deleted sessions, at the daemon's start and
    /// after each delete, until the daemon starts stopping. What fails is
    /// tried again after the next check for sessions deleted elsewhere
    /// ([`Self::forget_deleted_sessions`]), or by the next daemon.
    pub(in crate::app::daemon_host) async fn clear_deleted_sessions(&self) {
        let mut progress = Progress {
            logs_hold_text: true,
            skips_leftovers: false,
        };
        let mut last_error = None;
        loop {
            let error = self.clear_deleted(&mut progress).await.err();
            let error = error.map(|error| format!("{error:#}"));
            if self.stopping.is_cancelled() {
                return;
            }
            // Once, rather than at each try.
            if let Some(error) = error.as_ref().filter(|_| error != last_error) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::clear", %error, "could not clear all text of deleted sessions yet");
            }
            last_error = error;
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = self.to_clear.notified() => {}
            }
        }
    }

    async fn clear_deleted(&self, progress: &mut Progress) -> anyhow::Result<()> {
        let mut pending = self.on_store(clearing::pending).await?;
        let mut cleared = Ok(());
        if !pending.gone.is_empty() {
            progress.logs_hold_text = true;
            cleared = self.clear_texts(pending.gone).await;
            pending = self.on_store(clearing::pending).await?;
        }
        if progress.logs_hold_text {
            self.on_store(clearing::empty_logs).await?;
            progress.logs_hold_text = false;
        }
        let stopping = self.stopping.clone();
        if pending.leftovers && !progress.skips_leftovers {
            progress.logs_hold_text = true;
            if let Err(error) = self.clear_leftovers().await {
                progress.skips_leftovers = !is_lock_contention(error.as_ref());
                return Err(error);
            }
        } else if pending.words_are_due {
            progress.logs_hold_text = true;
            self.on_store(move |root| clearing::clear_words(root, &stopping))
                .await?;
        } else {
            return cleared;
        }
        self.on_store(clearing::empty_logs).await?;
        progress.logs_hold_text = false;
        cleared
    }

    /// Clears what deletes left before Rho cleared it, once: from the
    /// databases, and from the job of every session nothing is saved under. An
    /// older Rho didn't tell a deleted session from one whose files are away,
    /// so such a job stays, without its text.
    async fn clear_leftovers(&self) -> anyhow::Result<()> {
        // The jobs first: a session that is saved after this look has none.
        let jobs = self.jobs.list();
        let saved = match jobs.is_empty() {
            // As in a new home, which has no sessions to look for either.
            true => HashSet::new(),
            false => self.saved_ids().await?,
        };
        for job in jobs {
            let JobSubject::Session { session: id } = job.subject else {
                continue;
            };
            let _reopening = self.reopening.lock(&id).await;
            if !saved.contains(id.as_str()) && !self.loaded().contains_key(&id) {
                self.jobs.clear_text_of(&id)?;
            }
        }
        // Last, so that a job that can't be saved doesn't have the databases
        // written anew at every start.
        let stopping = self.stopping.clone();
        self.on_store(move |root| {
            clearing::clear_leftovers(root, &stopping)?;
            clearing::leftovers_are_cleared(root)
        })
        .await
    }

    /// The ids of all saved sessions, whatever their workspace.
    async fn saved_ids(&self) -> anyhow::Result<HashSet<String>> {
        let home = self.rho_home.clone();
        tokio::task::spawn_blocking(move || StoredSession::ids_on_disk(&home)).await?
    }

    /// Has the words of deleted sessions cleared at once, rather than with the
    /// next merge that is due.
    pub(super) async fn clear_words_soon(&self) -> anyhow::Result<()> {
        // First what a delete cut short left, as its entry is dated anew when
        // its row goes. What fails here, the loop tries again and tells.
        let pending = self.on_store(clearing::pending).await?;
        let _ = self.clear_texts(pending.gone).await;
        self.on_store(clearing::words_are_wanted).await?;
        self.to_clear.notify_one();
        Ok(())
    }

    /// Clears the text of each of `sessions`, and forgets those that were
    /// deleted, as the delete itself does unless it was cut short or ran
    /// without the daemon. One that fails keeps its entry and holds up no
    /// other; the last failure is returned.
    async fn clear_texts(&self, sessions: Vec<Gone>) -> anyhow::Result<()> {
        // One look for all: an id may be saved for another workspace too.
        let saved = self.saved_ids().await;
        let mut result = Ok(());
        for gone in sessions {
            let cleared = async {
                let (gone, is_cleared) = self
                    .on_store(move |root| {
                        let is_cleared = clearing::clear_text(root, &gone)?;
                        Ok((gone, is_cleared))
                    })
                    .await?;
                if !is_cleared {
                    return Ok(());
                }
                if let Some(id) = gone
                    .deleted()
                    .and_then(|id| SessionId::from_string(id).ok())
                {
                    let saved = saved
                        .as_ref()
                        .map_err(|error| anyhow::anyhow!("{error:#}"))?;
                    // Under the lock, so none is reopened after it.
                    let _reopening = self.reopening.lock(&id).await;
                    let is_back = !gone.is_gone() || self.loaded().contains_key(&id);
                    if !saved.contains(id.as_str()) && !is_back {
                        self.try_forget_session(&id)?;
                        self.on_store(move |root| clearing::clear_drafts(root, id.as_str()))
                            .await?;
                    }
                }
                self.on_store(move |root| clearing::text_is_cleared(root, &gone))
                    .await
            };
            result = cleared.await.and(result);
        }
        result
    }

    /// Runs `work` on the session root, off the runtime's threads.
    pub(super) async fn on_store<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Path) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let root = rho_sessions::session::session_root_in(&self.rho_home);
        tokio::task::spawn_blocking(move || work(&root)).await?
    }
}

#[cfg(test)]
#[path = "clear_tests.rs"]
mod tests;
