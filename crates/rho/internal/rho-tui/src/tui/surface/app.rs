//! The surfaces in the running TUI: showing what `ui` calls carry, moving
//! each surface from its live card to the transcript, and the keyboard.

use std::{collections::HashMap, sync::Arc, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_a2ui::{Action, Effect, Pointer, RendererMessage};
use rho_sdk::ToolCallId;
use serde_json::Value;

use super::{
    focus::{is_focus_chord, EditKey, NavKey},
    pictures,
    store::SurfaceStore,
    tree::{Button, Control, FieldKind, Focusable, SurfaceTree, Target, MAX_NODES},
    unsent::TooLarge,
    waiting::Destination,
    Editing, Keyboard, SurfaceEntry, SurfaceFocus, SurfaceView, Surfaces,
};
use crate::tui::{line_editor::LineEditor, tool_call_batch::LiveToolKey, App, Entry};
use rho_sessions::drafts::DraftOwner;

/// What a press on a control says while its answer is with the session.
const ANSWER_SENT: &str = "answer already sent";

impl App {
    pub(in crate::tui) fn prepend_surfaces(
        &mut self,
        views: &mut Vec<crate::tui::daemon_events::DaemonView>,
    ) {
        use crate::tui::daemon_events::DaemonView;
        let mut applied = self
            .surfaces
            .store
            .prepend(views.iter().filter_map(|view| match view {
                DaemonView::Surface {
                    call,
                    surface,
                    messages,
                    ..
                } => Some((call, surface.as_str(), messages.as_slice())),
                _ => None,
            }));
        views.retain(|view| match view {
            DaemonView::Surface { call, .. } => applied.remove(call),
            _ => true,
        });
    }

    /// Shows the surface a `ui` call carries. Every update of the call
    /// repeats it; only the first is applied.
    pub(in crate::tui) fn show_surface(
        &mut self,
        call: ToolCallId,
        surface: String,
        messages: &[Value],
        replayed: bool,
    ) {
        let first = self.surfaces.store.drawn_under(&surface).is_none();
        if !self.surfaces.store.apply(&call, &surface, messages) {
            return;
        }
        self.surfaces.session = self.info.session.daemon.id().map(str::to_owned);
        let live = self.is_live_call(&call);
        self.surfaces.update_destinations(&surface, live);
        let entry = SurfaceEntry {
            call,
            surface,
            view: None,
        };
        if live {
            // A call that shows its surface while still open waits for the
            // user to act on it, so the keyboard goes there unless the user
            // is busy in the composer. A replay shows every call open
            // first, whether or not it waited.
            let composer_free = self.message_focused() && !self.input_ui.has_pending_draft();
            if first && !replayed && composer_free && self.surfaces.focus.is_free(Instant::now()) {
                self.surfaces.focus = SurfaceFocus::Navigating {
                    surface: entry.surface.clone(),
                    index: 0,
                };
            }
            self.surfaces.live.push(entry);
        } else {
            self.insert_entry(&Entry::Surface(entry));
        }
        self.sync_surfaces();
    }

    /// Moves the surface of each call that left the live tool batch to
    /// the transcript, where the call's card just went.
    pub(in crate::tui) fn settle_surfaces(&mut self) {
        let (live, settled) = std::mem::take(&mut self.surfaces.live)
            .into_iter()
            .partition(|entry| self.is_live_call(&entry.call));
        self.surfaces.live = live;
        let settled: Vec<SurfaceEntry> = settled;
        for entry in settled {
            self.insert_entry(&Entry::Surface(entry));
        }
        self.surfaces.retain_live_calls();
    }

    /// Start the processor over, keeping expansion choices only within
    /// the same followed session. What was entered and not sent waits for
    /// the replay's end in either case.
    pub(in crate::tui) fn clear_surfaces(&mut self) {
        if self.surfaces.session.is_some()
            && self.surfaces.session.as_deref() == self.info.session.daemon.id()
        {
            self.surfaces.store.begin_replay();
            self.surfaces.live.clear();
            self.surfaces.destinations.clear();
            self.surfaces.latest = None;
            self.surfaces.focus = SurfaceFocus::Idle;
        } else {
            let session = self.info.session.daemon.id().map(str::to_owned);
            // One not opened yet has nothing to replay.
            let store = session.as_deref().map(|id| {
                let owner = DraftOwner::session(id);
                SurfaceStore::with_unsent(self.drafts.entered(owner))
            });
            self.surfaces = Surfaces {
                session,
                store: store.unwrap_or_default(),
                ..Surfaces::default()
            };
        }
    }

    /// Drops what `deleted`, which was followed, has entered on its surfaces.
    pub(in crate::tui) fn forget_surface_input(&mut self, deleted: DraftOwner) {
        let changes = self.surfaces.store.forget_unsent();
        self.drafts.enter(deleted, changes);
    }

    /// Saves what changed of what the user entered on the followed session's
    /// surfaces since the last frame.
    pub(in crate::tui) fn keep_surface_input(&mut self) {
        if let Some(TooLarge) = self.surfaces.store.take_too_large() {
            self.insert_entry(&Entry::Notice(format!(
                "what you enter on this surface is lost when you leave: it has more than {MAX_NODES} components"
            )));
        }
        let changes = self.surfaces.store.take_input_changes();
        let Some(session) = self
            .surfaces
            .session
            .as_deref()
            .filter(|_| !changes.is_empty())
        else {
            return;
        };
        // Else it was deleted, and what was entered with it.
        if self.info.session.daemon.keeps_file() {
            self.drafts.enter(DraftOwner::session(session), changes);
        }
    }

    pub(in crate::tui) fn finish_surface_replay(&mut self) {
        if self.surfaces.store.finish_replay() {
            self.sync_surfaces();
        }
    }

    pub(in crate::tui) fn release_surface_answers(&mut self) {
        if self.surfaces.store.clear_answers() {
            self.sync_surfaces();
        }
    }

    fn is_live_call(&self, call: &ToolCallId) -> bool {
        self.chat
            .tools
            .live_cards()
            .any(|(key, _)| matches!(&key, LiveToolKey::Running(running) if running == call))
    }

    /// Takes a new snapshot of each surface for the entry that draws it,
    /// after anything that changes one: messages, an edit, the keyboard
    /// moving. Entries whose snapshot is unchanged keep their lines.
    pub(in crate::tui) fn sync_surfaces(&mut self) {
        self.surfaces.reveal = self.surfaces.has_keyboard();
        let mut trees: HashMap<String, Option<Arc<SurfaceTree>>> = HashMap::new();
        let store = &self.surfaces.store;
        let mut tree_of = |surface: &str| {
            trees
                .entry(surface.to_owned())
                .or_insert_with(|| store.tree(surface).map(Arc::new))
                .clone()
        };
        // The index belongs to the last painted tree, even when a local
        // edit (not an incoming call) reorders a templated list.
        if let Some((surface, index)) = self.surfaces.focus.place() {
            let old = self
                .surfaces
                .live
                .iter()
                .chain(
                    self.chat
                        .entries()
                        .iter()
                        .rev()
                        .filter_map(|entry| match entry {
                            Entry::Surface(shown) => Some(shown),
                            _ => None,
                        }),
                )
                .find(|entry| entry.surface == surface && entry.view.is_some());
            let next = tree_of(surface);
            let incoming = old.is_some_and(|entry| store.drawn_under(surface) != Some(&entry.call));
            if let Some((view, previous)) =
                old.and_then(|entry| entry.view.as_ref()).and_then(|view| {
                    view.tree
                        .focusables
                        .get(index)
                        .map(|previous| (view, previous))
                })
            {
                let same_stop =
                    matches!(view.keyboard, Keyboard::On { index: old, .. } if old == index);
                // Typing into a template's field changes the list it is in.
                let typing =
                    !incoming && matches!(self.surfaces.focus, SurfaceFocus::Editing { .. });
                let now = store.stands_for(surface, previous);
                if same_stop
                    && (view.stands_for.context != now.context
                        || !typing && view.stands_for.list != now.list)
                {
                    self.surfaces.focus = SurfaceFocus::LOST;
                } else {
                    self.surfaces.focus.follow(previous, next.as_deref());
                }
                // An update can change what a row says while someone is on it.
                let hidden =
                    next.zip(self.surfaces.focus.place())
                        .is_some_and(|(tree, (surface, stop))| {
                            tree.hides(&store.searches(surface, &tree), stop)
                        });
                if hidden {
                    self.surfaces.focus = SurfaceFocus::LOST;
                }
            } else if next
                .as_ref()
                .is_none_or(|tree| index >= tree.focusables.len())
            {
                self.surfaces.focus = SurfaceFocus::LOST;
            }
        }
        let reachable = store
            .latest_first()
            .find(|surface| tree_of(surface).is_some_and(|tree| !tree.focusables.is_empty()))
            .map(str::to_owned);
        self.surfaces.latest = reachable.clone().map(Destination::first_control);
        let picker = self.image_picker.as_ref();
        if picker.is_some() {
            let cwd = &self.info.runtime.cwd;
            let mut wanted = Vec::new();
            for surface in store.latest_first() {
                if let (Some(call), Some(tree)) = (store.drawn_under(surface), tree_of(surface)) {
                    wanted.extend(pictures::wanted(surface, call, &tree, cwd));
                }
            }
            self.surfaces.pictures.keep(wanted);
        }
        let pictures = &self.surfaces.pictures;
        let focus = &self.surfaces.focus;
        let mut view_of = |entry: &SurfaceEntry| {
            if store.drawn_under(&entry.surface) != Some(&entry.call) {
                return None;
            }
            let keyboard = match focus {
                SurfaceFocus::Navigating { surface, index } if *surface == entry.surface => {
                    Keyboard::On {
                        index: *index,
                        editing: None,
                    }
                }
                SurfaceFocus::Editing {
                    surface,
                    index,
                    editor,
                    invalid,
                } if *surface == entry.surface => Keyboard::On {
                    index: *index,
                    editing: Some(Editing {
                        text: editor.value.clone(),
                        cursor: editor.cursor,
                        invalid: *invalid,
                    }),
                },
                SurfaceFocus::Idle
                | SurfaceFocus::Disarmed { .. }
                | SurfaceFocus::Navigating { .. }
                | SurfaceFocus::Editing { .. } => Keyboard::Away {
                    reachable: reachable.as_deref() == Some(entry.surface.as_str()),
                },
            };
            let tree = tree_of(&entry.surface)?;
            let focused = match keyboard {
                Keyboard::On { index, .. } => tree.focusables.get(index),
                Keyboard::Away { .. } => None,
            };
            Some(SurfaceView {
                answered: entry.view.as_ref().is_some_and(|view| view.answered)
                    || store
                        .local
                        .get(&entry.surface)
                        .is_some_and(|state| !state.answers.is_empty()),
                stands_for: Box::new(
                    focused
                        .map(|control| store.stands_for(&entry.surface, control))
                        .unwrap_or_default(),
                ),
                pictures: picker.and_then(|picker| pictures.shown(&entry.surface, picker)),
                searches: store.searches(&entry.surface, &tree),
                tree,
                keyboard,
            })
        };
        for entry in &mut self.surfaces.live {
            entry.view = view_of(entry);
        }
        let mut redraw = Vec::new();
        let mut rebuild_from = None;
        for (index, entry) in self.chat.entries_mut().iter_mut().enumerate() {
            let Entry::Surface(entry) = entry else {
                continue;
            };
            let view = view_of(entry);
            if entry.view == view {
                continue;
            }
            // An entry that starts or stops drawing changes which rows
            // exist, which only a rebuild from there accounts for.
            if entry.view.is_some() == view.is_some() {
                redraw.push(index);
            } else {
                rebuild_from.get_or_insert(index);
            }
            entry.view = view;
        }
        if let Some(index) = rebuild_from {
            self.chat.invalidate_from(index);
        }
        self.chat.lines_mut().resplice_entries(redraw);
        if let Some((surface, stop)) = self.surfaces.focus.place() {
            let view = self.surfaces.view(self.chat.entries(), surface);
            if let Some(tree) = view.map(|view| view.tree.clone()) {
                self.surfaces.store.follow_keyboard(surface, &tree, stop);
            }
        }
    }

    /// Draws the searches of `surface` as they are now. Typing in one changes
    /// nothing else, so the surface is not read again.
    fn sync_searches(&mut self, surface: &str) {
        self.surfaces.reveal = true;
        let store = &self.surfaces.store;
        let search = |entry: &mut SurfaceEntry| {
            let view = entry.view.as_mut().filter(|_| entry.surface == surface)?;
            view.searches = store.searches(surface, &view.tree);
            Some(())
        };
        self.surfaces.live.iter_mut().for_each(|entry| {
            search(entry);
        });
        let mut redraw = Vec::new();
        for (index, entry) in self.chat.entries_mut().iter_mut().enumerate() {
            if let Entry::Surface(entry) = entry {
                redraw.extend(search(entry).map(|()| index));
            }
        }
        self.chat.lines_mut().resplice_entries(redraw);
    }

    /// Reads the files that open `Image`s name, and draws those that arrived.
    pub(in crate::tui) fn poll_surface_pictures(&mut self) -> bool {
        let Some(picker) = &self.image_picker else {
            return false;
        };
        let changed = self.surfaces.pictures.poll(picker);
        if changed {
            // The reader may have scrolled away since the item opened.
            let reveal = self.surfaces.reveal;
            self.sync_surfaces();
            self.surfaces.reveal = reveal;
        }
        changed
    }

    /// Go to the next stop while something waits, or the latest interactive
    /// surface.
    pub(in crate::tui) fn handle_surface_focus_chord(&mut self, key: KeyEvent) -> bool {
        if !is_focus_chord(key) {
            return false;
        }
        if self.focus_next_waiting() {
            return true;
        }
        let store = &self.surfaces.store;
        let surface = store
            .latest_first()
            .find(|surface| {
                store
                    .tree(surface)
                    .is_some_and(|tree| !tree.focusables.is_empty())
            })
            .map(str::to_owned);
        match surface {
            Some(surface) => {
                self.surfaces.focus = SurfaceFocus::Navigating { surface, index: 0 };
                self.sync_surfaces();
                self.chat.scroll_to_bottom();
            }
            None => self.notify_status("no surface to interact with"),
        }
        true
    }

    /// Takes the keyboard off the surface it is on, if any.
    pub(in crate::tui) fn leave_surface(&mut self) {
        let Some((surface, index)) = self.surfaces.focus.place() else {
            return;
        };
        if let Some(stop) = self.surfaces.store.stop(surface, index) {
            self.surfaces.store.touch(surface, stop);
        }
        self.surfaces.focus = SurfaceFocus::Idle;
        self.sync_surfaces();
    }

    /// Pastes `text` into the field being edited, keeping what typing
    /// would keep. While the keyboard is on a surface but not in a field,
    /// the paste is dropped rather than reaching the composer behind it.
    pub(in crate::tui) fn paste_into_surface(&mut self, text: &str) -> bool {
        if !self.message_focused() {
            return false;
        }
        let Some((surface, index)) = self.surfaces.focus.place() else {
            // Whoever pastes a prompt means the next Enter for it.
            self.surfaces.focus = SurfaceFocus::Idle;
            return false;
        };
        let view = self.surfaces.view(self.chat.entries(), surface);
        let stop = view.and_then(|view| view.tree.focusables.get(index).cloned());
        let kind = match stop {
            Some(Focusable {
                target,
                control: Control::Search,
                ..
            }) => {
                let surface = surface.to_owned();
                let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let words = words.replace(char::is_control, "");
                self.surfaces
                    .store
                    .edit_search(&surface, &target, |search| search.insert_text(&words));
                self.sync_searches(&surface);
                return true;
            }
            Some(Focusable {
                control: Control::Field { kind, .. },
                ..
            }) => Some(kind),
            _ => None,
        };
        let (Some(kind), SurfaceFocus::Editing { editor, .. }) = (kind, &mut self.surfaces.focus)
        else {
            return true;
        };
        let text: String = text
            .chars()
            .filter(|&ch| match ch {
                '\n' => kind == FieldKind::Long,
                _ => !ch.is_control() && kind.accepts(ch),
            })
            .collect();
        if text.is_empty() {
            return true;
        }
        editor.insert_text(&text);
        self.write_edited_field();
        self.sync_surfaces();
        true
    }

    /// Whether `key` is an Enter or Space still meant for a control that took
    /// an answer or is gone. Any other key is the composer's, and so is what
    /// follows it. Comes before the composer collects typed text.
    pub(in crate::tui) fn ignores_stale_press(&mut self, key: KeyEvent, now: Instant) -> bool {
        if !self.message_focused() || !matches!(self.surfaces.focus, SurfaceFocus::Disarmed { .. })
        {
            return false;
        }
        if NavKey::of(key) == Some(NavKey::Activate) && self.surfaces.focus.ignores_press(now) {
            return true;
        }
        self.surfaces.focus = SurfaceFocus::Idle;
        false
    }

    /// Handles `key` while the keyboard is on a surface. Of the keys the
    /// surface has no use for, chords such as Ctrl+C go on to the rest
    /// of the TUI, and the others are dropped, so none edits the
    /// composer's draft behind the surface.
    pub(in crate::tui) async fn handle_surface_key(&mut self, key: KeyEvent) -> bool {
        if !self.message_focused() {
            return false;
        }
        let Some((surface, index)) = self.surfaces.focus.place() else {
            return false;
        };
        let surface = surface.to_owned();
        let view = self.surfaces.view(self.chat.entries(), &surface);
        let stop = view.and_then(|view| view.tree.focusables.get(index).cloned());
        let no_match = view.is_some_and(|view| {
            let mut lists = view.tree.lists.iter().zip(&view.searches);
            lists.any(|(list, shown)| list.focus == index && shown.rows.is_empty())
        });
        let Some(stop) = stop else {
            self.surfaces.focus = SurfaceFocus::LOST;
            self.sync_surfaces();
            return true;
        };
        // Esc on a search clears it first and leaves it second.
        let searches = stop.control == Control::Search
            && (key.code != KeyCode::Esc
                || self.surfaces.store.is_searched(&surface, &stop.target));
        let handled = if searches {
            match self.search_key(key, &surface, &stop.target) {
                None => false,
                Some(EditKey::Edited | EditKey::Moved) => {
                    self.input_ui.clear_paste_burst();
                    self.ctrl_c_streak = 0;
                    self.sync_searches(&surface);
                    return true;
                }
                Some(EditKey::Done) => {
                    // Without a match, the next stop is past the list.
                    if !no_match {
                        self.move_focus(&surface, index, /*forward*/ true);
                    }
                    true
                }
                Some(EditKey::DoneThen(nav)) => {
                    self.move_focus(&surface, index, nav == NavKey::Next);
                    true
                }
            }
        } else if matches!(self.surfaces.focus, SurfaceFocus::Editing { .. }) {
            self.edit_field(key, &stop.control)
        } else {
            match NavKey::of(key) {
                Some(nav) if stop.locked && nav.changes(&stop.control) => {
                    self.notify_status(ANSWER_SENT);
                    true
                }
                Some(nav) => {
                    let Focusable {
                        target, control, ..
                    } = stop.clone();
                    self.navigate(nav, &surface, index, &target, control).await;
                    true
                }
                None => false,
            }
        };
        if handled {
            if !self.surfaces.has_keyboard() {
                self.chat.scroll_to_bottom();
            }
            if self.surfaces.focus.place() != Some((surface.as_str(), index)) {
                self.surfaces.store.touch(&surface, stop);
            }
            self.input_ui.clear_paste_burst();
            self.ctrl_c_streak = 0;
            self.sync_surfaces();
            return true;
        }
        // The composer is behind the surface, so a key the surface has no
        // use for must not edit its draft. Chords the rest of the TUI owns
        // still pass.
        !self.passes_surface(key)
    }

    /// Whether `key`, which the surface did not use, goes on to the rest
    /// of the TUI: Ctrl+C, or a chord that acts on the app, not on the
    /// composer's draft. An allow-list, so a chord that edits the draft,
    /// such as undo or paste image, cannot reach it by being left off.
    fn passes_surface(&self, key: KeyEvent) -> bool {
        let bindings = &self.info.runtime.keybindings;
        // A key the user gave to an action on the draft stays off it here.
        let edits_draft = bindings.queue_prompt_matches(key)
            || bindings.paste_image.matches(key)
            || bindings.insert_newline.matches(key)
            || bindings.search_prompt_history.matches(key)
            || bindings.reset_conversation_matches(key);
        (is_focus_chord(key) && !edits_draft)
            || (key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c'))
            || bindings.search_transcript.matches(key)
            || bindings.jump_to_bottom.matches(key)
            || bindings.toggle_tool_output.matches(key)
            || bindings.cycle_streaming_mode.matches(key)
            || bindings.cycle_permission_mode_matches(key)
            || bindings.cycle_pinned_model.matches(key)
            || bindings.cycle_pinned_model_back.matches(key)
            || bindings.open_background_matches(key)
    }

    /// Edits the search of `target`, a long list, which takes keys as soon as
    /// the keyboard is on it.
    fn search_key(&mut self, key: KeyEvent, surface: &str, target: &Target) -> Option<EditKey> {
        let mut outcome = None;
        self.surfaces.store.edit_search(surface, target, |search| {
            outcome = if key.code == KeyCode::Esc {
                *search = LineEditor::new("");
                Some(EditKey::Edited)
            } else {
                EditKey::apply(key, search, |ch| !ch.is_control())
            };
        });
        outcome
    }

    fn edit_field(&mut self, key: KeyEvent, control: &Control) -> bool {
        let newline = self.info.runtime.keybindings.insert_newline.matches(key);
        let SurfaceFocus::Editing {
            surface,
            index,
            editor,
            ..
        } = &mut self.surfaces.focus
        else {
            return false;
        };
        let kind = match control {
            Control::Field { kind, .. } => *kind,
            _ => FieldKind::Short,
        };
        let outcome = if newline && kind == FieldKind::Long {
            let at = editor
                .value
                .char_indices()
                .nth(editor.cursor)
                .map_or(editor.value.len(), |(at, _)| at);
            editor.value.insert(at, '\n');
            editor.cursor += 1;
            Some(EditKey::Edited)
        } else {
            EditKey::apply(key, editor, |ch| kind.accepts(ch))
        };
        match outcome {
            None => return false,
            Some(EditKey::Edited) => self.write_edited_field(),
            Some(EditKey::Moved) => {}
            Some(EditKey::Done) => {
                self.surfaces.focus = SurfaceFocus::Navigating {
                    surface: std::mem::take(surface),
                    index: *index,
                };
            }
            Some(EditKey::DoneThen(nav)) => {
                let (surface, index) = (std::mem::take(surface), *index);
                self.surfaces.focus = SurfaceFocus::Navigating {
                    surface: surface.clone(),
                    index,
                };
                self.move_focus(&surface, index, nav == NavKey::Next);
            }
        }
        true
    }

    /// Writes the text being edited to the field's place in the data
    /// model, so checks and bindings follow each keystroke. Text the
    /// field's kind does not allow is kept out of the model.
    fn write_edited_field(&mut self) {
        let SurfaceFocus::Editing {
            surface,
            index,
            editor,
            invalid,
        } = &mut self.surfaces.focus
        else {
            return;
        };
        let Some(stop) = self.surfaces.store.stop(surface, *index) else {
            return;
        };
        let Control::Field { binding, kind } = stop.control.clone() else {
            return;
        };
        self.surfaces.store.touch(surface, stop);
        *invalid = kind.problem(&editor.value);
        if invalid.is_none() {
            let value = Value::String(editor.value.clone());
            self.surfaces.store.write(surface, &binding, value);
        }
    }

    async fn navigate(
        &mut self,
        nav: NavKey,
        surface: &str,
        index: usize,
        target: &Target,
        control: Control,
    ) {
        match (nav, control) {
            (NavKey::Leave, _) => self.surfaces.focus = SurfaceFocus::Idle,
            (NavKey::Next, _) => self.move_focus(surface, index, /*forward*/ true),
            (NavKey::Previous, _) => self.move_focus(surface, index, /*forward*/ false),
            (
                NavKey::Left | NavKey::Right,
                Control::Slider {
                    binding,
                    min,
                    max,
                    step,
                },
            ) => {
                let value = self.read_number(surface, &binding).unwrap_or(min);
                let step = if nav == NavKey::Right { step } else { -step };
                let value = (value + step).clamp(min, max);
                self.surfaces
                    .store
                    .write(surface, &binding, number_value(value));
            }
            (NavKey::Left | NavKey::Right | NavKey::Activate, Control::Tabs { count })
                if count > 0 =>
            {
                let active = self.surfaces.store.local(surface, target).min(count - 1);
                let next = if nav == NavKey::Left {
                    (active + count - 1) % count
                } else {
                    (active + 1) % count
                };
                self.surfaces.store.set_local(surface, target, next);
            }
            (NavKey::Left, _) => self.move_focus(surface, index, /*forward*/ false),
            (NavKey::Right, _) => self.move_focus(surface, index, /*forward*/ true),
            (NavKey::Activate, Control::Button(Button::Ready { action, group })) => {
                self.run_surface_action(surface, target, &action, &group)
                    .await;
            }
            (NavKey::Activate, Control::Button(Button::Invalid)) => {
                self.notify_status("the button is disabled until its checks pass");
            }
            (NavKey::Activate, Control::Button(Button::Locked | Button::Sent)) => {
                self.notify_status(ANSWER_SENT);
            }
            (NavKey::Activate, Control::Collapsible { open }) => {
                self.surfaces.store.open_section(surface, target, !open);
            }
            (NavKey::Activate, Control::Modal) => {
                let open = self.surfaces.store.local(surface, target) != 0;
                self.surfaces
                    .store
                    .set_local(surface, target, usize::from(!open));
            }
            (NavKey::Activate, Control::CheckBox { binding }) => {
                let checked =
                    self.surfaces.store.read(surface, &binding) == Some(&Value::Bool(true));
                self.surfaces
                    .store
                    .write(surface, &binding, Value::Bool(!checked));
            }
            (
                NavKey::Activate,
                Control::Choice {
                    binding,
                    value,
                    multiple,
                },
            ) => {
                let mut selected: Vec<Value> = self
                    .surfaces
                    .store
                    .read(surface, &binding)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let value = Value::String(value);
                let was_selected = selected.contains(&value);
                if was_selected {
                    selected.retain(|other| *other != value);
                } else if multiple {
                    selected.push(value);
                } else {
                    selected = vec![value];
                }
                self.surfaces
                    .store
                    .write(surface, &binding, Value::Array(selected));
            }
            (NavKey::Activate, Control::Field { binding, .. }) => {
                self.start_editing(surface, index, &binding, None);
            }
            (NavKey::Type(ch), Control::Field { binding, kind }) if kind.accepts(ch) => {
                self.start_editing(surface, index, &binding, Some(ch));
            }
            (
                NavKey::Activate,
                Control::Slider { .. } | Control::Tabs { .. } | Control::Search | Control::Row,
            )
            | (NavKey::Type(_), _) => {}
        }
    }

    fn move_focus(&mut self, surface: &str, index: usize, forward: bool) {
        let Some(view) = self.surfaces.view(self.chat.entries(), surface) else {
            return;
        };
        let index = view.tree.next_stop(&view.searches, index, forward);
        self.surfaces.focus = SurfaceFocus::Navigating {
            surface: surface.to_owned(),
            index,
        };
    }

    fn start_editing(
        &mut self,
        surface: &str,
        index: usize,
        binding: &Pointer,
        typed: Option<char>,
    ) {
        let text = match self.surfaces.store.read(surface, binding) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        let mut editor = LineEditor::new(text);
        if let Some(typed) = typed {
            editor.insert_char(typed);
        }
        self.surfaces.focus = SurfaceFocus::Editing {
            surface: surface.to_owned(),
            index,
            editor,
            invalid: None,
        };
        if typed.is_some() {
            self.write_edited_field();
        }
    }

    fn read_number(&self, surface: &str, binding: &Pointer) -> Option<f64> {
        self.surfaces.store.read(surface, binding)?.as_f64()
    }

    /// Runs the action of the button the user pressed: an event goes to
    /// the session, and the keyboard returns to the composer, where the
    /// model's reply is followed; a function runs here.
    async fn run_surface_action(
        &mut self,
        surface: &str,
        target: &Target,
        action: &Action,
        group: &Target,
    ) {
        let Some(dispatched) = self.surfaces.store.dispatch(surface, target, action) else {
            return;
        };
        for message in &dispatched.outbound {
            match message {
                RendererMessage::Action(_) => {
                    let accepted = self
                        .info
                        .session
                        .daemon
                        .surface_action(
                            surface.to_owned(),
                            message.to_json(),
                            dispatched.data_model.clone(),
                        )
                        .await;
                    if accepted {
                        let store = &mut self.surfaces.store;
                        store.answered(surface, group.clone(), target.clone());
                        store.lock_carried(surface, &target.scope, action);
                        store.sent(surface, target, action, &dispatched);
                        self.surfaces.focus = SurfaceFocus::Disarmed {
                            pressed: Some(Instant::now()),
                        };
                    }
                }
                RendererMessage::Error(error) => self.insert_entry(&Entry::Error(format!(
                    "could not run the surface action: {}",
                    error.message()
                ))),
                // Only an agent's function call is answered with one.
                RendererMessage::FunctionResponse(_) => {}
            }
        }
        for effect in dispatched.effects {
            match effect {
                // A terminal has no say over which browser opens what, so
                // the link is shown for the user to open.
                Effect::OpenUrl(url) => {
                    self.insert_entry(&Entry::Notice(format!("link from the surface: {url}")));
                }
                // The processor applied it to the data model.
                Effect::SetData { .. } => {}
            }
        }
    }
}

impl FieldKind {
    /// Whether typing `ch` into a field of this kind does anything.
    fn accepts(self, ch: char) -> bool {
        match self {
            Self::Number => ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+' | 'e' | 'E'),
            Self::DateTime { .. } => ch.is_ascii_digit() || matches!(ch, '-' | ':' | 'T' | 'Z'),
            Self::Short | Self::Long | Self::Obscured => true,
        }
    }

    /// Why `text` cannot be the field's value, if it cannot. An empty
    /// field is always allowed: whether it may stay empty is for the
    /// surface's own checks to say.
    pub(super) fn problem(self, text: &str) -> Option<&'static str> {
        use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
        let Self::DateTime { date, time } = self else {
            return None;
        };
        if text.is_empty() {
            return None;
        }
        let seconds = text.matches(':').count() == 2;
        match (date, time) {
            (true, true) | (false, false) => {
                let format = if seconds {
                    "%Y-%m-%dT%H:%M:%S"
                } else {
                    "%Y-%m-%dT%H:%M"
                };
                let padded = text.len() == if seconds { 19 } else { 16 };
                (!padded || NaiveDateTime::parse_from_str(text, format).is_err())
                    .then_some("enter a date and time as YYYY-MM-DDTHH:MM")
            }
            (true, false) => (text.len() != 10
                || NaiveDate::parse_from_str(text, "%Y-%m-%d").is_err())
            .then_some("enter a date as YYYY-MM-DD"),
            (false, true) => {
                let format = if seconds { "%H:%M:%S" } else { "%H:%M" };
                let padded = text.len() == if seconds { 8 } else { 5 };
                (!padded || NaiveTime::parse_from_str(text, format).is_err())
                    .then_some("enter a time as HH:MM")
            }
        }
    }
}

/// A slider's value as JSON: an integer when it is whole.
fn number_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
