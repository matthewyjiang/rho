//! `/pr` in the app: opening it, and the requests it needs, sent and answered
//! as background tasks.

use std::{
    sync::PoisonError,
    time::{Duration, Instant},
};

use rho_protocol::{ForgePullRequestAction, PullRequestId, PullRequestRead};
use tokio::task::JoinError;

use super::{
    super::{
        background_tasks::{OnCancel, TaskId, UiOutput},
        pull_requests::{Answer, Sent, Subject},
        App, Entry,
    },
    act::{Act, Ended},
    keys::NAME,
    CommentDrafts, PullRequestView, Scope,
};

/// Why nothing more is read once the followed session is gone.
const ENDED: &str = "the session ended";

/// A finished show.
#[derive(Debug)]
pub(in crate::tui) struct Shown {
    /// Whose pull requests `answer` has.
    subject: Subject,
    /// The one asked for; none for the branch's before one was known.
    asked: Option<PullRequestId>,
    /// `PullRequests::changes` when it was sent.
    changes: u64,
    answer: Result<Option<Answer>, String>,
}

impl App {
    /// Opens or closes `/pr`, or opens it and links what `args` names.
    pub(in crate::tui) fn execute_pull_request_command(
        &mut self,
        args: &str,
    ) -> anyhow::Result<()> {
        let text = args.trim();
        if text.is_empty() {
            self.toggle_panel(NAME);
            return Ok(());
        }
        let mut view = self.new_pull_request_view();
        // `12` alone is the repository's #12.
        let bare = text.bytes().all(|byte| byte.is_ascii_digit());
        let hash = if bare { "#" } else { "" };
        view.want(Act::Link(format!("{hash}{text}")));
        self.open_panel_as(NAME, view);
        self.refresh_pull_request_view();
        Ok(())
    }

    pub(super) fn new_pull_request_view(&mut self) -> PullRequestView {
        let known = &self.pull_requests;
        let mut view = PullRequestView::new(
            known.set().clone(),
            known.shown_on(self.statusline.branch()),
            CommentDrafts::clone(&self.pull_request_acts.drafts),
            self.pull_request_acts.under_way.clone(),
        );
        if let Some(detail) = known.detail() {
            view.show_detail(Box::new(detail.clone()));
        }
        view.of = self.pull_request_subject();
        if matches!(view.of, Some(Subject::Session(_))) {
            view.scope = Scope::Deciding(/*tree*/ None);
            // One for a list closed since is not all of this one's.
            self.tasks.abort(|id| *id == TaskId::PullRequestList);
            self.owe_daemon_jobs();
        }
        view
    }

    /// Starts an open `/pr` over once the terminal follows another session.
    fn follow_pull_request_subject(&mut self) -> bool {
        let followed = self.pull_request_subject();
        let view = self.window.docked::<PullRequestView>();
        let is_other = view.is_some_and(|view| view.of != followed);
        // One that ended still shows what it had.
        if followed.is_none() || !is_other {
            return false;
        }
        let view = self.new_pull_request_view();
        if let Some(open) = self.pull_request_view_mut() {
            *open = view;
        }
        true
    }

    /// Whose the pull request on screen is: the session's it was opened of
    /// over the list, else the followed one's.
    fn pull_request_view_subject(&self) -> Option<Subject> {
        let view = self.window.docked::<PullRequestView>();
        view.and_then(|view| view.opened().cloned())
            .map(Subject::Session)
            .or_else(|| self.pull_request_subject())
    }

    pub(super) fn pull_request_view_mut(&mut self) -> Option<&mut PullRequestView> {
        self.window.docked_mut()
    }

    /// How long from `now` until an open `/pr` has something to do.
    pub(in crate::tui) fn pull_request_view_due_in(&self, now: Instant) -> Option<Duration> {
        let view = self.window.docked::<PullRequestView>()?;
        let asking = self.tasks.contains(|id| *id == TaskId::PullRequestShow)
            || self.pull_request_view_subject().is_none();
        let looked_at = self.pull_requests.is_looked_at(now);
        let show = (!asking)
            .then(|| view.show_due_in(looked_at, now))
            .flatten();
        show.into_iter().chain(view.keys_work_in(now)).min()
    }

