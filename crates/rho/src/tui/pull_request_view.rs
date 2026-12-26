//! `/pr`: the session's pull requests, one at a time: checks, review,
//! threads, comments and description, and what its forge lets a person do.
//!
//! The daemon reads and acts, through whichever forge serves the repository.
//! While the view is open it shows the pull request on screen
//! (`rho/session/pull_request/show`) at the pace and under the focus rules of
//! `pull_requests`, which also hands on each change the daemon tells of.
//!
//! A merge asks first and names the commit it merges. The daemon merges no
//! other, and the question closes when a new commit shows up under it.

use std::{
    borrow::Cow,
    cell::Cell,
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{
    ForgePullRequestAction, PullRequestActionKind, PullRequestDetail, PullRequestId,
    PullRequestMergeable, PullRequestRead, PullRequestState, PullRequestTarget, SessionId,
    SessionPullRequests,
};

use super::{
    composer_buffer::{ComposerBuffer, ComposerEditKey, EditOutcome},
    overlay_panel::{PanelBody, PanelKeyOutcome, PanelState},
    panel_text::indented_wrapped_lines,
    pull_request_set::still_looking,
    pull_requests::{is_current, same_heads, tone, SHOW_EVERY},
    request_focus::KeyHold,
    Theme,
};

mod act;
mod app;
mod body;
mod hints;
mod list;
mod list_app;
mod listed;
mod prompt;
mod rows;
mod tree;

use act::Act;
pub(super) use act::Ended;
pub(super) use app::Shown;
use list::{List, ListKey};
pub(super) use list_app::ListRead;
use listed::{listed, only, Checkout, Listed};
use prompt::{Asked, Confirm, Enter, Linker, Mode};
use tree::Tree;

/// The comments not sent, by pull request: one left with `Esc`, or by an
/// approval that took the screen, or that the forge refused.
type CommentDrafts = Arc<Mutex<HashMap<PullRequestId, String>>>;

/// What `/pr` keeps while it is closed, whatever session is followed.
#[derive(Debug, Default)]
pub(super) struct Acts {
    drafts: CommentDrafts,
    /// The act the daemon is doing, as the view says so.
    under_way: Option<String>,
}

/// What the last act or key came to, until the next key.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    Said(String),
    Failed(String),
}

/// Whose pull requests `/pr` has, and whether it lists them.
#[derive(Debug)]
enum Scope {
    /// The daemon has yet to say whether the session started any others, or
    /// how many pull requests it has. Keys do nothing until then, as each
    /// means something else to a list.
    ///
    /// Has the session's tree, or why it could not be read, once asked for.
    Deciding(Option<Result<Tree, String>>),
    /// The session's own, one at a time.
    Own,
    /// A list of its own and of those of the sessions under it.
    Family(Box<Family>),
}

#[derive(Debug)]
struct Family {
    list: List,
    /// The session whose pull request is open over the list; none while the
    /// list itself shows.
    opened: Option<SessionId>,
}

/// The most pull requests a session is shown one at a time with; more are
/// listed. As many as the row of numbers has room for at 80 columns, whatever
/// the repository's name: 69 columns of text, at least 35 of them for the
/// numbers, and 10 for one of five digits.
const AT_A_GLANCE: usize = 3;

/// The `/pr` overlay.
#[derive(Debug)]
pub(super) struct PullRequestView {
    set: SessionPullRequests,
    scope: Scope,
    /// One just linked, to open once the list is there.
    linked: Option<PullRequestId>,
    /// The last detail read of each.
    details: HashMap<PullRequestId, Box<PullRequestDetail>>,
    /// The one on screen, once there is any.
    shown: Option<PullRequestId>,
    /// Why the last show failed, when no answer came at all.
    unread: Option<String>,
    mode: Mode,
    /// Keys do nothing yet: they were typed for a prompt that closed by
    /// itself.
    hold: KeyHold,
    notice: Option<Notice>,
    /// The act the daemon is doing, as it says so. Nothing else starts
    /// meanwhile.
    under_way: Option<String>,
    /// An act to send.
    wanted: Option<Act>,
    drafts: CommentDrafts,
    /// The pull request last asked for, none for the branch's before one is
    /// known, and when.
    asked: Option<(Option<PullRequestId>, Instant)>,
    /// A show to send whatever [`Self::asked`] says, and how it reads.
    owed: Option<PullRequestRead>,
    panel: PanelState,
    /// The panel's text width as last painted, which `Up` and `Down` in a
    /// comment go by.
    painted_width: Cell<Option<usize>>,
}

