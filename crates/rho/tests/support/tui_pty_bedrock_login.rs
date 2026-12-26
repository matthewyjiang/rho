//! Bedrock's AWS login in the TUI: leaving rho during it, and a turn after it
//! expired.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_tui_pty::{
    write_program, IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout,
};

use super::acp_e2e;

/// Installs an `aws` with `body` and returns its folder.
fn stand_in_aws(home: &IsolatedHome, body: &str) -> PathBuf {
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let aws = bin.join("aws");
    write_program(&aws, &format!("#!/bin/sh\n{body}\n"));
    bin
}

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

    let bin = stand_in_aws(&home, "exec sleep 1000");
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

// Covers: a turn that fails because the AWS login expired names the TUI's own
// command to sign in again, which the daemon's message leaves to its clients.
// Owner: TUI rows of failed turns
#[test]
fn a_turn_after_the_aws_login_expired_names_the_login_command() {
    let home = IsolatedHome::new().unwrap();
    std::fs::write(
        &home.config_path,
        r#"web_search.mode = "off"

[model]
provider = "aws-bedrock"
model = "us.anthropic.claude-haiku-4-5-20251001-v1:0"
auth = "aws-login"

[providers.aws-bedrock]
region = "us-west-2"
profile = "work"

[behavior]
credential_store = "file"
permission_mode = "bypass"
"#,
    )
    .unwrap();
    let bin = stand_in_aws(
        &home,
        "echo 'Error when retrieving token from sso: Token has expired and refresh failed' >&2; exit 255",
    );
    let mut plan = RhoLaunchPlan::matrix(
        PathBuf::from(env!("CARGO_BIN_EXE_rho")),
        &home,
        // Wide enough that the row does not wrap.
        PtySize {
            rows: 28,
            cols: 200,
        },
    )
    .with_env("PATH", acp_e2e::path_with_fake(&bin));
    // The turn must reach Bedrock's provider, not the fixture one.
    plan.env.retain(|(name, _)| name != "RHO_TUI_TEST_MODE");
    let mut harness = PtyHarness::spawn_named(&plan, "bedrock_login_expired").unwrap();
    harness
        .wait_for_text("Type a message", WaitTimeout::secs(20, "startup"))
        .unwrap();
    harness.submit_text("hello").unwrap();
    harness
        .wait_for_text(
            "expired. Sign in to AWS Bedrock again. To sign in, run /login aws-bedrock",
            WaitTimeout::secs(20, "the failed turn"),
        )
        .unwrap();
    harness.quit_with_ctrl_c().unwrap();
}
