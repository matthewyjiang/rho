//! `/login devin`: the Devin CLI's own sign-in, reached from the login
//! picker, with a scripted `devin` on `PATH`.

use std::{os::unix::fs::PermissionsExt, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::acp_e2e;

/// Installs in `home` a `devin` that signs in on `auth login`, recording its
/// arguments, and answers `auth status` and `--version` as Devin CLI
/// 3000.16.16 does. Returns its bin directory and the arguments file.
fn install_fake_devin(home: &IsolatedHome) -> (PathBuf, PathBuf) {
    let bin = home.path().join("fake-devin-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let login_args = bin.join("login-args");
    let signed_in = bin.join("signed-in");
    let devin = bin.join("devin");
    std::fs::write(
        &devin,
        format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
             'auth login'*) printf '%s' \"$*\" > '{args}'; : > '{signed_in}'; exit 0 ;;\n\
             'auth status') if [ -e '{signed_in}' ]; then echo 'Logged in (via Devin).'; else echo 'Not logged in.'; fi; exit 0 ;;\n\
             '--version') echo 'devin 3000.16.16 (37875ab7ce1e)'; exit 0 ;;\n\
             esac\n\
             exit 99\n",
            args = login_args.display(),
            signed_in = signed_in.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&devin, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, login_args)
}

// Covers: /login offers Devin as a row of its own, marked a preview;
// choosing it hands the terminal to `devin auth login`, in the CLI's
// pasted-token flow where no browser can open (over SSH) and its browser
// flow on a desktop, then reports the sign-in the CLI has.
// Owner: interactive login (login_target placement, devin_login handoff).
#[test]
fn login_devin_hands_the_terminal_to_the_devin_cli() {
    for (name, (key, value), expected) in [
        (
            "devin_login_over_ssh",
            ("SSH_CONNECTION", "127.0.0.1 1 127.0.0.1 2"),
            "auth login --force-manual-token-flow",
        ),
        ("devin_login_on_a_desktop", ("DISPLAY", ":0"), "auth login"),
    ] {
        let home = IsolatedHome::new().unwrap();
        let (bin, login_args) = install_fake_devin(&home);
        let plan = RhoLaunchPlan::matrix(
            PathBuf::from(env!("CARGO_BIN_EXE_rho")),
            &home,
            PtySize {
                rows: 28,
                cols: 100,
            },
        )
        .with_env("PATH", acp_e2e::path_with_fake(&bin))
        .with_env(key, value);
        let mut harness = PtyHarness::spawn_named(&plan, name).unwrap();
        harness
            .wait_for_text("gpt-5.5", WaitTimeout::secs(20, "startup"))
            .unwrap();

        harness.submit_text("/login").unwrap();
        harness
            .wait_for_text(
                "Select provider to login",
                WaitTimeout::secs(10, "login group picker"),
            )
            .unwrap();
        harness.type_text("devin").unwrap();
        harness
            .wait_for_text(
                "Devin (agent runtime, preview)",
                WaitTimeout::secs(10, "devin row"),
            )
            .unwrap();
        harness.inject_key(&Key::Enter).unwrap();
        harness
            .wait_for_text(
                "signed in to devin (devin 3000.16.16",
                WaitTimeout::secs(10, "signed in"),
            )
            .unwrap();
        assert_eq!(harness.quit_with_exit_command().unwrap(), 0);

        assert_eq!(
            std::fs::read_to_string(&login_args).unwrap(),
            expected,
            "{name}"
        );
    }
}
