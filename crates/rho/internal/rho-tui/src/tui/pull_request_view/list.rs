//! The list `/pr` opens on for a session that started others or has many pull
//! requests: every one of its tree on a row of its own, most pressing first.
//! Typing filters it; `Enter` opens one, or what a row folds away.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Instant,
};

use ratatui::{
    style::Style,
    text::{Line, Span},
    Frame,
};
use rho_protocol::{PullRequestId, SessionId, SessionPullRequests};

use rho_tui_parts::{Item, Pane, Scroll};

use rho_sessions::presentation::label::plural;

use super::{
    super::{
        listed_pull_requests::{Answered, ListedPullRequests},
        panel_text::indented_wrapped_lines,
        panels::{Click, Paint},
        pull_request_set::{branches, is_looking, take_summary},
        pull_requests::LIST_EVERY,
        render::{display_width, title_rows, truncate_keep_end, truncate_one_line},
        Theme,
    },
    keys::Do,
    listed::{listed, none_text},
    prompt::Linker,
    rows::{fold_of, gather, rows, Key, Listing, Naming, Rank, Row},
    tree::{Member, Tree},
    PullRequestView,
};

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
    pub(super) scroll: Scroll,
    /// How many rows the last frame showed.
    page: usize,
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
            scroll: Scroll::default(),
            page: 1,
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
        // In sight again where it moved, so `Enter` opens what one sees. One
        // who scrolled away stays there otherwise.
        if self.at(&self.rows()) != at {
            self.scroll.follow();
        }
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
        self.scroll.follow();
    }

    /// Selects the row a click is on, unless it is gone.
    pub(super) fn select_row(&mut self, key: Key) -> bool {
        let is_there = self.rows().iter().any(|row| row.key() == key);
        if is_there {
            self.selected = Some(key);
        }
        is_there
    }

    pub(super) fn is_filtered(&self) -> bool {
        !self.filter.is_empty()
    }

    /// Whether the selected row folds others away; none without rows.
    pub(super) fn on_fold(&self) -> Option<bool> {
        let rows = self.rows();
        let row = rows.get(self.at(&rows))?;
        Some(!matches!(row, Row::PullRequest(_)))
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
        self.scroll = Scroll::default();
    }

    /// Filters by `text` too.
    pub(super) fn type_text(&mut self, text: &str) {
        self.filter
            .extend(text.chars().filter(|char| !char.is_control()));
        self.filter_changed();
    }

    pub(super) fn untype(&mut self) {
        if self.filter.pop().is_some() {
            self.filter_changed();
        }
    }

    pub(super) fn page(&mut self, pages: isize) {
        self.step(pages * self.page.max(1) as isize);
    }

    pub(super) fn step(&mut self, by: isize) {
        let rows = self.rows();
        let last = rows.len().saturating_sub(1);
        let at = self.at(&rows).saturating_add_signed(by).min(last);
        self.selected = rows.get(at).map(Row::key);
        self.scroll.follow();
    }

    /// Folds or unfolds what the selected row does, or else says which one to
    /// open, of which session.
    pub(super) fn enter(&mut self) -> Option<(PullRequestId, SessionId)> {
        let rows = self.rows();
        let row = rows.get(self.at(&rows));
        self.selected = row.map(Row::key);
        match row? {
            Row::PullRequest(listing) => {
                let owner = &self.tree.members[listing.owner];
                Some((listing.id.clone(), owner.session.clone()))
            }
            fold => {
                let key = fold.key();
                if !self.open.remove(&key) {
                    self.open.insert(key);
                }
                None
            }
        }
    }

    /// The filter as typed, its end where not all fits, and its caret.
    fn filter_line(&self, width: usize) -> (Line<'static>, Option<usize>) {
        if self.filter.is_empty() {
            return (Line::styled(" / Filter", Theme::dim()), None);
        }
        let shown = truncate_keep_end(&self.filter, width.saturating_sub(4));
        let caret = 3 + display_width(&shown);
        let spans = vec![
            Span::styled(" / ", Theme::dim()),
            Span::styled(shown, Theme::text_strong()),
        ];
        (Line::from(spans), Some(caret))
    }

    pub(super) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        pane: &mut Pane,
        paint: Paint<'_, PullRequestView>,
    ) {
        let width = usize::from(pane.body.width);
        let (filter, caret) = self.filter_line(width);
        let caret = caret.filter(|_| paint.focused);
        pane.field::<Click<PullRequestView>>(frame, filter, caret, /*target*/ None);
        if let (true, Some(text)) = (self.filter.is_empty(), self.not_listed()) {
            let mut lines = vec![Line::default()];
            lines.extend(indented_wrapped_lines(&text, 1, width, Theme::dim()));
            pane.footer(frame, lines);
        }
        let rows = self.rows();
        if rows.is_empty() {
            let text = self.no_rows_text(chrono::Utc::now().timestamp());
            let lines = indented_wrapped_lines(&text, 1, width, Theme::dim());
            return pane.lines(frame, &lines);
        }
        let naming = Naming::of(&self.listings());
        let items: Vec<_> = rows
            .iter()
            .map(|row| self.row_lines(row, naming, width))
            .collect();
        let mut list = rho_tui_parts::List::default();
        for (at, lines) in items.iter().enumerate() {
            let ended = |row: &Row| matches!(row, Row::Ended { .. });
            let first_ended = ended(&rows[at]) && !rows[..at].iter().any(ended);
            let gap = usize::from(first_ended && at > 0);
            list.measure(gap, lines.len());
        }
        let selected = self.at(&rows);
        let viewport = list.viewport(
            pane.body,
            &mut self.scroll,
            Some(selected),
            /*extra*/ 0,
        );
        pane.bar(frame, pane.body, &mut self.scroll);
        self.page = viewport.items.len();
        for (at, lines) in items.into_iter().enumerate() {
            if !viewport.items.contains(&at) {
                continue;
            }
            let item = Item {
                heading: None,
                lines,
                selected: (paint.focused && at == selected).then(Theme::list_selection),
                hover: paint.pointer.map(|at| (at, Theme::list_hover())),
            };
            let action = match rows[at] {
                Row::PullRequest(_) => Do::Open,
                Row::Drafts { .. } | Row::Ended { .. } => Do::Fold,
            };
            let row = Some(rows[at].key());
            let target = Some((&mut *paint.clicks, Click { row, action }));
            viewport.item(frame, list.start(at), item, target);
        }
    }

    /// A pull request's title over how it stands, or what a row folds away.
    fn row_lines(&self, row: &Row, naming: Naming, width: usize) -> Vec<Line<'static>> {
        let listing = match row {
            Row::PullRequest(listing) => listing,
            Row::Drafts { count, open } => {
                let text = format!(" {} {}", fold_mark(*open), plural(*count, "draft"));
                return vec![Line::styled(text, Theme::text())];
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
                    let text = format!(" {mark} {counts}");
                    return vec![Line::styled(text, Theme::text())];
                };
                let member = &self.tree.members[*stream];
                let name = if member.depth == 0 {
                    "This session"
                } else {
                    &member.title
                };
                let room = width.saturating_sub(6 + display_width(&counts));
                let name = truncate_one_line(name, room);
                let gap = " ".repeat(room - display_width(&name) + 2);
                return vec![Line::from(vec![
                    Span::styled(format!(" {mark} {name}{gap}"), Theme::text()),
                    Span::styled(counts, Theme::dim()),
                ])];
            }
        };
        let (word, style) = state(listing.rank);
        let number = naming.name(&listing.id);
        let title = match listing.title.as_str() {
            "" => &number,
            title => title,
        };
        let title = title_rows(title, width.saturating_sub(2));
        let mut about = vec![
            Span::styled(format!(" {number} · "), Theme::dim()),
            Span::styled(word, style),
        ];
        if listing.rank == Rank::FailingDraft {
            about.push(Span::styled(" draft", Theme::dim()));
        }
        let stream = self.stream_title(listing);
        let used: usize = about.iter().map(Span::width).sum();
        let room = width.saturating_sub(used + 4);
        if !stream.is_empty() && room > 0 {
            let stream = truncate_one_line(stream, room);
            about.push(Span::styled(format!(" · {stream}"), Theme::dim()));
        }
        let title = title.iter();
        title
            .map(|row| Line::styled(format!(" {row}"), Theme::text()))
            .chain([Line::from(about)])
            .collect()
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
