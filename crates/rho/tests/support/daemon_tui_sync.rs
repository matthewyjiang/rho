//! Syncing settings from the terminal's `/machines` and `/config`, through
//! the real binary at a real terminal, between linked machines in sandboxed
//! homes, each with its own daemon.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        MeshRename, SharedFollow, SharedFollowParams, SharedGet, SharedGetParams, SharedItem,
        SharedOnlyHere, SharedOnlyHereParams, SharedSet, SharedSetParams, SharedSettings,
        SharedStart, SharedStartParams, SharedStatus, SharedUnavailable,
    },
    MeshRenameParams, SettingChange, SettingKey, SettingValue,
};
use rho_tui_pty::{Key, PtyHarness, PtySize, WaitTimeout};

use super::{
    machines_sync::{in_bypass_beside, left_bypass, make_stricter, mode},
    mesh_join::{link, Machine},
    sessions::DEADLINE,
};

const MODE: &str = "behavior.permission_mode";
const THRESHOLD: &str = "compaction.compact_threshold_percent";
const RETRIES: &str = "behavior.provider_max_retries";
const TIMEOUT: &str = "questionnaire.timeout_seconds";
const WARM: &str = "behavior.keep_cache_warm";

const WAIT: WaitTimeout = WaitTimeout {
    duration: DEADLINE,
    label: "rho",
};

/// Names `machine`, and gives it a permission mode and numbers of its own.
async fn prepare(machine: &Machine, name: &str, [retries, timeout]: [u64; 2]) {
    machine.sandbox.set_config(
        "supervised",
        &format!(
            "provider_max_retries = {retries}\n\n[questionnaire]\ntimeout_seconds = {timeout}\n"
        ),
    );
    machine
        .client
        .request::<MeshRename>(&MeshRenameParams::new(name))
        .await
        .unwrap();
}

/// `key` as `machine` syncs it.
async fn item(machine: &Machine, key: &str) -> SharedItem {
    let setup = machine
        .client
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    let items = setup.items().expect("the settings can be read");
    (items.iter())
        .find(|item| item.item.as_str() == key)
        .expect("the machine knows the setting")
        .clone()
}

/// What `machine` holds of `key`, and how it stands there.
async fn held(machine: &Machine, key: &str) -> (Option<SettingValue>, SharedStatus) {
    let item = item(machine, key).await;
    let value = item.local.as_ref().and_then(|local| {
        local.value.iter().find_map(|change| match change {
            SettingChange::Set { key: set, value } if set.as_str() == key => Some(value.clone()),
            _ => None,
        })
    });
    (value, item.status)
}

/// Waits until `machine` holds `value` of `key`, standing as `status`. A
/// terminal may learn of it later: before going on there, wait for it to show
/// the change too.
async fn wait_held(machine: &Machine, key: &str, value: SettingValue, status: SharedStatus) {
    let expected = (Some(value), status);
    machine
        .sandbox
        .poll_until(&format!("{key} to be {expected:?}"), async || {
            (held(machine, key).await == expected).then_some(())
        })
        .await;
}

#[derive(Clone, Copy, PartialEq)]
enum ConfigFile {
    Readable,
    Broken,
}

/// Waits until `machine` finds its `config.toml` as `wanted`. The daemon notices
/// an edit of its file when it is asked for something in it.
async fn wait_config(machine: &Machine, wanted: ConfigFile) {
    machine
        .sandbox
        .poll_until("the edited file to be read", async || {
            let setup = machine
                .client
                .request::<SharedGet>(&SharedGetParams::default())
                .await
                .unwrap();
            let read = match setup.settings {
                SharedSettings::Available { .. } => Some(ConfigFile::Readable),
                SharedSettings::Unavailable {
                    reason: SharedUnavailable::Unreadable { .. },
                } => Some(ConfigFile::Broken),
                // Still being saved.
                _ => None,
            };
            (read == Some(wanted)).then_some(())
        })
        .await;
}

async fn syncs(machine: &Machine) -> bool {
    let setup = machine
        .client
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    setup.writer.is_some()
}

async fn wait_not_syncing(machine: &Machine) {
    machine
        .sandbox
        .poll_until("syncing to be off again", async || {
            (!syncs(machine).await).then_some(())
        })
        .await;
}

