//! Asks once, after the terminal opened, whether to update the linked
//! machines whose Rho is too old to connect, and shows how that goes.
//!
//! It asks here and not in `rho update`: the daemon moves to the new Rho
//! later, once nothing runs, and only then does a machine refuse it. An
//! update goes on when the page closes, and then ends in the conversation.

use std::{borrow::Cow, ops::Range, path::Path, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{style::Style, text::Line};
use rho_protocol::DaemonId;
use serde::{Deserialize, Serialize};

use super::{
    background_tasks::{TaskId, UiOutput},
    host_view::View,
    machines::shown,
    overlay_panel::{PanelBody, PanelKeyOutcome, PanelState},
    panel_text::indented_wrapped_lines,
    App, Entry, PanelOverlay, Theme,
};
use rho_atomic_file::{write_bytes_atomically_with_durability, WriteDurability};
use rho_daemon_link::machines_client::{
    labels::and_list,
    older::{older_machines, update, NotUpdated, OlderMachine},
    ssh::SshFailure,
};
use rho_other_agents::paths;

/// This rho's version.
const THIS: &str = env!("RHO_APP_VERSION");

/// The file, in the terminal's state folder, of what was answered.
const FILE: &str = "older-machines.json";

/// How far the one question of this terminal is.
#[derive(Default)]
pub(super) enum OlderMachines {
    /// Not looked for yet: no daemon is connected.
    #[default]
    Unread,
    Reading,
    /// Waits until nothing else has the keyboard.
    ToAsk(Vec<OlderMachine>),
    /// Asked, or nothing to ask about.
    Settled,
}

/// A machine that was asked about, or updated: not again, until the Rho on
/// either side is another.
#[derive(PartialEq, Serialize, Deserialize)]
struct Answered {
    machine: DaemonId,
    there: String,
    here: String,
}

impl Answered {
    fn of(machine: &OlderMachine) -> Self {
        Self {
            machine: machine.id.clone(),
            there: machine.version.clone(),
            here: THIS.to_owned(),
        }
    }
}

/// Those answered as `file` has them; none when it can't be read.
fn answered(file: &Path) -> Vec<Answered> {
    std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Notes `machines` as answered. Where that can't be written, they are
/// asked about again.
fn note_answered<'a>(machines: impl Iterator<Item = &'a OlderMachine>) {
    let written = paths::rho_dir().and_then(|home| {
        let file = paths::state_path(&home, "tui").join(FILE);
        let mut all = answered(&file);
        for machine in machines {
            all.retain(|answered| answered.machine != machine.id);
            all.push(Answered::of(machine));
        }
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let bytes = serde_json::to_vec(&all)?;
        write_bytes_atomically_with_durability(&file, &bytes, WriteDurability::Replaceable)?;
        Ok(())
    });
    if let Err(error) = written {
        tracing::debug!(target: "rho_coding_agent::tui::older_machines", error = %format!("{error:#}"), "could not keep the answer");
    }
}

/// The page that asks.
#[derive(Debug)]
pub(super) struct OlderMachinesView {
    title: String,
    stage: Stage,
    rows: Vec<Row>,
    panel: PanelState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Asking(Choice),
    /// The person said yes; the updates start with this key.
    Confirmed,
    Updating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Update,
    NotNow,
}

#[derive(Debug)]
struct Row {
    machine: OlderMachine,
    /// How its update ended.
    ended: Option<Result<String, String>>,
}

impl OlderMachinesView {
    fn new(machines: Vec<OlderMachine>) -> Self {
        let title = match machines.as_slice() {
            [only] => format!("Update Rho on {}?", shown(&only.name)),
            _ => "Update Rho on your linked machines?".to_owned(),
        };
        let rows = machines.into_iter().map(|machine| Row {
            machine,
            ended: None,
        });
        Self {
            title,
            // It opens by itself: a stray Enter must change nothing.
            stage: Stage::Asking(Choice::NotNow),
            rows: rows.collect(),
            panel: PanelState::default(),
        }
    }

    fn machines(&self) -> impl Iterator<Item = &OlderMachine> {
        self.rows.iter().map(|row| &row.machine)
    }

    /// Why it asks.
    fn reason(&self) -> String {
        let names = and_list(self.machines().map(|machine| shown(&machine.name)));
        let major = |version: &str| version.split('.').next().unwrap_or_default().to_owned();
        let of_rho_3 = |machine: &OlderMachine| major(&machine.version) == "3";
        let (one, rho_3) = (self.rows.len() == 1, self.machines().all(of_rho_3));
        let runs = match (one, rho_3) {
            (true, true) => "still runs Rho 3",
            (true, false) => "runs an older Rho",
            (false, true) => "still run Rho 3",
            (false, false) => "run an older Rho",
        };
        if one {
            format!("{names} {runs} and can't connect until it's updated. Rho updates it over ssh.")
        } else {
            format!(
                "{names} {runs} and can't connect until they're updated. Rho updates them over ssh."
            )
        }
    }

    /// The body at `width`, and the row of the choice the cursor is on.
    fn lines(&self, width: usize) -> (Vec<Line<'static>>, Option<Range<usize>>) {
        let text = |text: &str, style: Style| indented_wrapped_lines(text, 1, width, style);
        let mut lines = text(&self.reason(), Theme::text());
        lines.push(Line::default());
        for row in &self.rows {
            let name = shown(&row.machine.name);
            lines.extend(match (&row.ended, self.stage) {
                (Some(Ok(done)), _) => text(done, Theme::success()),
                (Some(Err(why)), _) => text(why, Theme::error()),
                (None, Stage::Asking(_)) => {
                    let login = shown(&row.machine.login);
                    text(&format!("{name} · {login}"), Theme::dim())
                }
                (None, Stage::Confirmed | Stage::Updating) => {
                    text(&format!("{name}: updating…"), Theme::accent())
                }
            });
        }
        let Stage::Asking(cursor) = self.stage else {
            return (lines, None);
        };
        lines.push(Line::default());
        let update = if self.rows.len() == 1 {
            "Update"
        } else {
            "Update all"
        };
        let mut at = None;
        for (choice, label) in [(Choice::Update, update), (Choice::NotNow, "Not now")] {
            let (marker, style) = if choice == cursor {
                at = Some(lines.len()..lines.len() + 1);
                ("→", Theme::text_strong())
            } else {
                (" ", Theme::text())
            };
            lines.push(Line::styled(format!(" {marker} {label}"), style));
        }
        (lines, at)
    }
}

impl PanelBody for OlderMachinesView {
    fn state(&self) -> &PanelState {
        &self.panel
    }

    fn state_mut(&mut self) -> &mut PanelState {
        &mut self.panel
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn footer(&self, _width: usize) -> Cow<'_, str> {
        match self.stage {
            Stage::Asking(_) => "Enter select · Esc not now",
            _ if self.rows.iter().any(|row| row.ended.is_none()) => {
                "Esc close · updates keep running"
            }
            _ => "Enter/Esc close",
        }
        .into()
    }

    fn body_lines(&self, width: usize, _now: Instant) -> Vec<Line<'static>> {
        self.lines(width).0
    }

    fn cursor_rows(&self, width: usize) -> Option<Range<usize>> {
        self.lines(width).1
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        let Stage::Asking(choice) = self.stage else {
            return PanelKeyOutcome::Unhandled;
        };
        self.stage = match (key.modifiers, key.code) {
            (KeyModifiers::NONE, KeyCode::Up | KeyCode::Char('k')) => Stage::Asking(Choice::Update),
            (KeyModifiers::NONE, KeyCode::Down | KeyCode::Char('j')) => {
                Stage::Asking(Choice::NotNow)
            }
            (KeyModifiers::NONE, KeyCode::Enter) if choice == Choice::Update => Stage::Confirmed,
            // The shared keys close it, which says no.
            _ => return PanelKeyOutcome::Unhandled,
        };
        PanelKeyOutcome::Handled
    }

    fn close(self: Box<Self>, _app: &mut App) {
        if let Stage::Asking(_) = self.stage {
            note_answered(self.machines());
        }
    }
}

