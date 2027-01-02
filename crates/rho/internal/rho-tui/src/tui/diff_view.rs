//! `/diff`: the changed files of the worktree, and under them the patch of
//! the selected one, which Enter gives the whole panel.
//!
//! Git runs on a blocking task, one read at a time: the list of files first,
//! then the patch of whatever is selected by then, so held arrow keys read
//! only where they stop. What the session's tools change is read again.

use std::{borrow::Cow, collections::HashSet, path::PathBuf, sync::LazyLock};

use crossterm::event::KeyCode;
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    style::Style,
    text::{Line, Span},
    Frame,
};
use rho_protocol::display::DiffRow;
use rho_tui_parts::{List, Pane, RowFill, Scroll};
use tokio::task::JoinError;

use super::{
    background_tasks::{TaskId, UiOutput},
    diff_pane::{patch_lines, patch_rows},
    display_width,
    local_diff::{self, ChangedFile, DiffSection, FileChange, WorktreeStatus},
    panel_text::indented_wrapped_lines,
    panels::{docked, Click, Kind, Offered, Paint, Panel, Row, Section, Then, View},
    render::truncate_keep_end,
    window::Side,
    App, Theme,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Do {
    Step(isize),
    First,
    Last,
    Open,
    /// The patch below the files.
    PageBelow(isize),
    Page(isize),
    Scroll(isize),
    Back,
}

static SECTIONS: LazyLock<Vec<Section<Do>>> = LazyLock::new(|| {
    use Do::*;
    use KeyCode::*;
    vec![
        Section::new(
            "Files",
            [
                Row::new(
                    [
                        (Up, Step(-1)),
                        (Down, Step(1)),
                        (Char('j'), Step(1)),
                        (Char('k'), Step(-1)),
                    ],
                    "Select",
                ),
                Row::new([(Home, First), (End, Last)], "First or last"),
                Row::new(
                    [(PageUp, PageBelow(-1)), (PageDown, PageBelow(1))],
                    "Scroll patch",
                ),
                Row::new([(Enter, Open)], "Open patch").in_footer(5),
            ],
        ),
        Section::new(
            "Patch",
            [
                Row::new(
                    [
                        (Up, Scroll(-1)),
                        (Down, Scroll(1)),
                        (Char('j'), Scroll(1)),
                        (Char('k'), Scroll(-1)),
                    ],
                    "Scroll",
                ),
                Row::new(
                    [(Home, Scroll(isize::MIN)), (End, Scroll(isize::MAX))],
                    "Top or bottom",
                ),
                Row::new([(PageUp, Page(-1)), (PageDown, Page(1))], "Scroll a page"),
                Row::new([(Esc, Back)], "Back to files").in_footer(5),
            ],
        ),
    ]
});

const NAME: &str = "Diff";

pub(super) const KIND: Kind = Kind {
    name: Cow::Borrowed(NAME),
    side: Side::Right,
    open: |app| {
        // A read for the panel before this one may be of another folder.
        app.tasks.abort(|id| *id == TaskId::Diff);
        docked(DiffView::new(app.info.runtime.cwd.clone()))
    },
};

pub(super) struct DiffView {
    cwd: PathBuf,
    /// `None` until git has answered once.
    changes: Option<Result<WorktreeStatus, String>>,
    /// The files have to be read, for the first time or again.
    stale: bool,
    selected: usize,
    /// The selected file's. The last one stays while it is read again.
    patch: Option<Patch>,
    patch_stale: bool,
    /// The patch has the whole panel.
    alone: bool,
    files: Scroll,
    /// Where the last frame drew the files.
    files_area: Rect,
    patch_scroll: Scroll,
}

struct Patch {
    rows: Result<Vec<DiffRow>, String>,
    lines: Vec<Line<'static>>,
    /// The width and the theme of `lines`.
    drawn: Option<(usize, String)>,
}

/// What one task reads.
enum Read {
    Files(PathBuf),
    Patch(PathBuf, ChangedFile),
}

pub(super) enum DiffRead {
    Files(anyhow::Result<WorktreeStatus>),
    Patch(ChangedFile, anyhow::Result<Vec<DiffRow>>),
}

impl Read {
    fn run(self) -> DiffRead {
        match self {
            Self::Files(cwd) => DiffRead::Files(local_diff::collect_status(&cwd)),
            Self::Patch(root, file) => {
                let patch = local_diff::file_patch(&root, &file);
                DiffRead::Patch(file, patch.map(|patch| patch_rows(&patch)))
            }
        }
    }
}

impl DiffView {
    fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            changes: None,
            stale: true,
            selected: 0,
            patch: None,
            patch_stale: false,
            alone: false,
            files: Scroll::default(),
            files_area: Rect::default(),
            patch_scroll: Scroll::default(),
        }
    }

    fn files(&self) -> &[ChangedFile] {
        match &self.changes {
            Some(Ok(status)) => &status.files,
            _ => &[],
        }
    }

    fn selected_file(&self) -> Option<&ChangedFile> {
        self.files().get(self.selected)
    }

    fn select_index(&mut self, index: usize) {
        let index = index.min(self.files().len().saturating_sub(1));
        self.files.follow();
        if index != self.selected {
            self.selected = index;
            self.forget_patch();
        }
    }

    fn forget_patch(&mut self) {
        self.patch = None;
        self.patch_stale = true;
        self.patch_scroll = Scroll::default();
        self.alone = false;
    }

    fn next_read(&mut self) -> Option<Read> {
        if std::mem::take(&mut self.stale) {
            return Some(Read::Files(self.cwd.clone()));
        }
        let Some(Ok(status)) = &self.changes else {
            return None;
        };
        let file = status.files.get(self.selected)?;
        std::mem::take(&mut self.patch_stale)
            .then(|| Read::Patch(status.repo_root.clone(), file.clone()))
    }

    fn take(&mut self, read: DiffRead) {
        match read {
            DiffRead::Files(changes) => {
                let before = self.selected_file().map(ChangedFile::id);
                let files = changes.as_ref().map_or(&[][..], |status| &status.files);
                // Staging moves a file to another section.
                let kept = before.and_then(|id| {
                    let same = files.iter().position(|file| file.id() == id);
                    same.or_else(|| files.iter().position(|file| file.path == id.1))
                });
                let selected = kept.unwrap_or(self.selected.min(files.len().saturating_sub(1)));
                self.changes = Some(changes.map_err(|error| error.to_string()));
                self.selected = selected;
                match kept {
                    Some(_) => self.patch_stale = true,
                    None => self.forget_patch(),
                }
            }
            DiffRead::Patch(file, rows) => {
                if self
                    .selected_file()
                    .is_some_and(|now| now.id() == file.id())
                {
                    self.patch = Some(Patch {
                        rows: rows.map_err(|error| error.to_string()),
                        lines: Vec::new(),
                        drawn: None,
                    });
                }
            }
        }
    }

    fn draw_files(&mut self, frame: &mut Frame<'_>, area: Rect, paint: Paint<'_, Self>) {
        let Some(Ok(WorktreeStatus { files, .. })) = &self.changes else {
            return;
        };
        let (list, _) = measured(files);
        let viewport = list.viewport(area, &mut self.files, Some(self.selected), /*extra*/ 0);
        let width = usize::from(area.width);
        let count_width = |count: fn((u64, u64)) -> u64| {
            let counts = files.iter().filter_map(|file| file.stats).map(count);
            counts.max().map_or(0, |most| most.to_string().len() + 1)
        };
        let widths = (count_width(|stats| stats.0), count_width(|stats| stats.1));
        for at in viewport.items.clone() {
            let start = list.start(at);
            if starts_section(files, at) {
                let label = match files[at].section {
                    DiffSection::Staged => " Staged",
                    DiffSection::Unstaged => " Unstaged",
                    DiffSection::Untracked => " Untracked",
                };
                viewport.paint::<Click<Self>>(
                    frame,
                    start - 1,
                    vec![Line::styled(label, Theme::dim())],
                    RowFill::default(),
                    /*target*/ None,
                );
            }
            let hovered = paint
                .pointer
                .is_some_and(|point| viewport.contains(start, /*count*/ 1, point));
            let fill = match at == self.selected {
                true if paint.focused => Theme::list_selection(),
                // Without the keyboard too, as its patch is the one below.
                true => Theme::list_hover(),
                false if hovered => Theme::list_hover(),
                false => RowFill::default(),
            };
            let click = Click {
                row: Some(at),
                action: Do::Open,
            };
            let line = file_line(&files[at], widths, width);
            let target = Some((&mut *paint.clicks, click));
            viewport.paint(frame, start, vec![line], fill, target);
        }
    }

    fn draw_patch(&mut self, frame: &mut Frame<'_>, pane: &Pane) {
        let width = usize::from(pane.body.width);
        let Some(Ok(status)) = &self.changes else {
            return;
        };
        let (Some(file), Some(patch)) = (status.files.get(self.selected), &mut self.patch) else {
            return pane.empty(frame, Line::styled(" Loading…", Theme::dim()));
        };
        let drawn = Some((width, Theme::active_id()));
        if patch.drawn != drawn {
            patch.lines = match &patch.rows {
                Ok(rows) if rows.is_empty() => {
                    vec![Line::styled(" No text changes", Theme::dim())]
                }
                Ok(rows) => patch_lines(&file.path, rows, width),
                Err(error) => {
                    let text = format!("could not read patch: {error}");
                    indented_wrapped_lines(&text, /*indent*/ 1, width, Theme::error())
                }
            };
            patch.drawn = drawn;
        }
        let height = usize::from(pane.body.height);
        let visible = self
            .patch_scroll
            .visible(patch.lines.len(), height, /*reveal*/ None);
        pane.lines(frame, &patch.lines[visible]);
    }
}