/// The TUI on one machine.
struct Terminal(PtyHarness);

impl Terminal {
    fn open(machine: &Machine, cols: u16) -> Self {
        let mut terminal = Self(
            PtyHarness::spawn_command(
                env!("CARGO_BIN_EXE_rho").as_ref(),
                &[],
                PtySize { rows: 40, cols },
                &machine.sandbox.isolated.command_env(),
                Some(&machine.sandbox.workspace),
                "tui-sync",
            )
            .unwrap(),
        );
        terminal.sees("Show available commands");
        terminal
    }

    fn sees(&mut self, text: &str) {
        self.0.wait_for_text(text, WAIT).unwrap();
    }

    /// Waits until the row named `row` shows `value` too.
    fn row_shows(&mut self, row: &str, value: &str) {
        (self.0)
            .wait_for_screen(&format!("{value} on {row}"), WAIT, |screen| {
                (screen.rows_text().iter()).any(|line| line.contains(row) && line.contains(value))
            })
            .unwrap();
    }

    /// Waits until the open page says `text`, however it wraps, and not only
    /// the transcript above it.
    fn page_says(&mut self, text: &str) {
        (self.0)
            .wait_for_screen(&format!("{text} on the page"), WAIT, |screen| {
                let rows = screen.rows_text();
                let page = rows.iter().rposition(|row| row.starts_with('>'));
                page.is_some_and(|page| {
                    let words: Vec<_> = (rows[page..].iter())
                        .flat_map(|row| row.split_whitespace())
                        .collect();
                    words.join(" ").contains(text)
                })
            })
            .unwrap();
    }

    fn gone(&mut self, text: &str) {
        self.0.wait_for_text_gone(text, WAIT).unwrap();
    }

    fn key(&mut self, key: Key) {
        self.0.inject_key(&key).unwrap();
    }

    fn command(&mut self, command: &str, page: &str) {
        self.0.submit_text(command).unwrap();
        self.sees(page);
    }

    /// Filters the open list by `text` alone, which leaves its row selected,
    /// and opens that; `page` is on what it opens.
    fn enter(&mut self, text: &str, page: &str) {
        self.clear_search();
        self.0.type_into_field(text).unwrap();
        self.key(Key::Enter);
        self.sees(page);
    }

    fn clear_search(&mut self) {
        // More than any search here is long.
        for _ in 0..40 {
            self.key(Key::Backspace);
        }
    }

    /// Esc, to the page the open one was opened from. The terminal reads two
    /// Escs that arrive together as one, so each is waited for.
    fn back_to(&mut self, page: &str) {
        self.key(Key::Esc);
        self.sees(page);
    }

    /// Esc, out of `page`.
    fn close(&mut self, page: &str) {
        self.key(Key::Esc);
        self.gone(page);
    }

    /// Types `value` over the `old` one in the open editor, and enters it.
    fn replace(&mut self, old: &str, value: &str) {
        for _ in old.chars() {
            self.key(Key::Backspace);
        }
        self.0.type_into_field(value).unwrap();
        self.key(Key::Enter);
    }

    /// Changes the timeout of 300 seconds for all machines, from the list its
    /// row is on.
    fn change_timeout(&mut self, seconds: &str) {
        self.enter("Questionnaire timeout", "on all machines");
        self.replace("300", seconds);
        self.gone("on all machines");
    }

    /// Asks to sync from `/machines`, where the question says `effect`, and
    /// says yes.
    fn set_up(&mut self, effect: &str) {
        self.command("/machines", "Experimental");
        self.enter("Set up", effect);
        self.key(Key::Enter);
    }

    fn quit(mut self) {
        assert_eq!(self.0.quit_with_exit_command().unwrap(), 0);
    }
}

/// A machine that syncs, where nothing is shared yet, and `/config` on it.
async fn first_to_sync() -> (Machine, Terminal) {
    let machine = Machine::start().await;
    prepare(&machine, "workstation", [8, 300]).await;
    let config = &machine.sandbox.isolated.config_path;
    let own = std::fs::read_to_string(config).unwrap();
    let compaction = "[compaction]\ncompact_threshold_percent = 80\ncompact_target_percent = 50\n";
    std::fs::write(config, format!("{own}\n{compaction}")).unwrap();
    (machine.client)
        .request::<SharedStart>(&SharedStartParams::default())
        .await
        .unwrap();
    let mut terminal = Terminal::open(&machine, 100);
    terminal.command("/config", "Config ·");
    (machine, terminal)
}

