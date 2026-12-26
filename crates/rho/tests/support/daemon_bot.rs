//! What of `rho bot` an agent's shell can't do, through the real binary.

use std::process::Stdio;

use super::sessions::Sandbox;

// Covers: an agent talked into it lets someone ask the bot, or the bot read
// a folder, or removes it; or can't take access away
// Owner: `rho bot`
#[tokio::test]
async fn an_agents_shell_gives_nobody_access() {
    let sandbox = Sandbox::new();
    let state = sandbox.isolated.rho_home().join("daemon");
    let run = |session: &str, args: &[&str]| {
        let mut rho = sandbox.rho("echo");
        rho.env("RHO_SESSION_ID", session);
        rho.arg("bot").args(args).stderr(Stdio::piped());
        let done = rho.output().unwrap();
        String::from_utf8(done.stderr).unwrap()
    };
    let is_refused = |said: &str| said.starts_with("Error: An agent can't ");
    let refused: &[&[&str]] = &[
        &["add", "--name", "Pip"],
        &["add", "discord"],
        &["rm"],
        &["channel", "add"],
        &["channel", "add", "agents"],
        &["channel", "rm", "agents"],
        &["access", "agents", "sam", "ask"],
        &["access", "agents", "sam", "work"],
        &["can-read", "agents", "."],
        &["lead", "agents"],
        &["lead", "agents", "3f2a91c0"],
        &["lead", "agents", "--rm"],
    ];
    for args in refused {
        // Whatever the variable holds.
        for session in ["", "3f2a91c0"] {
            let said = run(session, args);
            assert!(is_refused(&said), "{args:?}: {said}");
        }
    }
    assert!(!state.join("bot.json").exists());

    let open: &[&[&str]] = &[
        &["set", "--name", "Pip"],
        &["channel"],
        &["access", "agents"],
        &["access", "agents", "sam", "none"],
        &["can-read", "agents", ".", "--rm"],
    ];
    for args in open {
        // They reach the daemon, which has no bot.
        let said = run("3f2a91c0", args);
        assert!(said.contains("add one with"), "{args:?}: {said}");
    }
}
