//! Keeps what a session's agent saw of files (see [`SeenFiles`]) in the
//! session's folder, so a resumed or forked session still knows. A session
//! without a folder of its own keeps it in this process only.

use rho_tools::SeenFiles;

use super::Session;

/// Adds what the agent of `session` saw before, and keeps `seen` with it from
/// now on.
pub(crate) fn keep(seen: &SeenFiles, session: &Session) {
    let Some(log) = session.seen_files_log() else {
        return;
    };
    let kept = seen.keep_in(log.clone(), |log, error| {
        tracing::warn!(target: "rho_coding_agent::session::seen_files", %error, log = %log.display(), "could not save what the agent saw of a file");
    });
    if let Err(error) = kept {
        tracing::warn!(target: "rho_coding_agent::session::seen_files", %error, log = %log.display(), "could not keep what the agent sees of files");
    }
}

/// Adds what the agent of `parent` saw, for a fork, which has that agent's
/// conversation.
pub(crate) fn inherit(seen: &SeenFiles, parent: &Session) {
    let Some(log) = parent.seen_files_log() else {
        return;
    };
    if let Err(error) = seen.load(&log) {
        tracing::warn!(target: "rho_coding_agent::session::seen_files", %error, log = %log.display(), "could not load what the forked session saw of files");
    }
}