// Covers: a value a person kept for this machine before any machine shared
// one says so, and isn't shared along with another setting of its group
// until they agree; the choice a careless Enter takes shares nothing.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_kept_here_is_shared_with_its_group_only_after_a_yes() {
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Compact threshold", "Not synced yet");
    terminal.key(Key::Tab);
    terminal.sees("● workstation only");
    terminal.enter("Compact threshold", "on workstation only");
    terminal.replace("80", "60");
    wait_held(
        &machine,
        THRESHOLD,
        SettingValue::Integer(60),
        SharedStatus::Override,
    )
    .await;
    terminal.key(Key::Tab);
    terminal.sees("● All machines");
    terminal.sees("Override on workstation");
    let kept = item(&machine, THRESHOLD).await;

    terminal.enter("Compact target", "on all machines");
    terminal.replace("50", "40");
    terminal.sees("Compact threshold: 60");
    terminal.key(Key::Enter);
    terminal.gone("Compact threshold: 60");
    assert_eq!(item(&machine, THRESHOLD).await, kept);

    terminal.key(Key::Enter);
    terminal.sees("on all machines");
    terminal.replace("50", "40");
    terminal.sees("Compact threshold: 60");
    terminal.key(Key::Char('s'));
    let shared = (machine.sandbox)
        .poll_until("the group to be shared", async || {
            let item = item(&machine, THRESHOLD).await;
            (!item.records.is_empty()).then_some(item)
        })
        .await;
    assert_eq!(
        (shared.local.map(|local| local.value), shared.status),
        (kept.local.map(|local| local.value), SharedStatus::Override)
    );
}

// Covers: a person who enters the value a setting has already, for all
// machines, shares it when no machine did.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_current_value_can_be_the_first_one_shared() {
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Questionnaire timeout", "Not synced yet");
    terminal.enter("Questionnaire timeout", "on all machines");
    terminal.key(Key::Enter);
    wait_held(
        &machine,
        TIMEOUT,
        SettingValue::Integer(300),
        SharedStatus::Following,
    )
    .await;
}

// Covers: "Sync the other … settings" shares no permission mode that the
// person didn't see: once the mode changed to Bypass, Enter does nothing until
// they select the row again, which says so.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_that_became_bypass_is_not_shared_unseen() {
    let mode = |mode: &str| SettingValue::Text(mode.into());
    let (machine, mut terminal) = first_to_sync().await;
    terminal.close("Config ·");
    terminal.command("/machines", "Finish sync setup");
    terminal.enter("Finish sync setup", "Sync the other");
    terminal.0.type_into_field("Sync the other").unwrap();
    terminal.sees("→ Sync the other");
    terminal.sees("Supervised.");

    let config = &machine.sandbox.isolated.config_path;
    let own = std::fs::read_to_string(config).unwrap();
    let bypass = own.replace("\"supervised\"", "\"bypass\"");
    std::fs::write(config, bypass).unwrap();
    // The daemon notices the edit when it is asked.
    wait_held(&machine, MODE, mode("bypass"), SharedStatus::Separate).await;
    terminal.gone("→ Sync the other");
    // A search that finds it again doesn't select it.
    terminal.key(Key::Backspace);
    terminal.key(Key::Enter);
    // Selects it on the page, which that Enter left open.
    terminal.key(Key::Down);
    terminal.sees("→ Sync the other");
    terminal.sees("Bypass.");
    let separate = (Some(mode("bypass")), SharedStatus::Separate);
    assert_eq!(held(&machine, MODE).await, separate);
    terminal.key(Key::Enter);
    wait_held(&machine, MODE, mode("bypass"), SharedStatus::Following).await;
}

