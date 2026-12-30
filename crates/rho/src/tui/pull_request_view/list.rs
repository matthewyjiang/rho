//! The list `/pr` opens on for a session that started others or has many pull
//! requests: every one of its tree on a row of its own, most pressing first.
//! Typing filters it; `Enter` opens one, or what a row folds away.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::Path,
    time::Instant,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{PullRequestId, SessionId, SessionPullRequests};

use rho_sessions::presentation::label::plural;

use super::{
    super::{
        listed_pull_requests::{Answered, ListedPullRequests},
        overlay_panel::PanelState,
        panel_text::indented_wrapped_lines,
        pull_request_set::{branches, is_looking, take_summary},
        pull_requests::LIST_EVERY,
        render::{display_width, truncate_keep_end, truncate_one_line},
        Theme,
    },
    listed::{listed, none_text},
    prompt::Linker,
    rows::{fold_of, gather, rows, Key, Listing, Naming, Rank, Row},
    tree::{Member, Tree},
};

/// From this body width on, a row has its workstream too. Below it the title
/// needs the room, and the selected row is spelled out under the list. 120
/// columns leave 109, 80 leave 69.
const ROOMY: usize = 100;

/// The longest word of [`state`] and a space.
const STATE_COLUMNS: usize = 10;

/// What a key did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ListKey {
    Handled,
    /// Show this one, of that session.
    Open(PullRequestId, SessionId),
    /// Not the list's key.
    Unhandled,
}

#[derive(Debug)]
pub(super) struct List {
    tree: Tree,
    pull_requests: ListedPullRequests,
    /// Whether any answer came yet; for a session alone, one of its own.
    read: bool,
    /// Why the last read failed.
    unread: Option<String>,
    /// The row chosen; none while nobody chose one, for the first.
    selected: Option<Key>,
    /// What was folded away and is not now.
    open: HashSet<Key>,
    filter: String,
    /// [`Self::take_moved`].
    moved: bool,
    pub(super) panel: PanelState,
}

impl List {
    /// Of `tree`, with the pull requests of its own session so far: all there
    /// are to read when it is alone.
    pub(super) fn new(tree: Tree, own: SessionPullRequests) -> Self {
        let read = tree.members.len() == 1 && own.branch.is_some();
        let mut pull_requests = ListedPullRequests::new(LIST_EVERY);
        if let Some(top) = tree.members.first() {
            pull_requests.sets.insert(top.session.clone(), own);
        }
        Self {
            tree,
            pull_requests,
            read,
            unread: None,
            selected: None,
            open: HashSet::new(),
            filter: String::new(),
            moved: false,
            panel: PanelState::default(),
        }
    }

    /// Takes the sessions there are now. Returns whether any changed.
    pub(super) fn show_tree(&mut self, tree: Tree) -> bool {
        let changed = self.tree != tree;
        if changed {
            self.change(|list| list.tree = tree);
        }
        changed
    }

    /// The sessions to ask for at `now`.
    pub(super) fn due(&mut self, now: Instant) -> Vec<SessionId> {
        let sessions = self.tree.members.iter().map(|member| &member.session);
        self.pull_requests.due(sessions, now)
    }

    pub(super) fn ask_again(&mut self) {
        self.pull_requests.ask_again();
    }

    pub(super) fn answered(&mut self, answered: Answered) {
        self.unread.clone_from(&answered.why);
        self.read |= answered.why.is_none() || !answered.sets.is_empty();
        self.change(|list| {
            for set in answered.sets.values() {
                list.spread(set);
            }
            list.pull_requests.answered(answered);
        });
    }

    /// Takes the pull requests of `session` alone.
    pub(super) fn show_set(&mut self, session: &SessionId, set: SessionPullRequests) {
        self.change(|list| {
            list.spread(&set);
            list.pull_requests.sets.insert(session.clone(), set);
        });
    }

    /// Takes how each pull request of `set`, just read, stands for every
    /// session that has it.
    fn spread(&mut self, set: &SessionPullRequests) {
        for now in listed(set).iter().filter_map(|one| one.summary) {
            for held in self.pull_requests.sets.values_mut() {
                take_summary(held, now);
            }
        }
    }