    /// Sends what an open `/pr` wants. Returns whether the screen changed.
    pub(in crate::tui) fn refresh_pull_request_view(&mut self) -> bool {
        let restarted = self.follow_pull_request_subject();
        let now = Instant::now();
        let looked_at = self.pull_requests.is_looked_at(now);
        // Before the list is read, which may be there only now.
        let decided = self
            .pull_request_view_mut()
            .is_some_and(PullRequestView::decide);
        self.refresh_pull_request_list(now);
        let asking = self.tasks.contains(|id| *id == TaskId::PullRequestShow);
        let followed = self.pull_request_subject();
        let subject = self.pull_request_view_subject();
        let changes = self.pull_requests.changes();
        let told = self.pull_requests.told();
        let daemon = self.info.session.daemon.daemon();
        let Some(view) = self.pull_request_view_mut() else {
            return false;
        };
        let mut changed = view.tick(now) || decided || restarted;
        if followed.is_none() && matches!(view.scope, Scope::Deciding(_)) {
            view.scope = Scope::Own;
            changed = true;
        }
        if subject.is_none() && view.unread.is_none() {
            view.say_unread(Some(ENDED.to_owned()));
            changed = true;
        }
        if let (None, Some(list)) = (&followed, view.list_mut()) {
            changed |= list.stopped(ENDED);
        }
        let wanted = view.wanted.take();
        let due = view
            .show_due_in(looked_at, now)
            .is_some_and(|due| due.is_zero());
        let show = match subject.clone() {
            Some(subject) if due && !asking => {
                let read = view.owed.take().unwrap_or_default();
                view.asked = Some((view.shown.clone(), now));
                Some((subject, view.shown.clone(), view.target(), read))
            }
            _ => None,
        };
        if let Some((subject, asked, target, read)) = show {
            let daemon = std::sync::Arc::clone(&daemon);
            self.tasks.spawn(
                TaskId::PullRequestShow,
                async move {
                    Shown {
                        subject: subject.clone(),
                        asked,
                        changes,
                        answer: subject.show(&daemon, target, read).await,
                    }
                },
                |result| UiOutput::PullRequestShow(result).into(),
            );
        }
        if let Some(act) = wanted {
            let subject = match &act {
                Act::Unlink {
                    from: Some(session),
                    ..
                } => Some(Subject::Session(session.clone())),
                Act::Link(_) => followed,
                Act::Unlink { from: None, .. } | Act::Forge { .. } => subject,
            };
            // A session that ended is linked to nothing more, and its forge
            // still acts.
            let subject = subject.unwrap_or_else(|| {
                Subject::Folder(self.info.session.daemon.workspace().to_path_buf())
            });
            self.pull_request_acts.under_way = Some(act.doing());
            let act = tokio::spawn(act.run(daemon, subject, told));
            // Once asked for it happens, whether or not the TUI goes on.
            self.tasks.track(
                TaskId::PullRequestAct,
                act,
                OnCancel::RunToCompletion,
                |result| UiOutput::PullRequestAct(result.map(Box::new)).into(),
            );
        }
        changed
    }

    /// Shows an open `/pr` the pull requests as they are now known.
    pub(in crate::tui) fn sync_pull_request_view(&mut self) {
        if self.pull_request_view_mut().is_none() {
            return;
        }
        let set = self.pull_requests.set().clone();
        let detail = self.pull_requests.detail().cloned();
        let followed = match self.pull_request_subject() {
            Some(Subject::Session(session)) => Some(session),
            Some(Subject::Folder(_)) | None => None,
        };
        if let Some(view) = self.pull_request_view_mut() {
            match (&view.scope, followed) {
                (Scope::Deciding(_) | Scope::Own, _) => view.show_set(set),
                (Scope::Family(_), Some(session)) => view.show_set_of(&session, set),
                (Scope::Family(_), None) => {}
            }
            if let Some(detail) = detail {
                view.show_detail(Box::new(detail));
            }
        }
    }

    /// The daemon told of a change, so an open `/pr` that is looked at reads
    /// what changed.
    pub(in crate::tui) fn owe_pull_request_view_detail(&mut self) {
        if self.pull_requests.is_looked_at(Instant::now()) {
            if let Some(view) = self.pull_request_view_mut() {
                view.owe_detail();
            }
        }
    }

    /// Takes what `subject` answered, a session under the followed one.
    fn show_listed_set(&mut self, subject: &Subject, answer: Answer) {
        if let (Subject::Session(session), Some(view)) = (subject, self.pull_request_view_mut()) {
            view.show_set_of(session, answer.set);
        }
    }