// Covers: a person's own flip of a switch leaves its row selected, so that the
// next Enter flips it back.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_stays_selected_through_its_own_flips() {
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Keep cache warm", "Not synced yet");
    terminal.0.type_into_field("Keep cache warm").unwrap();
    // It is on by default.
    for shows in ["off", "on", "off"] {
        terminal.key(Key::Enter);
        (terminal.0)
            .wait_for_screen("the flip on its row", WAIT, |screen| {
                (screen.rows_text().iter())
                    .any(|row| row.contains("→ Keep cache warm") && row.trim_end().ends_with(shows))
            })
            .unwrap();
    }
    let flipped = (Some(SettingValue::Bool(false)), SharedStatus::Following);
    assert_eq!(held(&machine, WARM).await, flipped);
}

// Covers: a setting that is kept for this machine alone is asked about
// before its own value is shared, and stays kept after the yes.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_value_is_named_and_stays_kept_when_it_is_shared() {
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Questionnaire timeout", "Not synced yet");
    terminal.key(Key::Tab);
    terminal.sees("● workstation only");
    terminal.enter("Questionnaire timeout", "on workstation only");
    terminal.replace("300", "200");
    let kept = SettingValue::Integer(200);
    wait_held(&machine, TIMEOUT, kept.clone(), SharedStatus::Override).await;
    terminal.key(Key::Tab);
    terminal.sees("● All machines");
    terminal.sees("Override on workstation");
    terminal.enter("Questionnaire timeout", "on all machines");
    terminal.key(Key::Enter);
    terminal.sees("200s with all machines?");
    terminal.key(Key::Char('s'));
    (machine.sandbox)
        .poll_until("the kept value to be shared", async || {
            (!item(&machine, TIMEOUT).await.records.is_empty()).then_some(())
        })
        .await;
    wait_held(&machine, TIMEOUT, kept, SharedStatus::Override).await;
}

// Covers: the question before a permission mode replaces, for all machines,
// one kept here names the mode chosen and says what that allows, not the one
// kept.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_question_about_a_kept_mode_names_the_one_chosen() {
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Provider retries", "Agent ·");
    terminal.key(Key::Tab);
    terminal.sees("● workstation only");
    terminal.enter("^Permission mode", "Permission mode ·");
    terminal.enter("Plan", "● workstation only");
    let plan = SettingValue::Text("plan".into());
    wait_held(&machine, MODE, plan, SharedStatus::Override).await;
    terminal.key(Key::Tab);
    terminal.sees("Override on workstation");
    terminal.key(Key::Enter);
    terminal.sees("Permission mode ·");
    terminal.enter("Bypass", "Bypass with all machines?");
}

// Covers: a yes to sharing kept values shares nothing once one of them was
// changed, in another window of the machine, while the question was open.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_shares_nothing_once_a_kept_value_changed() {
    let (machine, mut terminal) = first_to_sync().await;
    keep_threshold(&machine, 60).await;
    terminal.enter("Compact target", "Override on workstation");
    terminal.enter("Compact target", "on all machines");
    terminal.replace("50", "40");
    terminal.sees("Compact threshold: 60");
    keep_threshold(&machine, 70).await;
    terminal.key(Key::Char('s'));
    terminal.sees("changed meanwhile");
    assert_eq!(item(&machine, THRESHOLD).await.records, vec![]);
}

