//! What of `rho bot` an agent's shell can't do, through the real binary.

use std::process::Stdio;

use pretty_assertions::assert_eq;

use super::sessions::{Sandbox, DEADLINE};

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
        &["approval", "agents", "posts", "off"],
        &["approval", "agents", "work", "on"],
        &["mode", "agents", "bypass"],
        &["shell", "agents", "on"],
        &["shell", "agents", "off"],
        &["web", "agents", "on"],
        &["web", "agents", "off"],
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
        &["approval", "agents"],
        &["mode", "agents"],
        &["shell", "agents"],
        &["web", "agents"],
        &["access", "agents", "sam", "none"],
        &["can-read", "agents", ".", "--rm"],
    ];
    for args in open {
        // They reach the daemon, which has no bot.
        let said = run("3f2a91c0", args);
        assert!(said.contains("add one with"), "{args:?}: {said}");
    }
}

// Covers: a stale command or singleton watch targets the remaining namesake;
// a bot put before another is back at its old place after a rename.
// Owner: CLI and public daemon protocol across connections and restart.
#[tokio::test]
async fn a_bot_id_survives_rename_but_does_not_transfer_on_removal() {
    use rho_protocol::{
        methods, BotGetParams, BotId, BotOpenParams, BotSetParams, BotState, DaemonNotification,
        Place,
    };

    let sandbox = Sandbox::new();
    let (mut daemon, _) = sandbox.spawn_daemon(sandbox.rho("echo"), &[]).await;
    let run = |args: &[&str]| {
        sandbox
            .rho("echo")
            .arg("bot")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let output = run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let list = || serde_json::from_slice::<BotState>(&ok(&["list", "--json"])).unwrap();
    let add = ["add", "--name", "Robin"];
    ok(&add);
    let (legacy, mut changes) = sandbox.connect_following().await;
    let first = legacy
        .request::<methods::BotGet>(&BotGetParams::default())
        .await
        .unwrap();
    let a = first.bots[0].id.clone();
    assert_eq!(first.bot.as_ref().unwrap().name, "Robin");
    let private = legacy
        .request::<methods::BotOpen>(&BotOpenParams::default())
        .await
        .unwrap();
    ok(&add);
    let both = list();
    assert_eq!(both.bots.len(), 2);
    let b = both
        .bots
        .iter()
        .find(|entry| entry.id != a)
        .unwrap()
        .id
        .clone();
    let ambiguous = run(&["lead", "agents"]);
    assert!(!ambiguous.status.success());
    assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("--id"));
    assert!(!run(&["rm", "--yes"]).status.success());
    assert!(!run(&["--id", "unknown", "rm", "--yes"]).status.success());
    let opened = legacy
        .request::<methods::BotOpen>(&BotOpenParams::default().for_bot(b.clone()))
        .await
        .unwrap();
    assert_ne!(private.session, opened.session);
    let place = |state: &BotState, id: &BotId| {
        let entry = state.bots.iter().find(|entry| entry.id == *id).unwrap();
        entry.bot.as_ref().unwrap().place.clone().unwrap()
    };
    let before = Place::between(None, Some(&place(&both, &a)), b.as_str()).unwrap();
    legacy
        .request::<methods::BotSet>(&BotSetParams::at_place(before.clone()).for_bot(b.clone()))
        .await
        .unwrap();
    ok(&["--id", b.as_str(), "set", "--name", "Finch"]);
    ok(&["--id", a.as_str(), "rm", "--yes"]);
    assert!(!run(&["--id", a.as_str(), "rm", "--yes"]).status.success());
    let stale = BotSetParams::new(Some("wrong".into()), None);
    assert!(legacy.request::<methods::BotSet>(&stale).await.is_err());
    let after = list();
    let [survivor] = after.bots.as_slice() else {
        panic!("{after:?}")
    };
    assert_eq!(survivor.id, b);
    assert_eq!(survivor.bot.as_ref().unwrap().name, "Finch");
    assert_eq!(place(&after, &b), before);
    assert_eq!(
        survivor.bot.as_ref().unwrap().chat.as_ref(),
        Some(&opened.session)
    );
    tokio::time::timeout(DEADLINE, async {
        while let Some(event) = changes.recv().await {
            if let DaemonNotification::BotChanged(update) = event {
                assert!(update
                    .bot
                    .as_ref()
                    .is_none_or(|bot| bot.chat.as_ref() != Some(&opened.session)));
                if update.bots == after.bots {
                    return;
                }
            }
        }
        panic!("watch closed before removal");
    })
    .await
    .expect("the surviving bot alone on the original watch");
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let _client = sandbox.start_daemon("echo").await;
    assert_eq!(list().bots, after.bots);
}