    /// Returns whether the screen changed.
    pub(in crate::tui) fn apply_pull_request_show(
        &mut self,
        result: Result<Shown, JoinError>,
    ) -> bool {
        let Ok(Shown {
            subject,
            asked,
            changes,
            answer,
        }) = result
        else {
            return false;
        };
        let (answer, unread) = match answer {
            // No session of this folder is saved to ask about.
            Ok(None) => (None, Some("send a message first".to_owned())),
            Ok(answer) => (answer, None),
            Err(why) => (None, Some(why)),
        };
        let detail = answer.as_ref().and_then(|answer| answer.detail.clone());
        let is_followed = self.pull_request_subject().as_ref() == Some(&subject);
        let missed_changes = is_followed && changes != self.pull_requests.changes();
        if let Some(answer) = answer {
            if is_followed {
                self.take_pull_requests(answer, Sent::Ask { changes });
            } else {
                self.show_listed_set(&subject, answer);
            }
        }
        let Some(view) = self.pull_request_view_mut() else {
            return true;
        };
        if view.shown == asked || asked.is_none() {
            view.say_unread(unread);
        }
        if let Some(detail) = detail {
            view.show_detail(detail);
        }
        // The branch's was asked for before anyone knew which it is.
        if asked.is_none() && view.detail().is_some() {
            if let Some((id, _)) = &mut view.asked {
                id.clone_from(&view.shown);
            }
        }
        if missed_changes {
            view.owe_detail();
        }
        true
    }

    /// Returns whether the screen changed.
    pub(in crate::tui) fn apply_pull_request_act(
        &mut self,
        result: Result<Box<Ended>, JoinError>,
    ) -> bool {
        self.pull_request_acts.under_way = None;
        let (said, linked) = match result {
            Ok(ended) => {
                if let (Ok(_), Act::Forge { id, action, .. }) = (&ended.said, &ended.act) {
                    if matches!(action, ForgePullRequestAction::Comment { .. }) {
                        self.pull_request_acts
                            .drafts
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(id);
                    }
                }
                // Another session may be followed by now, with its own, or
                // none any more.
                let subject = self.pull_request_subject();
                self.restart_pull_request_list();
                if self.pull_request_view_subject().as_ref() == Some(&ended.subject) {
                    self.follow_act(&ended);
                }
                if subject.as_ref() != Some(&ended.subject) {
                    if let Some(answer) = ended.answer {
                        let detail = answer.detail.clone();
                        self.show_listed_set(&ended.subject, answer);
                        if let Some(detail) = detail {
                            if subject.is_none() {
                                self.take_pull_request_of_ended(detail.clone());
                            }
                            if let Some(view) = self.pull_request_view_mut() {
                                view.show_detail(detail);
                            }
                        }
                    }
                    return self.say_act_ended(ended.said, /*linked*/ None);
                }
                let detail = ended
                    .answer
                    .as_ref()
                    .and_then(|answer| answer.detail.clone());
                if let Some(answer) = ended.answer {
                    self.take_pull_requests(answer, Sent::Act { told: ended.told });
                }
                if let (Some(view), Some(detail)) = (self.pull_request_view_mut(), detail) {
                    view.show_detail(detail);
                }
                (ended.said, ended.linked)
            }
            Err(error) => (Err(format!("could not finish: {error}")), None),
        };
        self.say_act_ended(said, linked)
    }

    /// Has the view read what the act it sent left behind.
    fn follow_act(&mut self, ended: &Ended) {
        // Read after the act, so nothing read before it may follow.
        let stale = self.tasks.contains(|id| *id == TaskId::PullRequestShow);
        self.tasks.abort(|id| *id == TaskId::PullRequestShow);
        let Some(view) = self.pull_request_view_mut() else {
            return;
        };
        if stale {
            view.asked = None;
        }
        let detail = ended
            .answer
            .as_ref()
            .and_then(|answer| answer.detail.as_ref());
        if let (Act::Forge { .. }, None) = (&ended.act, detail) {
            view.owed = Some(PullRequestRead::Fresh);
        }
    }

    /// Returns whether the screen changed.
    fn say_act_ended(
        &mut self,
        said: Result<String, String>,
        linked: Option<PullRequestId>,
    ) -> bool {
        if let Some(view) = self.pull_request_view_mut() {
            view.ended(said, linked);
            return true;
        }
        // The view is gone; the person still learns how it ended.
        match said {
            Ok(said) => self.notify_status(said),
            Err(why) => self.insert_entry(&Entry::Error(why)),
        }
        true
    }
}