// Covers: a change from elsewhere never puts Enter on Bypass, first of the
// permission modes, for all machines: not while a search matches nothing,
// which stays as it is, nor when it takes away the row the person was on, or
// has it take over Bypass.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_from_elsewhere_never_puts_enter_on_bypass() {
    let mode = |mode: &str| SettingValue::Text(mode.into());
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Provider retries", "Agent ·");
    terminal.enter("^Permission mode", "Permission mode ·");
    terminal.0.type_into_field("zz").unwrap();
    terminal.sees("no matches");
    (machine.client)
        .request::<MeshRename>(&MeshRenameParams::new("laptop"))
        .await
        .unwrap();
    keep_threshold(&machine, 60).await;
    // The open page took the change in.
    terminal.sees("laptop only");
    terminal.key(Key::Char(' '));
    terminal.key(Key::Enter);
    // The page is still open, and nothing was set.
    terminal.enter("Allow edits", "Agent ·");
    wait_held(&machine, MODE, mode("allow_edits"), SharedStatus::Following).await;
    terminal.gone("Not synced yet");

    terminal.key(Key::Tab);
    terminal.sees("● laptop only");
    terminal.enter("^Permission mode", "Permission mode ·");
    terminal.enter("Plan", "Agent ·");
    wait_held(&machine, MODE, mode("plan"), SharedStatus::Override).await;
    terminal.key(Key::Tab);
    terminal.sees("● All machines");
    terminal.sees("Override on laptop");
    terminal.key(Key::Enter);
    terminal.sees("Permission mode ·");
    // The first row, once nothing is typed.
    terminal.0.type_into_field("R").unwrap();
    terminal.key(Key::Backspace);
    terminal.gone("> R");
    terminal.sees("→ Remove override");
    // It would take over Bypass now, which it didn't say.
    share_mode(&machine, "bypass").await;
    terminal.sees("Plan → Bypass");
    terminal.key(Key::Enter);
    // A search typed after it is this page's, which is still open.
    terminal.0.type_into_field("R").unwrap();
    terminal.sees("> R");
    assert_eq!(
        held(&machine, MODE).await,
        (Some(mode("plan")), SharedStatus::Override)
    );
    terminal.key(Key::Backspace);
    terminal.gone("> R");
    // Neither found it again.
    terminal.key(Key::Down);
    terminal.sees("→ Remove override");
    follow_mode(&machine).await;
    terminal.gone("Remove override");
    terminal.key(Key::Char(' '));
    terminal.key(Key::Enter);
    terminal.enter("Supervised", "Agent ·");
    wait_held(&machine, MODE, mode("supervised"), SharedStatus::Following).await;
}

// Covers: Enter on the Bypass in force, which keeps it, doesn't bring it back
// for all machines once Supervised took its place.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bypass_replaced_elsewhere_is_not_brought_back() {
    let mode = |mode: &str| SettingValue::Text(mode.into());
    let (machine, mut terminal) = first_to_sync().await;
    terminal.enter("Provider retries", "Agent ·");
    terminal.enter("^Permission mode", "Permission mode ·");
    terminal.enter("Bypass", "Agent ·");
    wait_held(&machine, MODE, mode("bypass"), SharedStatus::Following).await;
    terminal.row_shows("Permission mode", "Bypass");
    terminal.key(Key::Enter);
    terminal.sees("Permission mode ·");
    terminal.sees("→ Bypass");

    share_mode(&machine, "supervised").await;
    let supervised = (Some(mode("supervised")), SharedStatus::Following);
    wait_held(&machine, MODE, mode("supervised"), SharedStatus::Following).await;
    terminal.row_shows("Supervised", "current");
    terminal.key(Key::Enter);
    // The page is still open, and takes what is typed.
    terminal.0.type_into_field("S").unwrap();
    terminal.sees("> S");
    assert_eq!(held(&machine, MODE).await, supervised);
}

/// Changes the permission mode for all machines, as another window of
/// `machine` does; an override there stays.
async fn share_mode(machine: &Machine, to: &str) {
    let setup = (machine.client)
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    let shared = item(machine, MODE).await.records.remove(0);
    let mut value = shared.value;
    for change in &mut value {
        if change.key().as_str() == MODE {
            *change = SettingChange::Set {
                key: change.key().clone(),
                value: SettingValue::Text(to.into()),
            };
        }
    }
    let edit = SharedSetParams::Edit {
        writer: setup.writer.unwrap(),
        item: shared.item,
        seen: shared.counts,
        value,
        local: None,
        replaces: None,
    };
    (machine.client).request::<SharedSet>(&edit).await.unwrap();
}

/// Takes the shared permission mode in place of `machine`'s own, as another
/// of its windows does.
async fn follow_mode(machine: &Machine) {
    let setup = (machine.client)
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    let mode = item(machine, MODE).await;
    let follow = SharedFollowParams::new(
        setup.writer.unwrap(),
        mode.item,
        mode.records,
        mode.local.unwrap(),
        mode.choices[0].allows.clone().unwrap(),
    );
    (machine.client)
        .request::<SharedFollow>(&follow)
        .await
        .unwrap();
}