impl View for DiffView {
    fn scroll(&mut self, at: Position) -> &mut Scroll {
        if !self.alone && self.files_area.contains(at) {
            &mut self.files
        } else {
            &mut self.patch_scroll
        }
    }

    /// Keeps the patch apart from the footer.
    fn pinned(&self, _width: usize) -> Vec<Line<'static>> {
        vec![Line::default()]
    }
}

impl Panel for DiffView {
    type Action = Do;
    type Row = usize;

    fn sections(&self) -> &[Section<Do>] {
        &SECTIONS
    }

    fn offers(&self, action: Do) -> bool {
        match action {
            Do::Step(_) | Do::First | Do::Last | Do::PageBelow(_) => !self.alone,
            Do::Open => !self.alone && self.selected_file().is_some(),
            Do::Page(_) | Do::Scroll(_) | Do::Back => self.alone,
        }
    }

    fn act(&mut self, action: Offered<Do>) -> Then {
        match action.action() {
            Do::Step(by) => self.select_index(self.selected.saturating_add_signed(by)),
            Do::First => self.select_index(0),
            Do::Last => self.select_index(usize::MAX),
            Do::Open => self.alone = true,
            Do::PageBelow(pages) | Do::Page(pages) => self.patch_scroll.page(pages),
            Do::Scroll(by) => self.patch_scroll.by(by),
            Do::Back => self.alone = false,
        }
        None
    }