impl PullRequestView {
    /// Opens on `shown` with what is known already. `under_way` is an act
    /// that a view closed since started.
    fn new(
        set: SessionPullRequests,
        shown: Option<PullRequestId>,
        drafts: CommentDrafts,
        under_way: Option<String>,
    ) -> Self {
        let mut view = Self {
            set,
            scope: Scope::Own,
            linked: None,
            details: HashMap::new(),
            shown,
            unread: None,
            mode: Mode::Browse,
            hold: KeyHold::Released,
            notice: None,
            under_way,
            wanted: None,
            drafts,
            asked: None,
            owed: None,
            panel: PanelState::default(),
            painted_width: Cell::new(None),
        };
        view.settle(/*at*/ 0);
        view
    }

    /// The pull requests, and which of them is on screen.
    fn listed(&self) -> (Vec<Listed<'_>>, usize) {
        let all = listed(&self.set);
        let at = self.position(&all).unwrap_or(0);
        (all, at)
    }

    fn position(&self, all: &[Listed<'_>]) -> Option<usize> {
        all.iter()
            .position(|one| Some(one.id) == self.shown.as_ref())
    }

    fn detail(&self) -> Option<&PullRequestDetail> {
        self.details.get(self.shown.as_ref()?).map(Box::as_ref)
    }

    /// The detail while its forge can do `action` to it as it is.
    fn allows(&self, action: PullRequestActionKind) -> Option<&PullRequestDetail> {
        self.detail().filter(|detail| {
            let state = detail.summary.state;
            let fits = match action {
                PullRequestActionKind::Merge => {
                    state == PullRequestState::Open && !prompt::merge_methods(detail).is_empty()
                }
                PullRequestActionKind::Draft => state == PullRequestState::Open,
                PullRequestActionKind::Ready => state == PullRequestState::Draft,
                _ => true,
            };
            fits && detail.actions.contains(&action)
        })
    }

    /// How to ask the daemon for the one on screen.
    fn target(&self) -> PullRequestTarget {
        let (all, at) = self.listed();
        let shown = all.get(at);
        match shown.map(|shown| (shown.link, shown.checkout)) {
            Some((Some(link), _)) => PullRequestTarget::Linked {
                pull_request: link.url.clone(),
            },
            Some((None, Some(Checkout::Repo(folder)))) => PullRequestTarget::Repo {
                folder: folder.clone(),
            },
            Some((None, Some(Checkout::Folder) | None)) | None => PullRequestTarget::Branch,
        }
    }

    fn family(&self) -> Option<&Family> {
        match &self.scope {
            Scope::Family(family) => Some(family),
            Scope::Deciding(_) | Scope::Own => None,
        }
    }

    fn family_mut(&mut self) -> Option<&mut Family> {
        match &mut self.scope {
            Scope::Family(family) => Some(family),
            Scope::Deciding(_) | Scope::Own => None,
        }
    }

    /// The list, while it is on screen.
    fn list(&self) -> Option<&List> {
        let family = self.family()?;
        family.opened.is_none().then_some(&family.list)
    }

    fn list_mut(&mut self) -> Option<&mut List> {
        let family = self.family_mut()?;
        family.opened.is_none().then_some(&mut family.list)
    }

    /// The session whose pull request is open over the list.
    fn opened(&self) -> Option<&SessionId> {
        self.family()?.opened.as_ref()
    }

    /// Whether what shows goes by the daemon's jobs.
    fn follows_jobs(&self) -> bool {
        matches!(self.scope, Scope::Deciding(_)) || self.list().is_some()
    }

    /// Takes the session's tree as it is now, or why the jobs could not be
    /// read. Returns whether anything changed.
    fn show_tree(&mut self, tree: Result<Tree, String>) -> bool {
        match (&mut self.scope, tree) {
            (Scope::Family(family), Ok(tree)) => family.list.show_tree(tree),
            // A failed read is asked for again.
            (Scope::Deciding(held), tree) => {
                let read = Some(tree);
                let changed = *held != read;
                *held = read;
                self.decide() || changed
            }
            (Scope::Family(_), Err(_)) | (Scope::Own, _) => false,
        }
    }

    /// Lists the pull requests where the session started others or has more
    /// than [`AT_A_GLANCE`], once that is known. What is open stays as it is
    /// when more come. Returns whether it decided.
    fn decide(&mut self) -> bool {
        let Scope::Deciding(Some(Ok(tree))) = &self.scope else {
            return false;
        };
        let set = &self.set;
        let count = listed(set).len();
        let lists = tree.has_children()
            || count > AT_A_GLANCE
            // The list says that they are missing.
            || set.repos_left_out > 0;
        // Not for one slow lookup that changes nothing.
        let may_list = set.branch.is_none() || count + still_looking(set) > AT_A_GLANCE;
        if !lists && may_list && self.unread.is_none() {
            return false;
        }
        self.scope = if lists {
            Scope::Family(Box::new(Family {
                list: List::new(tree.clone(), set.clone()),
                opened: None,
            }))
        } else {
            Scope::Own
        };
        self.open_linked();
        true
    }

    /// Opens `id` of `session` over the list.
    fn open(&mut self, id: PullRequestId, session: SessionId) {
        let Some(family) = self.family_mut() else {
            return;
        };
        let set = family.list.set_of(&session);
        let set = set.map(|set| only(set, &id)).unwrap_or_default();
        family.opened = Some(session);
        self.set = set;
        self.shown = None;
        self.asked = None;
        self.go_to(Some(id));
    }

    /// Opens the one just linked, once there is something to open it over.
    fn open_linked(&mut self) {
        let list = match &self.scope {
            Scope::Deciding(_) => return,
            Scope::Own => {
                if let Some(id) = self.linked.take() {
                    self.go_to(Some(id));
                }
                return;
            }
            Scope::Family(family) => &family.list,
        };
        // It is linked to the session itself, never to one under it.
        let Some(top) = list.top().filter(|_| list.is_read()).cloned() else {
            return;
        };
        let Some(id) = self.linked.take() else {
            return;
        };
        // What was being typed was for the list.
        self.hold = KeyHold::opened(Instant::now());
        if let Some(family) = self.family_mut() {
            // It opened without one.
            family.list.clear_filter();
        }
        self.open(id, top);
    }

    /// Takes the pull requests of `session` as they are now, one of the list.
    fn show_set_of(&mut self, session: &SessionId, set: SessionPullRequests) {
        let Some(family) = self.family_mut() else {
            return;
        };
        family.list.show_set(session, set.clone());
        if family.opened.as_ref() != Some(session) {
            return;
        }
        let shown = self.shown.as_ref();
        let set = shown.map(|id| only(&set, id)).unwrap_or_default();
        if listed(&set).is_empty() {
            // Unlinked, and the list says what is left.
            if let Some(family) = self.family_mut() {
                family.opened = None;
            }
        }
        self.show_set(set);
    }

    /// The sessions the one on screen can be unlinked from.
    fn linkers(&self) -> Vec<Linker> {
        let (all, at) = self.listed();
        let Some(shown) = all.get(at) else {
            return Vec::new();
        };
        match &self.scope {
            Scope::Family(family) => match &family.opened {
                Some(session) => family.list.linkers(shown.id, session),
                None => Vec::new(),
            },
            Scope::Deciding(_) => Vec::new(),
            Scope::Own => shown
                .link
                .map(|link| Linker {
                    session: None,
                    title: String::new(),
                    url: link.url.clone(),
                    watched: link.watched,
                })
                .into_iter()
                .collect(),
        }
    }

    /// Takes the session's pull requests as they are now.
    fn show_set(&mut self, set: SessionPullRequests) {
        let (_, at) = self.listed();
        self.set = set;
        self.settle(at);
    }

    /// Takes `detail`, unless the one held is newer.
    fn show_detail(&mut self, detail: Box<PullRequestDetail>) {
        let id = detail.summary.id.clone();
        let newer = self
            .details
            .get(&id)
            .is_none_or(|held| held.read_at <= detail.read_at);
        if newer {
            self.details.insert(id, detail);
            self.close_outdated_question();
        }
    }

    /// Puts one of the set on screen, the one now at `at` when the one shown
    /// is gone, and closes what was asked about another.
    fn settle(&mut self, at: usize) {
        let all = listed(&self.set);
        if self.position(&all).is_none() {
            let shown = all.get(at).or(all.last()).map(|one| one.id.clone());
            if !matches!(self.mode, Mode::Browse) {
                self.hold = KeyHold::opened(Instant::now());
            }
            self.go_to(shown);
        }
        self.close_outdated_question();
    }

    fn go_to(&mut self, shown: Option<PullRequestId>) {
        if self.shown != shown {
            self.shown = shown;
            self.unread = None;
            self.mode = Mode::Browse;
            self.panel = PanelState::default();
        }
    }

    /// Closes a merge question whose commit is no longer the head: what was
    /// read before answering it is not what would merge.
    fn close_outdated_question(&mut self) {
        let Mode::Confirm(Confirm {
            on,
            what: Asked::Merge { saw, .. },
            ..
        }) = &self.mode
        else {
            return;
        };
        let (all, at) = self.listed();
        let summary = all.get(at).and_then(|shown| shown.summary);
        let detail = self.details.get(on).map(|detail| &detail.summary);
        let moved = [summary, detail]
            .into_iter()
            .flatten()
            // An adapter may leave the commit out of a summary.
            .any(|now| !now.head_oid.is_empty() && !same_heads(now, saw));
        if moved {
            let number = on.number;
            let notice = format!("#{number} has changed: look at it again, then merge");
            self.notice = Some(Notice::Failed(notice));
            self.mode = Mode::Browse;
            self.hold = KeyHold::opened(Instant::now());
        }
    }

    /// Owes a show when the daemon told of a change the detail held is from
    /// before.
    fn owe_detail(&mut self) {
        let (all, at) = self.listed();
        let current = all.get(at).is_some_and(|shown| {
            shown.summary.is_some_and(|summary| {
                self.detail()
                    .is_some_and(|detail| is_current(detail, summary))
            })
        });
        if !current && self.owed.is_none() {
            self.owed = Some(PullRequestRead::Cached);
        }
    }

    /// How long from `now` until the pull request on screen is to be asked
    /// for; `None` while nobody looks, unless a read is owed.
    fn show_due_in(&self, looked_at: bool, now: Instant) -> Option<Duration> {
        if self.list().is_some() {
            return None;
        }
        if self.owed.is_some() {
            return Some(Duration::ZERO);
        }
        looked_at.then(|| match &self.asked {
            Some((id, at)) if *id == self.shown => {
                (*at + SHOW_EVERY).saturating_duration_since(now)
            }
            _ => Duration::ZERO,
        })
    }

    /// How long from `now` until keys work that do not yet.
    fn keys_work_in(&self, now: Instant) -> Option<Duration> {
        if let Some(end) = self.hold.until() {
            return Some(end.saturating_duration_since(now));
        }
        match &self.mode {
            Mode::Confirm(confirm) => confirm.opens_in(now),
            Mode::Browse | Mode::Comment { .. } => None,
        }
    }

    /// Returns whether the screen changed.
    fn tick(&mut self, now: Instant) -> bool {
        let held = self.hold;
        self.hold.drawn(now);
        let confirm = match &mut self.mode {
            Mode::Confirm(confirm) => confirm.tick(now),
            Mode::Browse | Mode::Comment { .. } => false,
        };
        self.hold != held || confirm
    }

    /// Wants `act` done, unless another is under way.
    fn want(&mut self, act: Act) {
        self.mode = Mode::Browse;
        if let Some(doing) = &self.under_way {
            let notice = format!("could not {}: {doing}", act.verb());
            self.notice = Some(Notice::Failed(notice));
        } else {
            self.under_way = Some(act.doing());
            self.wanted = Some(act);
        }
    }

    fn want_forge(&mut self, action: ForgePullRequestAction, seen: Option<String>) {
        if let Some(id) = self.shown.clone() {
            let target = self.target();
            self.want(Act::Forge {
                id,
                target,
                action,
                seen,
            });
        }
    }

    /// Shows how the act under way ended.
    fn ended(&mut self, said: Result<String, String>, linked: Option<PullRequestId>) {
        self.under_way = None;
        self.notice = Some(match said {
            Ok(said) => Notice::Said(said),
            Err(why) => Notice::Failed(why),
        });
        if linked.is_some() {
            self.linked = linked;
            self.open_linked();
        }
    }

    /// Whether plain keys are text, so a burst of them is a paste.
    pub(super) fn is_typing(&self) -> bool {
        matches!(self.mode, Mode::Comment { .. })
    }

    /// Pasted text goes into the comment being typed, and else nowhere.
    pub(super) fn paste(&mut self, pasted: &str) {
        if let Some(list) = self.list_mut() {
            list.paste(pasted);
            return;
        }
        if let Mode::Comment { text, .. } = &mut self.mode {
            text.insert_text(pasted);
        }
        self.keep_draft();
    }

    /// Keeps the comment as typed so far, whatever closes the view.
    fn keep_draft(&self) {
        if let Mode::Comment { on, text } = &self.mode {
            let mut drafts = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
            if text.is_empty() {
                drafts.remove(on);
            } else {
                drafts.insert(on.clone(), text.text().to_owned());
            }
        }
    }

    /// Goes `by` pull requests further, around the ends.
    fn step(&mut self, by: isize) {
        let (all, at) = self.listed();
        if all.len() > 1 {
            let next = (at as isize + by).rem_euclid(all.len() as isize) as usize;
            let next = all[next].id.clone();
            self.go_to(Some(next));
        }
    }

    fn browse_key(&mut self, key: KeyEvent, now: Instant) -> PanelKeyOutcome {
        match (key.modifiers, key.code) {
            (_, KeyCode::Tab) => self.step(1),
            (_, KeyCode::BackTab) => self.step(-1),
            (_, KeyCode::Esc) if self.opened().is_some() => {
                let shown = self.shown.clone();
                if let Some(family) = self.family_mut() {
                    family.opened = None;
                    // Its row may be elsewhere by now, as after a merge.
                    if let Some(id) = shown {
                        family.list.select(&id);
                    }
                }
            }
            // Closes other panels; here it may be the second of an `Enter`
            // that just confirmed something.
            (_, KeyCode::Enter) => {}
            (KeyModifiers::NONE, KeyCode::Char('o')) => self.open_in_browser(),
            (KeyModifiers::NONE, KeyCode::Char('m' | 'c' | 'r' | 'u'))
                if self.under_way.is_some() => {}
            (KeyModifiers::NONE, KeyCode::Char('m')) => self.ask_to_merge(now),
            (KeyModifiers::NONE, KeyCode::Char('c')) => self.begin_comment(),
            (KeyModifiers::NONE, KeyCode::Char('r')) => {
                if self.allows(PullRequestActionKind::Ready).is_some() {
                    self.want_forge(ForgePullRequestAction::Ready, /*seen*/ None);
                } else if self.allows(PullRequestActionKind::Draft).is_some() {
                    self.want_forge(ForgePullRequestAction::Draft, /*seen*/ None);
                }
            }
            (KeyModifiers::NONE, KeyCode::Char('u')) => {
                let linkers = self.linkers();
                if let (Some(id), false) = (self.shown.clone(), linkers.is_empty()) {
                    self.mode = Mode::Confirm(Confirm::new(id, Asked::Unlink(linkers), now));
                }
            }
            _ => return PanelKeyOutcome::Unhandled,
        }
        PanelKeyOutcome::Handled
    }

    fn ask_to_merge(&mut self, now: Instant) {
        let Some(detail) = self.allows(PullRequestActionKind::Merge) else {
            return;
        };
        if detail.mergeable == PullRequestMergeable::Conflicting {
            let notice = format!(
                "could not merge #{}: it conflicts with {}",
                detail.summary.id.number, detail.base
            );
            self.notice = Some(Notice::Failed(notice));
            return;
        }
        let what = Asked::Merge {
            saw: Box::new(detail.summary.clone()),
            methods: prompt::merge_methods(detail),
        };
        self.mode = Mode::Confirm(Confirm::new(detail.summary.id.clone(), what, now));
        self.close_outdated_question();
    }

    fn begin_comment(&mut self) {
        let Some(detail) = self.allows(PullRequestActionKind::Comment) else {
            return;
        };
        let on = detail.summary.id.clone();
        let drafts = self.drafts.lock().unwrap_or_else(PoisonError::into_inner);
        let draft = drafts.get(&on).cloned().unwrap_or_default();
        drop(drafts);
        let mut text = Box::<ComposerBuffer>::default();
        text.replace_all(draft, Vec::new());
        self.mode = Mode::Comment { on, text };
    }

    fn open_in_browser(&mut self) {
        use rho_providers::auth::browser::{try_open, BrowserAvailability, BrowserOpen};
        let (all, at) = self.listed();
        let Some(url) = all.get(at).map(|one| one.url.to_owned()) else {
            return;
        };
        // The address is an adapter's word: only a page opens.
        let opened = if url.starts_with("https://") || url.starts_with("http://") {
            try_open(&url, BrowserAvailability::from_process())
        } else {
            BrowserOpen::Failed
        };
        self.notice = Some(match opened {
            BrowserOpen::Launched => Notice::Said("opened in your browser".to_owned()),
            BrowserOpen::Skipped | BrowserOpen::Failed => {
                Notice::Failed(format!("could not open a browser: {url}"))
            }
        });
    }

    fn comment_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        let Mode::Comment { text, .. } = &mut self.mode else {
            return PanelKeyOutcome::Unhandled;
        };
        match (key.modifiers, key.code) {
            (_, KeyCode::PageUp | KeyCode::PageDown) => return PanelKeyOutcome::Unhandled,
            (KeyModifiers::CONTROL, KeyCode::Char('c')) => return PanelKeyOutcome::Unhandled,
            (_, KeyCode::Esc) => self.mode = Mode::Browse,
            (KeyModifiers::NONE, KeyCode::Enter) => {
                let body = text.text().trim().to_owned();
                if body.is_empty() {
                    self.mode = Mode::Browse;
                } else {
                    self.want_forge(ForgePullRequestAction::Comment { body }, /*seen*/ None);
                }
            }
            _ => {
                if let Some(width) = self.painted_width.get() {
                    text.retain_paint(/*view_start*/ 0, prompt::comment_width(width));
                }
                if let Some(edit) = ComposerEditKey::from_key(key) {
                    if let EditOutcome::VerticalEdge(direction) = text.apply_edit(edit) {
                        text.move_vertically(direction);
                    }
                }
                self.keep_draft();
            }
        }
        PanelKeyOutcome::Handled
    }