/// Keeps `percent` as `machine`'s own threshold, as another of its windows
/// does.
async fn keep_threshold(machine: &Machine, percent: u64) {
    let setup = (machine.client)
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    let local = item(machine, THRESHOLD).await.local.unwrap();
    let mut value = local.value.clone();
    for change in &mut value {
        if change.key().as_str() == THRESHOLD {
            *change = SettingChange::Set {
                key: change.key().clone(),
                value: SettingValue::Integer(percent),
            };
        }
    }
    let kept = SharedOnlyHereParams::new(
        setup.writer.unwrap(),
        SettingKey::new(THRESHOLD),
        /*seen*/ Vec::new(),
        local,
        value,
    );
    (machine.client)
        .request::<SharedOnlyHere>(&kept)
        .await
        .unwrap();
}

// Covers: the choice to restore this machine's previous settings says what
// Bypass allows when that comes back.
// Owner: the TUI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_choice_to_restore_says_that_bypass_comes_back() {
    let (node, _workstation) = left_bypass().await;
    let mut terminal = Terminal::open(&node, 100);
    terminal.command("/machines", "Stop syncing…");
    terminal.enter("Stop syncing", "restore previous settings");
    terminal.sees("Bypass: ");
}

// Covers: a restore chosen while it allowed nothing does nothing once another
// machine made this one stricter. It isn't asked about again by itself, so an
// Enter right after ends nothing; the question it opens says what is so now.
// Owner: the TUI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_that_was_refused_is_chosen_again_with_what_is_so_now() {
    let (node, workstation) = in_bypass_beside("bypass").await;
    let mut terminal = Terminal::open(&node, 100);
    terminal.command("/machines", "Stop syncing…");
    terminal.enter("Stop syncing", "restore previous settings");
    assert!(!terminal.0.screen().contains_text("Bypass: "));

    let stricter = make_stricter(&node, &workstation).await;
    // The page has read the setup again once it shows this name.
    (node.client)
        .request::<MeshRename>(&MeshRenameParams::new("laptop"))
        .await
        .unwrap();
    terminal.key(Key::Char('r'));
    terminal.sees("changed meanwhile");
    terminal.sees("laptop");
    terminal.key(Key::Enter);
    terminal.sees("restore previous settings");
    terminal.sees("Bypass: ");

    let (writer, here) = mode(&node).await;
    assert_eq!(here.local.unwrap().value, stricter);
    assert!(writer.is_some(), "it still syncs");
}

// Covers: while what a restore allows can't be told, as when config.toml is
// broken, the choice says why and its key does nothing; stopping without it
// still works.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_nobody_can_judge_cannot_be_chosen() {
    let (machine, mut terminal) = first_to_sync().await;
    terminal.close("Config ·");
    std::fs::write(&machine.sandbox.isolated.config_path, "not = = toml\n").unwrap();
    wait_config(&machine, ConfigFile::Broken).await;
    terminal.command("/machines", "Can't be read");
    terminal.enter("Stop syncing", "Not now: ");
    terminal.key(Key::Char('r'));
    // Had `r` stopped it, the question would be gone and this typed elsewhere.
    terminal.key(Key::Char('w'));
    terminal.sees("stopped syncing on workstation");
    terminal.gone("and restored");
    wait_not_syncing(&machine).await;
}

// Covers: when a machine that syncs can't read its settings any more, the
// page of `/config` that is open says so: the first one why, and a page of
// settings that they can't change, not that it shows all machines' values.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_page_says_when_what_syncs_cannot_be_read() {
    enum Page {
        First,
        Settings,
    }
    for page in [Page::First, Page::Settings] {
        let (machine, mut terminal) = first_to_sync().await;
        if let Page::Settings = page {
            terminal.enter("Questionnaire timeout", "● All machines");
        }
        let config = &machine.sandbox.isolated.config_path;
        let own = std::fs::read_to_string(config).unwrap();
        std::fs::write(config, format!("{own}\nnot = = toml\n")).unwrap();
        wait_config(&machine, ConfigFile::Broken).await;
        if let Page::Settings = page {
            terminal.sees("Synced settings can't change");
            terminal.gone("● All machines");
            terminal.back_to("could not read what syncs:");
        } else {
            terminal.sees("could not read what syncs");
        }
        std::fs::write(config, own).unwrap();
        wait_config(&machine, ConfigFile::Readable).await;
        terminal.gone("could not read what syncs");
    }
}

