//! `/machines` in the real TUI, on the machines of `daemon_machines`: three
//! sandboxed homes, each with its own daemon and bridge on loopback, and a
//! stand-in `ssh`.

use std::{fs, os::unix::fs::PermissionsExt as _};

use pretty_assertions::assert_eq;
use rho_protocol::{methods::MeshList, LinkState, LinkedMachine, MeshListParams, PermissionMode};
use rho_tui_pty::{Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::{machines::Machine, sessions::DEADLINE};

/// The key the host `lab` shows.
const LAB_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIEIcKQvIW7kHhQZ3xLwRz8nNh0Q1mJvYk1mXl8q0a5d";

/// An `ssh` to a host that is new, then takes no key of the person's, and
/// then, once `ssh.sh` is beside it, runs the command.
fn ssh_to_a_new_host(machine: &Machine) {
    let script = format!(
        r#"#!/bin/sh
here=$(dirname "$0")
known=$HOME/.ssh/known_hosts
case "$*" in
  "-G "*)
    printf '%s\n' "stricthostkeychecking ask" "globalknownhostsfile $HOME/none" "userknownhostsfile $known $HOME/.ssh/known_hosts2"
    exit 0
    ;;
  *StrictHostKeyChecking=accept-new*)
    for option; do
      case "$option" in UserKnownHostsFile=*) files=${{option#*=}} ;; esac
    done
    new=${{files#\"}}
    echo 'lab {LAB_KEY}' >"${{new%%\"*}}"
    exit 255
    ;;
esac
if ! grep -qs '^lab ' "$known"; then echo 'Host key verification failed.' >&2; exit 255; fi
if [ ! -f "$here/ssh.sh" ]; then echo 'lab: Permission denied (publickey).' >&2; exit 255; fi
while [ "$1" != -- ]; do shift; done
shift 2
. "$here/ssh.sh"
"#
    );
    let path = machine.bin.join("ssh");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let folder = machine.sandbox.isolated.home.join(".ssh");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("config"), "Host *\n  User me\nHost lab\n").unwrap();
}

/// The TUI at a terminal on `machine`.
fn tui(machine: &Machine) -> PtyHarness {
    let size = PtySize {
        rows: 32,
        cols: 100,
    };
    let plan = RhoLaunchPlan::matrix(env!("CARGO_BIN_EXE_rho"), &machine.sandbox.isolated, size)
        .with_env("PATH", super::machines::path_with(&machine.bin));
    PtyHarness::spawn_named(&plan, "machines").unwrap()
}

/// Waits until the screen shows `text`.
fn see(tui: &mut PtyHarness, text: &str) {
    tui.wait_for_text(text, WaitTimeout::secs(DEADLINE.as_secs(), "machines"))
        .unwrap();
}

/// Deletes `filter`, typed on the open page.
fn clear(tui: &mut PtyHarness, filter: &str) {
    for _ in filter.chars() {
        tui.inject_key(&Key::Backspace).unwrap();
    }
}

async fn listed(machine: &Machine) -> Vec<LinkedMachine> {
    machine
        .client
        .request::<MeshList>(&MeshListParams::default())
        .await
        .unwrap()
        .machines
}

/// The names of the machines linked with `machine` that are online or about
/// to be.
async fn linked_names(machine: &Machine) -> Vec<String> {
    (listed(machine).await.into_iter())
        .filter(|machine| {
            matches!(
                machine.state,
                LinkState::Online { .. } | LinkState::Connecting
            )
        })
        .map(|machine| machine.name)
        .collect()
}

// Covers: a person who only uses the terminal links a machine from
// `/machines`: an unknown ssh host key is shown, and saved only once they
// say so, not by a key meant for the page before nor by typed text; a
// rejected ssh key is named with what fixes it; and `Retry` then links the
// machine with this one and, as they chose, with the machine this one is
// linked with. Lowering what it may do, and unlinking it, then hold on this
// machine; and a link code shown here then links it again.
// Owner: interactive TUI, through three real daemons and bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_is_linked_and_restricted_and_unlinked_from_the_terminal() {
    let (workstation, mac, lab) = tokio::join!(
        Machine::listening("workstation"),
        Machine::listening("mac"),
        Machine::listening("lab"),
    );
    let minted: serde_json::Value =
        serde_json::from_str(&workstation.said(&["link", "--json"]).await).unwrap();
    mac.said(&["link", minted["pairing"].as_str().unwrap()])
        .await;
    ssh_to_a_new_host(&workstation);
    let known_hosts = workstation.sandbox.isolated.home.join(".ssh/known_hosts");
    let mut tui = tui(&workstation);

    // The harness waits on the terminal, which blocks this worker.
    tokio::task::block_in_place(|| {
        see(&mut tui, "grok-fixture");
        tui.submit_text("/machines").unwrap();
        see(&mut tui, "Full access");
        tui.type_into_field("Link").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "SSH hosts");
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Link to workstation and mac");
        tui.inject_key(&Key::Enter).unwrap();
        // `Enter`, pressed to go back just after the link failed, does.
        see(&mut tui, "Review host key…");
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "SSH hosts");
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Link to workstation and mac");
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Review host key…");
        tui.inject_key(&Key::Down).unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "SHA256:");
        // Typed or pasted text answers nothing, and `Enter` alone says no.
        for typed in ['t', ' ', 'n'] {
            tui.inject_key(&Key::Char(typed)).unwrap();
        }
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Review host key…");
    });
    assert!(!known_hosts.exists(), "saved before the person said yes");
    tokio::task::block_in_place(|| {
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "SHA256:");
        tui.inject_key(&Key::Down).unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Review failure…");
        // The row selected before is gone, so none is.
        tui.inject_key(&Key::Down).unwrap();
        tui.inject_key(&Key::Down).unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "ssh-copy-id lab");
    });
    assert_eq!(
        fs::read_to_string(&known_hosts).unwrap(),
        format!("lab {LAB_KEY}\n")
    );

    workstation.ssh_to(&lab);
    tokio::task::block_in_place(|| {
        tui.inject_key(&Key::Char('r')).unwrap();
        // Both rows: this machine's and mac's.
        tui.wait_for_screen(
            "linked with both",
            WaitTimeout::secs(DEADLINE.as_secs(), "machines"),
            |screen| screen.contents().matches(" Linked").count() == 2,
        )
        .unwrap();
    });
    assert_eq!(linked_names(&mac).await, ["lab", "workstation"]);
    assert_eq!(linked_names(&workstation).await, ["lab", "mac"]);

    tokio::task::block_in_place(|| {
        tui.inject_key(&Key::Esc).unwrap();
        see(&mut tui, "SSH hosts");
        tui.inject_key(&Key::Esc).unwrap();
        // The page kept its filter.
        see(&mut tui, "Machines · Type");
        clear(&mut tui, "Link");
        see(&mut tui, "This machine");
        tui.type_into_field("lab").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Unlink…");
        tui.type_into_field("Access to workstation").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "No sessions");
        tui.type_into_field("Plan").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "changed what lab may do");
    });
    let may_here = (listed(&workstation).await.into_iter())
        .find(|machine| machine.name == "lab")
        .unwrap()
        .may_here;
    assert_eq!(
        (
            may_here.sessions,
            may_here.max_permission_mode,
            may_here.folders
        ),
        (true, PermissionMode::Plan, None)
    );
    tokio::task::block_in_place(|| {
        tui.inject_key(&Key::Esc).unwrap();
        see(&mut tui, "lab · Type");
        clear(&mut tui, "Access to workstation");
        see(&mut tui, "Unlink…");
        tui.type_into_field("Unlink").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Keep lab linked");
        tui.inject_key(&Key::Char('u')).unwrap();
        see(&mut tui, "unlinked lab");
    });
    assert_eq!(linked_names(&workstation).await, ["mac"]);

    let code = tokio::task::block_in_place(|| {
        see(&mut tui, "Machines · Type");
        clear(&mut tui, "lab");
        tui.type_into_field("Link").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "SSH hosts");
        tui.type_into_field("Show").unwrap();
        tui.inject_key(&Key::Enter).unwrap();
        see(&mut tui, "Don't share it.");
        // The code takes more than one row.
        let screen = tui.screen().contents();
        let from = screen.find("rho_pair_").unwrap();
        let code = screen[from..].split("--all").next().unwrap();
        code.split_whitespace().collect::<String>()
    });
    lab.said(&["link", &code]).await;
    tokio::task::block_in_place(|| see(&mut tui, "linked workstation and lab"));
    assert_eq!(linked_names(&workstation).await, ["lab", "mac"]);
}