    fn confirm_key(&mut self, key: KeyEvent, now: Instant) -> PanelKeyOutcome {
        let Mode::Confirm(confirm) = &mut self.mode else {
            return PanelKeyOutcome::Unhandled;
        };
        match (key.modifiers, key.code) {
            // Scrolls, to look once more before answering.
            (
                _,
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End,
            )
            | (KeyModifiers::CONTROL, KeyCode::Char('c')) => return PanelKeyOutcome::Unhandled,
            (_, KeyCode::Tab) => confirm.step(1),
            (_, KeyCode::BackTab) => confirm.step(-1),
            (KeyModifiers::NONE, KeyCode::Enter) => match confirm.enter(now) {
                Enter::TooEarly => {}
                Enter::Confirms => self.confirmed(),
            },
            // Anything else was not meant as an answer.
            _ => self.mode = Mode::Browse,
        }
        PanelKeyOutcome::Handled
    }

    fn confirmed(&mut self) {
        let Mode::Confirm(confirm) = std::mem::take(&mut self.mode) else {
            return;
        };
        match confirm.what {
            Asked::Merge { saw, methods } => {
                let action = ForgePullRequestAction::Merge {
                    method: methods[0],
                    head_oid: saw.head_oid,
                };
                self.want_forge(action, saw.seen);
            }
            Asked::Unlink(mut linkers) => {
                let Linker { session, url, .. } = linkers.swap_remove(0);
                self.want(Act::Unlink {
                    id: confirm.on,
                    url,
                    from: session,
                });
            }
        }
    }

