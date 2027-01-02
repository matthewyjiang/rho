//! GitLab pages by discussion, not activity: the newest reply can be on page one.

use std::collections::HashSet;

use serde::Deserialize;

use super::super::super::model::{Post, Thread, ThreadSide, ThreadState};
use super::super::super::script::call::ANSWER_MAX_BYTES;
use super::{seconds, GitLab, MergeRequest, ReadError, User, PAGE};

#[derive(Default)]
pub(super) struct DiscussionPosts {
    pub(super) posts: Vec<Post>,
    pub(super) threads: Vec<Thread>,
    pub(super) older_posts: u32,
    pub(super) older_threads: u32,
}

pub(super) async fn read(
    api: &GitLab,
    path: &str,
    mr: &MergeRequest,
) -> Result<DiscussionPosts, ReadError> {
    if mr.user_notes_count == 0 {
        return Ok(DiscussionPosts::default());
    }
    let mut discussions = Vec::new();
    let mut page = 1u32;
    let mut bytes = 0;
    loop {
        let query = format!("{path}/discussions?per_page={PAGE}&page={page}");
        let answer = api.get_page::<Discussion>(&query).await?.ok_or_else(|| {
            ReadError::Failed("GitLab could not read merge request discussions. Check access to the merge request.".into())
        })?;
        // The entire discussion history travels in one detail response.
        bytes += answer.bytes;
        if bytes > ANSWER_MAX_BYTES {
            return Err(ReadError::Failed(format!("GitLab discussions need at least {bytes} bytes, above the {ANSWER_MAX_BYTES} byte limit. Open the merge request in GitLab.")));
        }
        discussions.extend(answer.rows);
        // GitLab filters unreadable notes *after* pagination, so even a short
        // page can have successors. Never publish a partial watch baseline.
        let Some(next) = answer.next else { break };
        if page.checked_add(1) != Some(next) {
            return Err(ReadError::Failed(
                "GitLab returned inconsistent discussion pages. Refresh the merge request.".into(),
            ));
        }
        page = next;
    }
    collect(discussions, mr)
}

#[derive(Deserialize)]
struct Discussion {
    id: String,
    notes: Vec<Note>,
}

#[derive(Deserialize)]
struct Note {
    id: u64,
    author: User,
    body: String,
    created_at: String,
    system: bool,
    /// Whether only the project's members see it.
    #[serde(default)]
    internal: bool,
    position: Option<Position>,
    resolved: Option<bool>,
}

#[derive(Deserialize)]
struct Position {
    old_path: Option<String>,
    new_path: Option<String>,
    old_line: Option<u32>,
    new_line: Option<u32>,
    head_sha: Option<String>,
}

impl Note {
    fn post(self, url: &str) -> Post {
        Post {
            id: self.id.to_string(),
            author: self.author.username,
            avatar_url: self.author.avatar_url,
            author_association: None,
            at: seconds(&self.created_at).unwrap_or_default(),
            body: self.body,
            verdict: None,
            url: format!("{url}#note_{}", self.id),
            restricted: self.internal,
        }
    }
}

fn collect(discussions: Vec<Discussion>, mr: &MergeRequest) -> Result<DiscussionPosts, ReadError> {
    let mut result = DiscussionPosts::default();
    let mut general = Vec::new();
    let mut seen = HashSet::new();
    for Discussion { id, mut notes } in discussions {
        notes.retain(|note| !note.system);
        if notes.iter().any(|note| !seen.insert(note.id)) {
            return Err(ReadError::Failed(
                "GitLab repeated merge request notes during pagination. Refresh the merge request."
                    .into(),
            ));
        }
        let Some(position) = notes.first_mut().and_then(|root| root.position.take()) else {
            general.extend(notes);
            continue;
        };
        let (path, line, side) = match (position.new_line, position.old_line) {
            (Some(line), _) => (position.new_path, Some(line), Some(ThreadSide::New)),
            (None, Some(line)) => (position.old_path, Some(line), Some(ThreadSide::Old)),
            (None, None) => (position.new_path.or(position.old_path), None, None),
        };
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            return Err(ReadError::Failed("GitLab returned a review position without a file path. Open the discussion in GitLab.".into()));
        };
        // Resolving a discussion resolves its notes. A later unresolved reply
        // reopens it, even when the original diff note is still resolved.
        let state = if notes[0].resolved == Some(true)
            && !notes.iter().any(|note| note.resolved == Some(false))
        {
            ThreadState::Resolved
        } else if matches!((&position.head_sha, &mr.sha), (Some(base), Some(head)) if base != head)
        {
            ThreadState::Outdated
        } else {
            ThreadState::Open
        };
        result.threads.push(Thread {
            id,
            path,
            line,
            side,
            state,
            comments: notes
                .into_iter()
                .map(|note| note.post(&mr.web_url))
                .collect(),
            more_comments: 0,
        });
    }
    if seen.len() < mr.user_notes_count as usize {
        return Err(ReadError::Failed(format!("GitLab returned only {} of {} merge request notes. Refresh or check the discussions in GitLab.", seen.len(), mr.user_notes_count)));
    }
    // Replies to a general discussion can interleave with other discussions.
    general.sort_by_cached_key(|note| (seconds(&note.created_at), note.id));
    result.posts = general
        .into_iter()
        .map(|note| note.post(&mr.web_url))
        .collect();
    Ok(result)
}

#[cfg(test)]
#[path = "discussions_tests.rs"]
mod tests;
