//! What of `rho bot` an agent's shell can't do, through the real binary.

use std::process::Stdio;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{BotGet, BotOpen},
    BotGetParams, BotOpenParams, Client, SessionId,
};

use super::sessions::{Sandbox, DEADLINE};

/// The private chat of a bot it adds to a machine with none.
pub(super) async fn new_bots_chat(sandbox: &Sandbox, client: &Client) -> SessionId {
    let mut add = sandbox.rho("tool-call");
    let added = add.args(["bot", "new", "Pip"]).output().unwrap();
    assert!(added.status.success(), "{added:?}");
    let roster = client.request::<BotGet>(&BotGetParams::default()).await;
    let bot = roster.unwrap().bots.remove(0).id;
    let opened = client.request::<BotOpen>(&BotOpenParams::new(bot)).await;
    opened.unwrap().session
}

// Covers: an agent talked into it adds or removes a bot, or opens its settings
// Owner: `rho bot`
#[tokio::test]
async fn an_agents_shell_changes_no_bot() {
    let sandbox = Sandbox::new();
    let state = sandbox.isolated.rho_home().join("daemon");
    for args in [&["new", "Pip"][..], &["remove", "--yes"], &["settings"]] {
        // Whatever the variable holds.
        for session in ["", "3f2a91c0"] {
            let mut rho = sandbox.rho("echo");
            rho.env("RHO_SESSION_ID", session);
            rho.arg("bot").args(args).stderr(Stdio::piped());
            let said = String::from_utf8(rho.output().unwrap().stderr).unwrap();
            let is_refused = said.starts_with("Error: An agent can't ");
            assert!(is_refused, "{args:?}: {said}");
        }
    }
    assert!(!state.join("bot.json").exists());
}

// Covers: a stale command targets the remaining namesake;
// a bot put before another is back at its old place after a rename.
// Owner: CLI and public daemon protocol across connections and restart.
#[tokio::test]
async fn a_bot_id_survives_rename_but_does_not_transfer_on_removal() {
    use rho_protocol::{methods, BotId, BotSetParams, BotState, DaemonNotification, Place};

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
    let add = ["new", "Robin"];
    ok(&add);
    let (client, mut changes) = sandbox.connect_following().await;
    let first = client
        .request::<methods::BotGet>(&BotGetParams::default())
        .await
        .unwrap();
    let a = first.bots[0].id.clone();
    assert_eq!(first.bots[0].bot.as_ref().unwrap().name, "Robin");
    let private = client
        .request::<methods::BotOpen>(&BotOpenParams::new(a.clone()))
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
    assert!(!run(&["remove", "--yes"]).status.success());
    assert!(!run(&["--id", "unknown", "remove", "--yes"])
        .status
        .success());
    let opened = client
        .request::<methods::BotOpen>(&BotOpenParams::new(b.clone()))
        .await
        .unwrap();
    assert_ne!(private.session, opened.session);
    let place = |state: &BotState, id: &BotId| {
        let entry = state.bots.iter().find(|entry| entry.id == *id).unwrap();
        entry.bot.as_ref().unwrap().place.clone().unwrap()
    };
    let before = Place::between(None, Some(&place(&both, &a)), b.as_str()).unwrap();
    client
        .request::<methods::BotSet>(&BotSetParams::at_place(b.clone(), before.clone()))
        .await
        .unwrap();
    let renamed = BotSetParams::new(b.clone(), Some("Finch".into()), None);
    client.request::<methods::BotSet>(&renamed).await.unwrap();
    ok(&["--id", a.as_str(), "remove", "--yes"]);
    assert!(!run(&["--id", a.as_str(), "remove", "--yes"])
        .status
        .success());
    let stale = BotSetParams::new(a.clone(), Some("wrong".into()), None);
    assert!(client.request::<methods::BotSet>(&stale).await.is_err());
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
                if update == after {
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
    let _next = sandbox.start_daemon("echo").await;
    assert_eq!(list(), after);
}