    /// How the last act ended, or that one is under way.
    fn said(&self) -> Option<(String, Style)> {
        match (&self.notice, &self.under_way) {
            (Some(Notice::Failed(why)), _) => Some((why.clone(), Theme::error())),
            (_, Some(doing)) => Some((format!("{doing}…"), Theme::dim())),
            (Some(Notice::Said(said)), None) => Some((said.clone(), Theme::success())),
            (None, None) => None,
        }
    }

    fn key(&mut self, key: KeyEvent, now: Instant) -> PanelKeyOutcome {
        if matches!(self.scope, Scope::Deciding(_)) && key.code != KeyCode::Esc {
            return PanelKeyOutcome::Handled;
        }
        if self.hold.holds(now) {
            self.hold.key_ignored(now);
            return PanelKeyOutcome::Handled;
        }
        self.notice = None;
        if let Some(list) = self.list_mut() {
            return match list.key(key) {
                ListKey::Handled => PanelKeyOutcome::Handled,
                ListKey::Open(id, session) => {
                    self.open(id, session);
                    PanelKeyOutcome::Handled
                }
                ListKey::Unhandled => PanelKeyOutcome::Unhandled,
            };
        }
        match self.mode {
            Mode::Browse => self.browse_key(key, now),
            Mode::Comment { .. } => self.comment_key(key),
            Mode::Confirm(_) => self.confirm_key(key, now),
        }
    }