// Covers: `/config` opened after a hand edit shows the settings as edited, and
// what is wrong with a file that no longer loads, though nothing else asked
// the daemon for them since; on a machine that syncs and on one that doesn't.
// Owner: the TUI over a real daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_opened_after_a_hand_edit_shows_it() {
    for syncs in [false, true] {
        let machine = Machine::start().await;
        prepare(&machine, "workstation", [8, 300]).await;
        if syncs {
            (machine.client)
                .request::<SharedStart>(&SharedStartParams::default())
                .await
                .unwrap();
        }
        let config = &machine.sandbox.isolated.config_path;
        let own = std::fs::read_to_string(config).unwrap();
        let mut terminal = Terminal::open(&machine, 100);

        std::fs::write(config, own.replace("= 300", "= 77")).unwrap();
        terminal.command("/config", "Config ·");
        terminal.enter("Questionnaire timeout", "Permission mode");
        terminal.row_shows("Questionnaire timeout", "77s");
        terminal.back_to("Config ·");
        terminal.clear_search();
        terminal.close("Config ·");

        std::fs::write(config, own.replace("= 300", "= \"never\"")).unwrap();
        terminal.command("/config", "Config ·");
        if syncs {
            terminal.sees("could not read what syncs");
        } else {
            terminal.page_says("`questionnaire.timeout_seconds`:");
            terminal.enter("Questionnaire timeout", "Permission mode");
            // The last that loaded, on the settings' own page.
            terminal.row_shows("Questionnaire timeout", "77s");
            terminal.page_says("the last good ones stay");
        }
    }
}