    /// The first click on a file shows its patch below, the next opens it.
    fn select(&mut self, row: usize) -> bool {
        let again = row == self.selected;
        self.select_index(row);
        again
    }

    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, paint: Paint<'_, Self>) {
        let width = usize::from(pane.body.width);
        let files = match &self.changes {
            None => return pane.empty(frame, Line::styled(" Loading…", Theme::dim())),
            Some(Err(error)) => {
                let text = format!("could not read changes: {error}");
                let lines = indented_wrapped_lines(&text, /*indent*/ 1, width, Theme::error());
                return pane.lines(frame, &lines);
            }
            Some(Ok(status)) => &status.files,
        };
        let Some(file) = files.get(self.selected) else {
            return pane.empty(frame, Line::styled(" No changes", Theme::dim()));
        };
        if self.alone {
            let path = truncate_keep_end(&file.path, width.saturating_sub(2));
            let back = Click {
                row: None,
                action: Do::Back,
            };
            let target = Some((paint.clicks, back, Theme::list_hover()));
            let heading = Line::styled(format!(" {path}"), Theme::text_strong());
            pane.row(frame, /*index*/ 0, heading, target);
            let [_, patch] =
                Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(pane.body);
            pane.body = patch;
            return self.draw_patch(frame, pane);
        }
        let (_, rows) = measured(files);
        // Two fifths leave the patch the larger part.
        let most = (pane.body.height * 2 / 5).max(3);
        let [_, list, rule, patch] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(most.min(u16::try_from(rows).unwrap_or(u16::MAX))),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .areas(pane.body);
        pane.lines(frame, &[totals_line(files)]);
        self.files_area = list;
        self.draw_files(frame, list, paint);
        pane.body = rule;
        let rule = Line::styled("─".repeat(width), Theme::dim());
        pane.lines(frame, &[Line::default(), rule]);
        pane.body = patch;
        self.draw_patch(frame, pane);
    }
}

fn starts_section(files: &[ChangedFile], at: usize) -> bool {
    at == 0 || files[at - 1].section != files[at].section
}