// Covers: the terminal changing another setting of a channel, a repeat
// withdrawing what waits for an answer, or shell access said to be on where
// it isn't
// Owner: `rho bot`, with a daemon that never signs in to Discord
#[tokio::test]
async fn the_terminal_changes_one_setting_of_a_channel() {
    let sandbox = Sandbox::new();
    // One daemon makes the private folder that the next finds the bot in.
    let (mut first, _) = sandbox.spawn_daemon(sandbox.rho("echo"), &[]).await;
    first.kill().unwrap();
    first.wait().unwrap();
    let state = sandbox.isolated.rho_home().join("daemon");
    let saved = serde_json::json!({"bot": {"name": "Pip", "face": "chat", "discord": {
        "application": "9", "account": "2", "owner": {"id": "1", "name": "matt"},
        "channels": {"100": {
            "name": "agents", "server": {"id": "50", "name": "Lab"}, "accounts": {},
            "can_read": [], "noticed": "1", "waiting": [], "talk": null, "earlier": [],
            "answering": null, "to_say": [], "limits": {"bot_turns": 0, "told_bots": false}
        }}
    }}});
    std::fs::write(state.join("bot.json"), saved.to_string()).unwrap();
    let _daemon = sandbox.start_daemon("echo").await;
    let end = |args: &[&str]| {
        let mut rho = sandbox.rho("echo");
        rho.env_remove("RHO_SESSION_ID").arg("bot").args(args);
        rho.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };
    let run = |args: &[&str]| {
        let done = end(args);
        let why = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{args:?}: {why}");
        done.stdout
    };
    let agents = || {
        let state: rho_protocol::BotState =
            serde_json::from_slice(&run(&["list", "--json"])).unwrap();
        let bot = state.bots[0].bot.clone().unwrap();
        bot.discord.unwrap().channels.remove(0)
    };
    let settings = || {
        let channel = agents();
        [channel.work_approval, channel.post_approval].map(Option::unwrap)
    };
    let [work, posts] = settings();
    assert!(work.required && posts.required);
    run(&["approval", "agents", "posts", "off"]);
    let [same, posts] = settings();
    assert!(same == work && !posts.required);
    run(&["approval", "agents", "work", "off"]);
    let [work, same] = settings();
    assert!(same == posts && !work.required);
    run(&["approval", "agents", "work", "off"]);
    run(&["approval", "agents"]);
    assert_eq!(settings(), [work.clone(), posts.clone()]);
    for (args, allowed) in [
        (&["web", "agents"][..], false),
        (&["web", "agents", "on"], true),
        (&["web", "agents"], true),
        (&["web", "agents", "off"], false),
    ] {
        run(args);
        assert_eq!(agents().web_access, Some(allowed), "{args:?}");
    }
    run(&["mode", "agents", "allow_edits"]);
    run(&["mode", "agents"]);
    let mode = rho_protocol::PermissionMode::AllowEdits;
    assert_eq!(agents().default_mode, Some(mode));

    run(&["shell", "agents"]);
    assert_eq!(agents().shell_access, Some(false));
    // Refused where there is no sandbox, which CI has on Linux.
    let allowed = end(&["shell", "agents", "on"]).status.success();
    let has_to = cfg!(target_os = "linux") && std::env::var_os("CI").is_some();
    assert!(allowed || !has_to);
    assert_eq!(agents().shell_access, Some(allowed));
    run(&["shell", "agents", "off"]);
    assert_eq!(agents().shell_access, Some(false));
    assert_eq!(settings(), [work, posts]);
}