impl App {
    /// Looks for older machines once a daemon is connected, and asks about
    /// those it finds once nothing else has the keyboard and nothing is
    /// typed. Returns whether the page opened.
    pub(super) fn offer_older_machines(&mut self) -> bool {
        match self.older_machines {
            OlderMachines::Unread => {
                self.read_older_machines();
                false
            }
            OlderMachines::ToAsk(_)
                if matches!(self.window.focused(), View::Session)
                    && self.lets_request_wait()
                    && !self.is_ui_busy()
                    && !self.launch_switch_waits()
                    && self.info.session.startup_prompt.is_none()
                    && self.input_ui.char_len() == 0
                    && !self.input_ui.has_pending_attachments() =>
            {
                let asked = std::mem::replace(&mut self.older_machines, OlderMachines::Settled);
                if let OlderMachines::ToAsk(machines) = asked {
                    let view = OlderMachinesView::new(machines);
                    self.open_panel(PanelOverlay::OlderMachines(Box::new(view)));
                }
                true
            }
            OlderMachines::Reading | OlderMachines::ToAsk(_) | OlderMachines::Settled => false,
        }
    }

    fn read_older_machines(&mut self) {
        let Some(link) = self.info.session.daemon.settings_link() else {
            return;
        };
        self.older_machines = OlderMachines::Reading;
        self.tasks.spawn(
            TaskId::OlderMachines,
            async move {
                let home = paths::home_dir().unwrap_or_default();
                let mut machines = older_machines(link.client(), THIS, &home).await?;
                let file = paths::state_path(&paths::rho_dir()?, "tui").join(FILE);
                let answered = answered(&file);
                machines.retain(|machine| !answered.contains(&Answered::of(machine)));
                anyhow::Ok(machines)
            },
            |read| {
                let read = read.map_err(anyhow::Error::from).and_then(|read| read);
                UiOutput::OlderMachines(read).into()
            },
        );
    }

