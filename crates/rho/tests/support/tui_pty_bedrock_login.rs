//! Leaving rho during Bedrock's AWS login.

use std::{os::unix::fs::PermissionsExt, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};

use super::acp_e2e;

// Covers: submitting the region starts the AWS login at once, which saves
// the new profile for the daemon, and quitting rho while the AWS CLI still
// runs puts back the working profile and region.
// Owner: TUI Bedrock login
#[test]
fn quitting_during_an_aws_login_puts_back_the_profile() {
    let home = IsolatedHome::new().unwrap();
    let working = "\n[providers.aws-bedrock]\nregion = \"us-west-2\"\nprofile = \"work\"\n";
    let config = std::fs::read_to_string(&home.config_path).unwrap() + working;
    std::fs::write(&home.config_path, config).unwrap();
    let table = || {
        let config = std::fs::read_to_string(&home.config_path).unwrap();
        let config: toml::Table = config.parse().unwrap();
        config["providers"]["aws-bedrock"].clone()
    };
    let before = table();

    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let aws = bin.join("aws");
    std::fs::write(&aws, "#!/bin/sh\nexec sleep 1000\n").unwrap();
    std::fs::set_permissions(&aws, std::fs::Permissions::from_mode(0o755)).unwrap();
    let plan = RhoLaunchPlan::matrix(
        PathBuf::from(env!("CARGO_BIN_EXE_rho")),
        &home,
        PtySize {
            rows: 28,
            cols: 100,
        },
    )
    .with_env("PATH", acp_e2e::path_with_fake(&bin));
    let mut harness = PtyHarness::spawn_named(&plan, "bedrock_login_quit").unwrap();
    harness
        .wait_for_text("gpt-5.5", WaitTimeout::secs(20, "startup"))
        .unwrap();

    harness.submit_text("/login aws-login").unwrap();
    harness
        .wait_for_text("enter the AWS profile", WaitTimeout::secs(10, "profile"))
        .unwrap();
    // The field holds `work`.
    harness.type_into_field("-other").unwrap();
    harness.inject_key(&Key::Enter).unwrap();
    harness
        .wait_for_text("enter the AWS region", WaitTimeout::secs(10, "region"))
        .unwrap();
    harness.inject_key(&Key::Enter).unwrap();
    harness
        .wait_for_text("starting AWS login", WaitTimeout::secs(10, "the login"))
        .unwrap();
    assert_eq!(table()["profile"].as_str(), Some("work-other"));

    harness.quit_with_ctrl_c().unwrap();
    assert_eq!(table(), before);
}
