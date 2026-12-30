use std::{
    sync::{mpsc, Arc, RwLock},
    time::Duration,
};

use clap::Parser as _;
use pretty_assertions::assert_eq;
use rho_providers::model::ModelError;

use super::{
    is_interactive_startup_unavailable_error, parse_first_run_override, runtime, Cli, SetupEntry,
};
use rho_daemon_records::in_place;

// Covers: missing credentials or an unsupported provider must not abort
// interactive startup; the TUI opens so the user can log in or switch.
// Owner: app bootstrap policy
#[test]
fn provider_setup_errors_are_nonfatal_for_interactive_startup() {
    for (case, error) in [
        (
            "missing credentials",
            ModelError::missing_credentials("missing SpaceXSI API key"),
        ),
        (
            "unsupported provider",
            ModelError::UnsupportedProvider("anthropic".into()),
        ),
    ] {
        assert!(is_interactive_startup_unavailable_error(&error), "{case}");
    }
}

/// The override has to be able to name a step. A configured machine already
/// lists models, so an on/off flag would always land on the model step and
/// leave the provider menu unreachable.
#[test]
fn the_first_run_override_selects_a_setup_step() {
    let cases = [
        ("", None),
        ("0", None),
        ("false", None),
        ("no", None),
        ("signin", Some(SetupEntry::SignIn)),
        ("sign-in", Some(SetupEntry::SignIn)),
        ("login", Some(SetupEntry::SignIn)),
        ("  SignIn  ", Some(SetupEntry::SignIn)),
        ("model", Some(SetupEntry::ChooseModel)),
        ("models", Some(SetupEntry::ChooseModel)),
        ("MODEL", Some(SetupEntry::ChooseModel)),
        ("1", Some(SetupEntry::Auto)),
        ("true", Some(SetupEntry::Auto)),
        ("yes please", Some(SetupEntry::Auto)),
    ];

    for (value, expected) in cases {
        assert_eq!(
            parse_first_run_override(value),
            expected,
            "override value {value:?}"
        );
    }
}

// Covers: with as many turns waiting for a disk that hangs as tokio has
// threads by default, the daemon answers nobody until the disk goes on.
// Owner: app startup.
#[test]
fn a_daemon_with_hundreds_of_turns_blocked_goes_on_answering() {
    let cli = Cli::try_parse_from(["rho", "daemon", "run"]).unwrap();
    let runtime = runtime(&cli).unwrap();
    // Tokio's default is 512 beside its workers.
    let turns = 600 + runtime.metrics().num_workers();
    let disk = Arc::new(RwLock::new(()));
    let hangs = disk.write().unwrap();
    let (blocks, blocked) = mpsc::channel();
    for _ in 0..turns {
        let (disk, blocks) = (Arc::clone(&disk), blocks.clone());
        runtime.spawn(async move {
            in_place(|| {
                blocks.send(()).unwrap();
                drop(disk.read());
            });
        });
    }

    let waits = (0..turns).take_while(|_| blocked.recv_timeout(Duration::from_secs(30)).is_ok());
    let waiting = waits.count();
    let (answers, answered) = mpsc::channel();
    runtime.spawn(async move { answers.send(()) });
    let answer = answered.recv_timeout(Duration::from_secs(30));
    drop(hangs);

    assert_eq!((waiting, answer), (turns, Ok(())));
}