// Covers: a person who only uses the terminal keeps two machines' settings
// the same. The first machine shares a single change, then the rest of its
// own. The one that joins syncs from the yes on, and changes nothing that
// differs until the person chooses, also when they leave in between and go on
// later. An override goes away in `/config`, a change is made for all
// machines or, after Tab, for one, and a looser permission mode from another
// machine waits for a yes that isn't the first choice. In a conflict, the first
// choice keeps this machine's value through whatever another one picks.
// Owner: the TUI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_syncs_and_settles_settings_from_the_terminal() {
    use SettingValue::{Integer, Text};
    use SharedStatus::{ApprovalRequired, Conflict, Following, Override};
    let (mut workstation, node) = tokio::join!(Machine::serving(), Machine::start());
    prepare(&workstation, "workstation", [8, 300]).await;
    prepare(&node, "node0", [3, 120]).await;
    link(&node, &workstation).await;

    // Syncing is on there, but whoever began it left before anything was
    // shared.
    (workstation.client)
        .request::<SharedStart>(&SharedStartParams::default())
        .await
        .unwrap();
    let mut first = Terminal::open(&workstation, 100);
    first.command("/config", "Config ·");
    first.enter("Provider retries", "Not synced yet");
    first.enter("Provider retries", "on all machines");
    first.key(Key::Backspace);
    first.0.type_into_field("7").unwrap();
    first.key(Key::Enter);
    wait_held(&workstation, RETRIES, Integer(7), Following).await;
    first.back_to("Config ·");
    first.close("Config ·");
    first.command("/machines", "Finish sync setup");
    first.enter("Finish sync setup", "Sync the other");
    // The row a careless Enter takes shares nothing.
    first.key(Key::Enter);
    first.gone("Sync the other");
    // The list comes back as it was, filtered.
    first.key(Key::Enter);
    first.sees("Sync the other");
    first.0.type_into_field("Sync the other").unwrap();
    first.key(Key::Enter);
    wait_held(&workstation, TIMEOUT, Integer(300), Following).await;
    first.gone("Sync the other");

    let own = std::fs::read_to_string(&node.sandbox.isolated.config_path).unwrap();
    let mut left = Terminal::open(&node, 60);
    left.set_up("until you choose");
    left.sees("2 to choose");
    left.back_to("Machines ·");
    left.close("Machines ·");
    left.quit();
    assert_eq!(
        std::fs::read_to_string(&node.sandbox.isolated.config_path).unwrap(),
        own
    );

    let mut joining = Terminal::open(&node, 60);
    joining.command("/machines", "Finish sync setup");
    joining.enter("Finish sync setup", "2 to choose");
    joining.key(Key::Enter);
    joining.sees("Use 7 on node0");
    joining.key(Key::Char('u'));
    wait_held(&node, RETRIES, Integer(7), Following).await;
    joining.sees("1 to choose");
    // `Enter` alone goes on to the next question.
    joining.key(Key::Enter);
    joining.sees("Keep 120s on node0");
    // The first choice keeps the value here, and it was the last one.
    joining.key(Key::Enter);
    // The list below was searched for the row that is gone now.
    joining.sees("Machines ·");
    joining.sees("Stop syncing…");
    joining.gone("to choose");
    wait_held(&node, TIMEOUT, Integer(120), Override).await;

    joining.close("Machines ·");
    joining.command("/config", "Config ·");
    joining.enter("Questionnaire timeout", "● All machines");
    joining.enter("Questionnaire timeout", "Remove override");
    // That page is for all machines, so Tab goes back to the list.
    joining.key(Key::Tab);
    joining.sees("● node0 only");
    joining.sees("Agent ·");
    joining.key(Key::Tab);
    joining.sees("● All machines");
    joining.key(Key::Enter);
    joining.sees("Remove override");
    joining.enter("Remove override", "Agent ·");
    wait_held(&node, TIMEOUT, Integer(300), Following).await;
    joining.back_to("Config ·");
    joining.close("Config ·");

    // Tab, then a change, is an override on workstation.
    first.close("Machines ·");
    first.command("/config", "Config ·");
    first.enter("Provider retries", "Agent ·");
    first.key(Key::Tab);
    first.sees("● workstation only");
    first.enter("Provider retries", "on workstation only");
    first.key(Key::Backspace);
    first.0.type_into_field("9").unwrap();
    first.key(Key::Enter);
    wait_held(&workstation, RETRIES, Integer(9), Override).await;
    assert_eq!(held(&node, RETRIES).await, (Some(Integer(7)), Following));

    // Tab again, and the mode changes on all machines, once each allows it.
    first.key(Key::Tab);
    first.sees("● All machines");
    first.enter("^Permission mode", "Permission mode ·");
    first.enter("Bypass", "Agent ·");
    wait_held(&workstation, MODE, Text("bypass".into()), Following).await;
    wait_held(&node, MODE, Text("supervised".into()), ApprovalRequired).await;

    joining.sees("approval required on node0: permission mode Bypass");
    joining.command("/machines", "Approval required on node0");
    joining.key(Key::Enter);
    joining.sees("Allow Bypass on node0?");
    joining.key(Key::Enter);
    wait_held(&node, MODE, Text("supervised".into()), Override).await;

    // Two values chosen while the machines are apart.
    joining.sees("Stop syncing…");
    joining.close("Machines ·");
    workstation.sleep().await;
    first.change_timeout("240");
    joining.command("/config", "Config ·");
    joining.enter("Questionnaire timeout", "● All machines");
    joining.change_timeout("90");
    wait_held(&workstation, TIMEOUT, Integer(240), Following).await;
    wait_held(&node, TIMEOUT, Integer(90), Following).await;
    workstation.wake().await;
    joining.sees("Conflict");
    joining.key(Key::Enter);
    joining.sees("Keep 90s on node0");
    let before = item(&node, TIMEOUT).await.local.unwrap().revision;
    joining.key(Key::Enter);
    // The daemon settled it, though the value and the conflict stay.
    (node.sandbox)
        .poll_until("the value to be kept", async || {
            let local = item(&node, TIMEOUT).await.local.unwrap();
            (local.revision != before).then_some(())
        })
        .await;
    assert_eq!(held(&node, TIMEOUT).await, (Some(Integer(90)), Conflict));
    first.sees("Conflict");
    first.key(Key::Enter);
    first.sees("Use 240s on all machines");
    first.key(Key::Char('1'));
    wait_held(&workstation, TIMEOUT, Integer(240), Following).await;
    wait_held(&node, TIMEOUT, Integer(90), Override).await;

    joining.back_to("Config ·");
    joining.close("Config ·");
    joining.command("/machines", "Stop syncing…");
    joining.enter("Stop syncing", "Stop on node0 and workstation");
    joining.key(Key::Char('w'));
    wait_not_syncing(&node).await;
    joining.clear_search();
    joining.sees("Experimental");
    assert!(syncs(&workstation).await);
}