    /// Takes the machines found. Nothing was asked for, so one that failed
    /// only goes to the log.
    pub(super) fn apply_older_machines(&mut self, read: anyhow::Result<Vec<OlderMachine>>) -> bool {
        self.older_machines = match read {
            Ok(machines) if !machines.is_empty() => OlderMachines::ToAsk(machines),
            Ok(_) => OlderMachines::Settled,
            Err(error) => {
                tracing::debug!(target: "rho_coding_agent::tui::older_machines", error = %format!("{error:#}"), "could not look for older machines");
                OlderMachines::Settled
            }
        };
        false
    }

    /// Starts the updates the last key confirmed, if it did.
    pub(super) fn start_machine_updates(&mut self) {
        let Some(PanelOverlay::OlderMachines(view)) = self.window.panel_mut() else {
            return;
        };
        if view.stage != Stage::Confirmed {
            return;
        }
        view.stage = Stage::Updating;
        for machine in view.machines().cloned() {
            let asked = machine.clone();
            self.tasks.spawn(
                TaskId::MachineUpdate(machine.id.clone()),
                async move { update(&asked, THIS).await },
                move |updated| {
                    let updated = updated.unwrap_or_else(|error| {
                        Err(NotUpdated::Ssh(SshFailure::Rho(error.to_string())))
                    });
                    UiOutput::MachineUpdated(Box::new((machine, updated))).into()
                },
            );
        }
    }

    /// Shows how the update of `machine` ended: in its row, or in the
    /// conversation once the page is closed.
    pub(super) fn apply_machine_updated(
        &mut self,
        machine: &OlderMachine,
        updated: Result<String, NotUpdated>,
    ) -> bool {
        let name = shown(&machine.name);
        let ended = match updated {
            Ok(version) => {
                // Its daemon refuses this one until it moves, which is no
                // reason to ask again.
                note_answered(std::iter::once(machine));
                Ok(format!(
                    "{name}: updated to Rho {}; reconnects once nothing is running there",
                    shown(&version)
                ))
            }
            Err(why) => Err(not_updated(&name, machine, &why)),
        };
        if let Some(PanelOverlay::OlderMachines(view)) = self.window.panel_mut() {
            if let Some(row) = (view.rows.iter_mut()).find(|row| row.machine.id == machine.id) {
                row.ended = Some(ended);
                return true;
            }
        }
        self.insert_entry(&match ended {
            Ok(done) => Entry::Notice(done),
            Err(why) => Entry::Error(why),
        });
        true
    }
}

/// Why Rho on `machine`, called `name`, was not updated, and what to do.
fn not_updated(name: &str, machine: &OlderMachine, why: &NotUpdated) -> String {
    let host = shown(&machine.host);
    let there = |reason: String| format!("{reason}; run `rho update` there");
    let reason = match why {
        NotUpdated::AnotherMachine => there(format!(
            "{host} is a different machine (nothing was changed)"
        )),
        NotUpdated::NoBetaThere => format!(
            "Rho {} can't switch to the beta; on {name}, run `rho update`, then `rho update --beta`",
            shown(&machine.version)
        ),
        NotUpdated::NothingNewer => "no newer Rho is available there yet".to_owned(),
        NotUpdated::TimedOut => there("timed out after an hour".to_owned()),
        NotUpdated::Ssh(failure) => match failure {
            SshFailure::HostKey(_) => format!(
                "ssh doesn't trust {host}'s host key; run `ssh {host}` to verify it, or run `rho update` there"
            ),
            SshFailure::KeyRejected(_) => format!(
                "{host} rejected your ssh key; run `ssh-copy-id {host}` or run `rho update` there"
            ),
            SshFailure::Unreachable(_) | SshFailure::TimedOut => {
                there(format!("can't reach {host}"))
            }
            SshFailure::RhoMissing | SshFailure::Windows => {
                there(format!("couldn't find Rho on {host}"))
            }
            SshFailure::RhoDidNotStart => there(format!("Rho didn't start on {host}")),
            SshFailure::RhoTooOld | SshFailure::Unreadable => {
                there(format!("can't read what Rho on {host} answered"))
            }
            SshFailure::NoSsh(said) | SshFailure::Ssh(said) | SshFailure::Rho(said) => {
                there(shown(said))
            }
        },
    };
    format!("could not update Rho on {name}: {reason}")
}