    /// Why the one on screen could not be read.
    fn unread(&self, shown: &Listed<'_>, now: i64) -> Option<String> {
        self.unread
            .clone()
            .or_else(|| Some(listed::trouble_text(shown.trouble?, now)))
    }
}

impl PanelBody for PullRequestView {
    fn state(&self) -> &PanelState {
        self.list().map_or(&self.panel, |list| &list.panel)
    }

    fn state_mut(&mut self) -> &mut PanelState {
        if self.list().is_some() {
            if let Scope::Family(family) = &mut self.scope {
                return &mut family.list.panel;
            }
        }
        &mut self.panel
    }

    fn title(&self) -> &str {
        if self.list().is_some() {
            "Pull requests"
        } else {
            "Pull request"
        }
    }

    fn footer(&self, width: usize) -> Cow<'_, str> {
        // Hints show once their keys work.
        if self.hold != KeyHold::Released {
            return "".into();
        }
        match (&self.scope, self.list()) {
            (Scope::Deciding(_), _) => "Esc close".into(),
            (_, Some(list)) => list.footer().into(),
            (_, None) => hints::of(self, width).into(),
        }
    }

    fn cursor_rows(&self, width: usize) -> Option<std::ops::Range<usize>> {
        self.list().map(|list| list.cursor_rows(width))
    }

    fn body_lines(&self, width: usize, _now: Instant) -> Vec<Line<'static>> {
        if let Scope::Deciding(tree) = &self.scope {
            return match tree {
                Some(Err(why)) => {
                    let text = format!("could not list the sessions: {why}");
                    indented_wrapped_lines(&text, 1, width, Theme::warning())
                }
                Some(Ok(_)) | None => vec![Line::from(Span::styled(" Loading", Theme::dim()))],
            };
        }
        if let Some(list) = self.list() {
            return list.body_lines(width);
        }
        let now = chrono::Utc::now().timestamp();
        let (all, at) = self.listed();
        let Some(shown) = all.get(at) else {
            let (text, style) = match &self.unread {
                Some(why) => (
                    format!("could not read pull requests: {why}"),
                    Theme::warning(),
                ),
                None => (listed::none_text(&self.set, now), Theme::dim()),
            };
            return indented_wrapped_lines(&text, 1, width, style);
        };
        let numbers: Vec<_> = all
            .iter()
            .map(|one| {
                let detail = self.details.get(one.id).map(Box::as_ref);
                let style = one
                    .summary
                    .map_or(Theme::dim(), |summary| tone(summary, detail).style());
                (one.id, style)
            })
            .collect();
        let mut lines = vec![body::strip_line(&numbers, at, width), Line::default()];
        let unread = self.unread(shown, now);
        let linkers = match self.scope {
            Scope::Family(_) => self.linkers(),
            Scope::Deciding(_) | Scope::Own => Vec::new(),
        };
        lines.extend(body::linked_by(&linkers, width));
        lines.extend(body::body_lines(
            shown,
            self.detail(),
            unread.as_deref(),
            width,
        ));
        lines
    }

    fn pinned_lines(&self, width: usize) -> Vec<Line<'static>> {
        if let Some(list) = self.list() {
            return list.pinned_lines(width, self.said());
        }
        self.painted_width.set(Some(width));
        // The scrollbar's column is free down here.
        let rule = || Line::from(Span::styled("─".repeat(width + 1), Theme::dim()));
        let asked = match &self.mode {
            Mode::Browse => Vec::new(),
            Mode::Comment { text, .. } => prompt::comment_lines(text, width),
            Mode::Confirm(confirm) => confirm.lines(self.detail(), width),
        };
        if !asked.is_empty() {
            return std::iter::once(rule()).chain(asked).collect();
        }
        let Some((text, style)) = self.said() else {
            return Vec::new();
        };
        std::iter::once(rule())
            .chain(indented_wrapped_lines(&text, 1, width, style))
            .collect()
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        self.key(key, Instant::now())
    }
}

#[cfg(test)]
#[path = "pull_request_view_tests.rs"]
mod tests;
