//! Syncing settings from the terminal's `/machines` and `/config`, through
//! the real binary at a real terminal, between linked machines in sandboxed
//! homes, each with its own daemon.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        MeshRename, SharedGet, SharedGetParams, SharedItem, SharedStart, SharedStartParams,
        SharedStatus,
    },
    MeshRenameParams, SettingChange, SettingValue,
};
use rho_tui_pty::{Key, PtyHarness, PtySize, WaitTimeout};

use super::{
    mesh_join::{link, Machine},
    sessions::DEADLINE,
};

const MODE: &str = "behavior.permission_mode";
const RETRIES: &str = "behavior.provider_max_retries";
const TIMEOUT: &str = "questionnaire.timeout_seconds";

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

/// Waits until `machine` holds `value` of `key`, standing as `status`.
async fn wait_held(machine: &Machine, key: &str, value: SettingValue, status: SharedStatus) {
    let expected = (Some(value), status);
    machine
        .sandbox
        .poll_until(&format!("{key} to be {expected:?}"), async || {
            (held(machine, key).await == expected).then_some(())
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

    /// Filters the open list by `text`, which leaves its row selected, and
    /// opens that; `page` is on what it opens.
    fn enter(&mut self, text: &str, page: &str) {
        self.0.type_into_field(text).unwrap();
        self.key(Key::Enter);
        self.sees(page);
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

    /// Changes the timeout of 300 seconds for all machines, from the list its
    /// row is on.
    fn change_timeout(&mut self, seconds: &str) {
        self.enter("Questionnaire timeout", "on all machines");
        for _ in "300".chars() {
            self.key(Key::Backspace);
        }
        self.0.type_into_field(seconds).unwrap();
        self.key(Key::Enter);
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
    joining.enter("Provider retries", "Use 7 on node0");
    joining.key(Key::Char('u'));
    wait_held(&node, RETRIES, Integer(7), Following).await;
    joining.sees("1 to choose");
    // The first choice keeps the value here, and it was the last one.
    joining.enter("Questionnaire timeout", "Keep 120s on node0");
    joining.key(Key::Enter);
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
    for _ in "Provider retries".chars() {
        first.key(Key::Backspace);
    }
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
    for _ in "^Permission mode".chars() {
        first.key(Key::Backspace);
    }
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
    joining.sees("Experimental");
    assert!(syncs(&workstation).await);
}
