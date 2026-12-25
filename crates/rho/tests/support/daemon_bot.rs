//! The switch that keeps the bot out of a release until it is whole, and
//! what of `rho bot` an agent's shell can't do, through the real binary.

use std::process::Stdio;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AgentsList, BotGet},
    AgentsListParams, Bot, BotFace, BotGetParams, BotState, ClientError, DaemonFeature, ErrorCode,
};

use super::sessions::Sandbox;

/// A bot that is not on Discord, so that nothing is connected.
const SAVED: &str = r#"{"bot":{"name":"probe","face":"cat"}}"#;

// Covers: without the switch a bot that is there already would be offered,
// its file read or changed, or its agent listed; with it, a daemon that a
// command starts would have no bot, since it keeps only some of that
// command's variables.
// Owner: daemon host
#[tokio::test]
async fn the_bot_is_there_only_with_its_switch() {
    for (switch, has_bot) in [(None, false), (Some("0"), false), (Some("1"), true)] {
        let sandbox = Sandbox::new();
        let state = sandbox.isolated.rho_home().join("daemon");
        std::fs::create_dir_all(&state).unwrap();
        // Rho takes no state folder that others can read.
        #[cfg(unix)]
        std::fs::set_permissions(&state, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let file = state.join("bot.json");
        std::fs::write(&file, SAVED).unwrap();
        let rho = || {
            let mut rho = sandbox.rho("echo");
            rho.env_remove("RHO_UNRELEASED_BOT");
            rho.envs(switch.map(|value| ("RHO_UNRELEASED_BOT", value)));
            rho
        };

        assert!(rho().args(["daemon", "start"]).status().unwrap().success());
        let client = sandbox.connect().await;
        let answer = client.request::<BotGet>(&BotGetParams::default()).await;
        let command = rho().arg("bot").stdout(Stdio::piped()).output().unwrap();

        assert_eq!(
            client.daemon_features().contains(&DaemonFeature::Bot),
            has_bot,
            "{switch:?}"
        );
        assert_eq!(command.status.success(), has_bot, "{switch:?}");
        match answer {
            Ok(state) if has_bot => {
                assert_eq!(
                    state,
                    BotState::new(
                        Some(Bot::new("probe", BotFace::Cat, None, None)),
                        /*removal_waits*/ None
                    )
                );
            }
            Err(ClientError::Rpc { error, .. }) if !has_bot => {
                assert_eq!(error.error_code(), Some(ErrorCode::MethodNotFound));
            }
            answer => panic!("{switch:?}: {answer:?}"),
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), SAVED);

        let here = AgentsListParams::default();
        let listed = client.request::<AgentsList>(&here).await.unwrap();
        let bots = listed.agents.iter().any(|agent| agent.id == "bot");
        assert_eq!(bots, has_bot, "{switch:?}");
    }
}

// Covers: an agent talked into it lets someone ask the bot, or the bot read
// a folder, or removes it; or can't take access away
// Owner: `rho bot`
#[tokio::test]
async fn an_agents_shell_gives_nobody_access() {
    let sandbox = Sandbox::new();
    let state = sandbox.isolated.rho_home().join("daemon");
    let run = |session: &str, args: &[&str]| {
        let mut rho = sandbox.rho("echo");
        rho.env("RHO_UNRELEASED_BOT", "1");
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