/// The files with a heading over each section and a gap between two, and how
/// many rows that takes.
fn measured(files: &[ChangedFile]) -> (List, usize) {
    let mut list = List::default();
    let mut rows = 0;
    for at in 0..files.len() {
        let above = match starts_section(files, at) {
            true if at == 0 => 1,
            true => 2,
            false => 0,
        };
        list.measure(above, /*rows*/ 1);
        rows += above + 1;
    }
    (list, rows)
}

/// `3 files +64 -97`. Git doesn't count the lines of untracked files.
fn totals_line(files: &[ChangedFile]) -> Line<'static> {
    let paths: HashSet<_> = files.iter().map(|file| &file.path).collect();
    let count = match paths.len() {
        1 => " 1 file".to_owned(),
        count => format!(" {count} files"),
    };
    let mut spans = vec![Span::styled(count, Theme::text())];
    let counted = files.iter().filter_map(|file| file.stats);
    let total = counted.reduce(|sum, file| (sum.0 + file.0, sum.1 + file.1));
    if let Some((added, removed)) = total {
        spans.push(Span::styled(format!("  +{added}"), Theme::tool_stat_add()));
        spans.push(Span::styled(format!(" -{removed}"), Theme::tool_stat_del()));
    }
    Line::from(spans)
}

/// The path, git's letter for what is more than a modification, and the
/// counts in columns of `widths`.
fn file_line(file: &ChangedFile, widths: (usize, usize), width: usize) -> Line<'static> {
    let mark: Option<(&str, Style)> = match file.change {
        // Its heading says it.
        FileChange::Modified | FileChange::Untracked => None,
        FileChange::Added => Some(("A", Theme::tool_stat_add())),
        FileChange::Deleted => Some(("D", Theme::tool_stat_del())),
        FileChange::Renamed => Some(("R", Theme::dim())),
        FileChange::Copied => Some(("C", Theme::dim())),
        FileChange::TypeChanged => Some(("T", Theme::dim())),
        FileChange::Unmerged => Some(("U", Theme::warning())),
    };
    let mut end = Vec::new();
    end.extend(mark.map(|(mark, style)| Span::styled(format!(" {mark}"), style)));
    if let Some((added, removed)) = file.stats {
        let (added_width, removed_width) = widths;
        let added = format!("  {:>added_width$}", format!("+{added}"));
        let removed = format!("  {:>removed_width$}", format!("-{removed}"));
        end.push(Span::styled(added, Theme::tool_stat_add()));
        end.push(Span::styled(removed, Theme::tool_stat_del()));
    }
    let end_width: usize = end.iter().map(Span::width).sum();
    let room = width.saturating_sub(end_width + 2);
    let path = truncate_keep_end(&file.path, room);
    let gap = " ".repeat(room.saturating_sub(display_width(&path)));
    let mut spans = vec![Span::styled(format!(" {path}{gap}"), Theme::text())];
    spans.extend(end);
    Line::from(spans)
}

impl App {
    pub(super) fn execute_diff_command(&mut self) -> anyhow::Result<()> {
        self.toggle_panel(NAME);
        Ok(())
    }

    /// The worktree may have changed: an open Diff panel reads it again.
    pub(super) fn mark_diff_stale(&mut self) {
        if let Some(view) = self.window.docked_mut::<DiffView>() {
            view.stale = true;
        }
    }

    /// Starts the next read an open Diff panel needs, one at a time.
    pub(super) fn read_diff(&mut self) {
        let Some(view) = self.window.docked_mut::<DiffView>() else {
            return;
        };
        let cwd = &self.info.runtime.cwd;
        if view.cwd != *cwd {
            *view = DiffView::new(cwd.clone());
            self.tasks.abort(|id| *id == TaskId::Diff);
        }
        if self.tasks.contains(|id| *id == TaskId::Diff) {
            return;
        }
        if let Some(read) = view.next_read() {
            self.tasks.spawn_blocking(
                TaskId::Diff,
                move || read.run(),
                |read| UiOutput::Diff(read).into(),
            );
        }
    }

    pub(super) fn apply_diff(&mut self, read: Result<DiffRead, JoinError>) -> bool {
        let Some(view) = self.window.docked_mut::<DiffView>() else {
            return false;
        };
        view.take(read.unwrap_or_else(|error| DiffRead::Files(Err(error.into()))));
        true
    }
}

#[cfg(test)]
#[path = "diff_view_tests.rs"]
mod tests;