    /// Makes `change`, the selection on its row still, or on the one in its
    /// place when it is gone.
    fn change(&mut self, change: impl FnOnce(&mut Self)) {
        let at = self.at(&self.rows());
        change(self);
        self.select_near(at);
        self.moved |= self.at(&self.rows()) != at;
    }

    /// Whether the selected row went elsewhere with no key pressed since the
    /// last call, so it may be out of sight.
    pub(super) fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    /// Shows every row again.
    pub(super) fn clear_filter(&mut self) {
        self.filter.clear();
        self.select_near(0);
    }

    /// Selects `id`, out of its fold; a filter folds nothing.
    pub(super) fn select(&mut self, id: &PullRequestId) {
        let listings = self.listings();
        let fold = listings
            .iter()
            .find(|listing| listing.id == *id)
            .and_then(|listing| fold_of(&self.tree, listing));
        self.open.extend(fold.filter(|_| self.filter.is_empty()));
        self.selected = Some(Key::PullRequest(id.clone()));
    }

    /// The pull requests of `session`, as last read.
    pub(super) fn set_of(&self, session: &SessionId) -> Option<&SessionPullRequests> {
        self.pull_requests.sets.get(session)
    }

    pub(super) fn is_read(&self) -> bool {
        self.read
    }

    /// Whether a list with no rows may get some yet: a session was not read,
    /// or a branch is still looked up for the first time.
    fn is_loading(&self) -> bool {
        let mut members = self.tree.members.iter();
        let unknown = |member: &Member| match self.set_of(&member.session) {
            // The daemon has not looked at its folder yet, or at a branch.
            Some(set) => set.branch.is_none() || is_looking(set),
            None => !self.pull_requests.is_missing(&member.session),
        };
        // Until a read, no row shows whatever is held.
        !self.read || members.any(unknown)
    }

    /// What to say in place of rows. `now` is in unix seconds.
    fn no_rows_text(&self, now: i64) -> String {
        if self.read && !self.filter.is_empty() {
            return "No matches".to_owned();
        }
        if self.is_loading() {
            return match &self.unread {
                Some(why) => format!("could not read pull requests: {why}"),
                None => "Loading".to_owned(),
            };
        }
        // One session says why it has none; of several, one that failed to
        // look does.
        let alone = self.tree.members.len() == 1;
        let sets = self.tree.members.iter();
        sets.filter_map(|member| self.set_of(&member.session))
            .find(|set| alone || branches(set).any(|branch| branch.trouble.is_some()))
            .map_or_else(|| "No pull requests".to_owned(), |set| none_text(set, now))
    }

    /// Nothing more is read, and `why`. Returns whether that is news.
    pub(super) fn stopped(&mut self, why: &str) -> bool {
        let news = self.unread.as_deref() != Some(why);
        self.unread = Some(why.to_owned());
        news
    }

    /// The list's own session.
    pub(super) fn top(&self) -> Option<&SessionId> {
        Some(&self.tree.members.first()?.session)
    }

    /// The sessions that link `id`, `first` before the others.
    pub(super) fn linkers(&self, id: &PullRequestId, first: &SessionId) -> Vec<Linker> {
        let mut linkers: Vec<_> = self
            .tree
            .members
            .iter()
            .filter_map(|member| {
                let link = self.set_of(&member.session)?.link(id)?;
                Some(Linker {
                    session: Some(member.session.clone()),
                    title: self.session_title(member).to_owned(),
                    url: link.url.clone(),
                    watched: link.watched,
                })
            })
            .collect();
        linkers.sort_by_key(|linker| linker.session.as_ref() != Some(first));
        linkers
    }

    fn session_title<'a>(&self, member: &'a Member) -> &'a str {
        if member.depth == 0 {
            "this session"
        } else {
            &member.title
        }
    }

    /// Every pull request, none before all were asked for once.
    fn listings(&self) -> Vec<Listing> {
        if self.read {
            gather(&self.tree, &self.pull_requests.sets)
        } else {
            Vec::new()
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut listings = self.listings();
        if self.filter.is_empty() {
            return rows(&self.tree, listings, &self.open);
        }
        // Over everything, whatever is folded away.
        listings.retain(|listing| self.matches(listing));
        listings.sort_by_key(|listing| listing.rank);
        listings.into_iter().map(Row::PullRequest).collect()
    }

    fn matches(&self, listing: &Listing) -> bool {
        let id = &listing.id;
        // As its row says.
        let draft = match listing.rank {
            Rank::FailingDraft => "draft",
            _ => "",
        };
        let text = format!(
            "{} {draft} {} {}/{} #{} {} {}",
            state(listing.rank).0,
            listing.title,
            id.owner,
            id.name,
            id.number,
            self.tree.members[listing.owner].title,
            self.stream_title(listing),
        )
        .to_lowercase();
        let filter = self.filter.to_lowercase();
        filter.split_whitespace().all(|word| text.contains(word))
    }

    /// The workstream `listing` is of; none for the list's own session.
    fn stream_title(&self, listing: &Listing) -> &str {
        let members = &self.tree.members;
        members[listing.owner]
            .stream
            .map_or("", |stream| &members[stream].title)
    }

    fn at(&self, rows: &[Row]) -> usize {
        rows.iter()
            .position(|row| Some(row.key()) == self.selected)
            .unwrap_or(0)
    }

    fn select_near(&mut self, at: usize) {
        let rows = self.rows();
        let held = rows.iter().any(|row| Some(row.key()) == self.selected);
        if self.selected.is_some() && !held {
            self.selected = rows.get(at).or(rows.last()).map(Row::key);
        }
    }

    fn filter_changed(&mut self) {
        // Spaces alone filter nothing.
        if self.filter.trim().is_empty() {
            self.filter.clear();
        }
        self.selected = None;
        self.panel = PanelState::default();
    }

    /// Pasted text is typed into the filter.
    pub(super) fn paste(&mut self, pasted: &str) {
        self.filter
            .extend(pasted.chars().filter(|char| !char.is_control()));
        self.filter_changed();
    }

    pub(super) fn key(&mut self, key: KeyEvent) -> ListKey {
        const PAGE: isize = 10;
        match (key.modifiers, key.code) {
            (_, KeyCode::Up) => self.step(-1),
            (_, KeyCode::Down) => self.step(1),
            (_, KeyCode::PageUp) => self.step(-PAGE),
            (_, KeyCode::PageDown) => self.step(PAGE),
            (_, KeyCode::Home) => self.step(isize::MIN / 2),
            (_, KeyCode::End) => self.step(isize::MAX / 2),
            (_, KeyCode::Enter) => return self.enter(),
            (_, KeyCode::Esc) if !self.filter.is_empty() => {
                self.clear_filter();
            }
            (_, KeyCode::Backspace) if !self.filter.is_empty() => {
                self.filter.pop();
                self.filter_changed();
            }
            (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(char)) => {
                self.filter.push(char);
                self.filter_changed();
            }
            _ => return ListKey::Unhandled,
        }
        ListKey::Handled
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        let last = rows.len().saturating_sub(1);
        let at = self.at(&rows).saturating_add_signed(by).min(last);
        self.selected = rows.get(at).map(Row::key);
    }

    fn enter(&mut self) -> ListKey {
        let rows = self.rows();
        let row = rows.get(self.at(&rows));
        self.selected = row.map(Row::key);
        match row {
            Some(Row::PullRequest(listing)) => ListKey::Open(
                listing.id.clone(),
                self.tree.members[listing.owner].session.clone(),
            ),
            Some(fold) => {
                let key = fold.key();
                if !self.open.remove(&key) {
                    self.open.insert(key);
                }
                ListKey::Handled
            }
            None => ListKey::Handled,
        }
    }

    pub(super) fn footer(&self) -> String {
        let rows = self.rows();
        let enter = match rows.get(self.at(&rows)) {
            Some(Row::PullRequest(_)) => "Enter open · ",
            Some(Row::Drafts { open, .. } | Row::Ended { open, .. }) if *open => "Enter fold · ",
            Some(_) => "Enter unfold · ",
            None => "",
        };
        let esc = if self.filter.is_empty() {
            "Type to search · Esc close"
        } else {
            "Esc clear search"
        };
        format!("{enter}{esc}")
    }

    pub(super) fn cursor_rows(&self, width: usize) -> Range<usize> {
        let (_, at) = self.lines(width);
        at..at + 1
    }

    pub(super) fn body_lines(&self, width: usize) -> Vec<Line<'static>> {
        self.lines(width).0
    }

    /// The list's lines, and which of them is the selected row's.
    fn lines(&self, width: usize) -> (Vec<Line<'static>>, usize) {
        let rows = self.rows();
        let at = self.at(&rows);
        let shown: Vec<&Listing> = rows
            .iter()
            .filter_map(|row| match row {
                Row::PullRequest(listing) => Some(listing),
                Row::Drafts { .. } | Row::Ended { .. } => None,
            })
            .collect();
        let naming = Naming::of(&self.listings());
        let number_columns = shown
            .iter()
            .map(|listing| display_width(&naming.name(&listing.id)))
            .max()
            .unwrap_or(0);
        let mut lines = Vec::new();
        let mut selected_line = 0;
        let mut ended = false;
        for (index, row) in rows.iter().enumerate() {
            if matches!(row, Row::Ended { .. }) && !ended {
                ended = true;
                if index > 0 {
                    lines.push(Line::default());
                }
            }
            if index == at {
                selected_line = lines.len();
            }
            lines.push(self.row_line(row, index == at, naming, number_columns, width));
        }
        if rows.is_empty() {
            let text = self.no_rows_text(chrono::Utc::now().timestamp());
            lines.extend(indented_wrapped_lines(&text, 1, width, Theme::dim()));
        }
        if let (true, Some(text)) = (self.filter.is_empty(), self.not_listed()) {
            lines.push(Line::default());
            lines.extend(indented_wrapped_lines(&text, 1, width, Theme::dim()));
        }
        (lines, selected_line)
    }

    fn row_line(
        &self,
        row: &Row,
        selected: bool,
        naming: Naming,
        number_columns: usize,
        width: usize,
    ) -> Line<'static> {
        let title_style = if selected {
            Theme::text_strong()
        } else {
            Theme::text()
        };
        let mut spans = vec![Span::styled(
            if selected { "→ " } else { "  " },
            Theme::accent(),
        )];
        let listing = match row {
            Row::PullRequest(listing) => listing,
            Row::Drafts { count, open } => {
                let text = format!("{} {}", fold_mark(*open), plural(*count, "draft"));
                spans.push(Span::styled(text, title_style));
                return Line::from(spans);
            }
            Row::Ended {
                stream,
                merged,
                closed,
                open,
                ..
            } => {
                let counts: Vec<String> = [(*merged, "merged"), (*closed, "closed")]
                    .into_iter()
                    .filter(|(count, _)| *count > 0)
                    .map(|(count, word)| format!("{count} {word}"))
                    .collect();
                let counts = counts.join(" · ");
                let mark = fold_mark(*open);
                let Some(stream) = stream else {
                    spans.push(Span::styled(format!("{mark} {counts}"), title_style));
                    return Line::from(spans);
                };
                let member = &self.tree.members[*stream];
                let name = if member.depth == 0 {
                    "This session"
                } else {
                    &member.title
                };
                let room = width.saturating_sub(6 + counts.len());
                let name = truncate_one_line(name, room);
                let gap = " ".repeat(room - display_width(&name) + 2);
                spans.push(Span::styled(format!("{mark} {name}{gap}"), title_style));
                spans.push(Span::styled(counts, Theme::dim()));
                return Line::from(spans);
            }
        };
        let (word, style) = state(listing.rank);
        let number = naming.name(&listing.id);
        spans.push(Span::styled(format!("{word:<STATE_COLUMNS$}"), style));
        spans.push(Span::styled(
            format!("{number:<number_columns$}  "),
            Theme::dim(),
        ));
        let room = width.saturating_sub(2 + STATE_COLUMNS + number_columns + 2);
        // Titles say the most: a workstream takes a third of the room.
        let has_stream = width >= ROOMY && self.tree.members.len() > 1;
        let stream_columns = if has_stream { room / 3 } else { 0 };
        let mut title_columns = room - stream_columns;
        if listing.rank == Rank::FailingDraft {
            spans.push(Span::styled("draft ", Theme::dim()));
            title_columns = title_columns.saturating_sub(6);
        }
        let title = truncate_one_line(&listing.title, title_columns);
        let gap = title_columns - display_width(&title);
        spans.push(Span::styled(title, title_style));
        if stream_columns > 2 {
            let stream = truncate_one_line(self.stream_title(listing), stream_columns - 2);
            spans.push(Span::raw(" ".repeat(gap + 2)));
            spans.push(Span::styled(stream, Theme::dim()));
        }
        Line::from(spans)
    }

    /// What was `said` of the last act; the filter being typed; and where
    /// rows are cut short, the selected one in full.
    pub(super) fn pinned_lines(
        &self,
        width: usize,
        said: Option<(String, Style)>,
    ) -> Vec<Line<'static>> {
        let mut lines: Vec<_> = said
            .into_iter()
            .flat_map(|(text, style)| indented_wrapped_lines(&text, 1, width, style))
            .collect();
        let rows = self.rows();
        if let (true, Some(Row::PullRequest(listing))) = (width < ROOMY, rows.get(self.at(&rows))) {
            let stream = self.stream_title(listing);
            lines.push(Line::from(Span::styled(
                format!(
                    " {}",
                    truncate_one_line(&listing.title, width.saturating_sub(1))
                ),
                Theme::text(),
            )));
            if !stream.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!(" {}", truncate_one_line(stream, width.saturating_sub(1))),
                    Theme::dim(),
                )));
            }
        }
        if !self.filter.is_empty() {
            let label = " Search  > ";
            // The caret takes a column past the last character.
            let room = width.saturating_sub(display_width(label) + 1);
            lines.push(Line::from(vec![
                Span::styled(label, Theme::dim()),
                Span::styled(truncate_keep_end(&self.filter, room), Theme::text()),
                Span::styled("▏", Theme::accent()),
            ]));
        }
        if !lines.is_empty() {
            let rule = "─".repeat(width + 1);
            lines.insert(0, Line::from(Span::styled(rule, Theme::dim())));
        }
        lines
    }

    /// How many repositories of the sessions' folders the daemon leaves out.
    fn repos_left_out(&self) -> u32 {
        let mut folders: HashMap<&Path, u32> = HashMap::new();
        for member in &self.tree.members {
            if let Some(set) = self.set_of(&member.session) {
                let left_out = folders.entry(&member.folder).or_default();
                *left_out = set.repos_left_out.max(*left_out);
            }
        }
        folders.values().sum()
    }

    /// What of the tree has no row, so nobody takes the list for all of it.
    fn not_listed(&self) -> Option<String> {
        let tree = &self.tree;
        // Deleted, or the daemon could not look them up just then.
        let missing = tree
            .members
            .iter()
            .skip(1)
            .filter(|member| self.pull_requests.is_missing(&member.session))
            .count();
        let mut parts = Vec::new();
        if missing > 0 {
            parts.push(plural(missing, "missing session"));
        }
        match self.repos_left_out() {
            0 => {}
            1 => parts.push("1 more repository".to_owned()),
            more => parts.push(format!("{more} more repositories")),
        }
        parts.extend(tree.leads.iter().map(|title| format!("the lead “{title}”")));
        let last = parts.pop()?;
        Some(if parts.is_empty() {
            format!("Not listed: {last}")
        } else {
            format!("Not listed: {} and {last}", parts.join(", "))
        })
    }
}

fn fold_mark(open: bool) -> &'static str {
    if open {
        "▾"
    } else {
        "▸"
    }
}

/// How a row says how its pull request stands.
fn state(rank: Rank) -> (&'static str, Style) {
    match rank {
        Rank::Failing | Rank::FailingDraft => ("failing", Theme::error()),
        Rank::Conflicts => ("conflicts", Theme::error()),
        Rank::Ready => ("ready", Theme::success()),
        Rank::Passed => ("passed", Theme::success()),
        Rank::Open => ("open", Theme::success()),
        Rank::Running => ("running", Theme::warning()),
        Rank::Draft => ("draft", Theme::dim()),
        Rank::Unread => ("unread", Theme::warning()),
        Rank::Loading => ("loading", Theme::dim()),
        Rank::Merged => ("merged", Theme::accent()),
        Rank::Closed => ("closed", Theme::text()),
    }
}

#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;
