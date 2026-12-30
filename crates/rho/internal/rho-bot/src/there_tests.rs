use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity};

use super::{still_runs, FolderThere};
use rho_other_agents::permission::PermissionMode;

// Covers: a model that names a folder beside the allowed one, or a Windows
// machine's in either way of writing it
// Owner: pure unit
#[test]
fn a_path_is_in_the_folder_or_is_not_its() {
    let folder = |path: &str| FolderThere {
        machine: DaemonIdentity::new(
            DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap(),
            "workstation",
        ),
        path: path.to_owned(),
        shown: "~/shop".to_owned(),
        lead: None,
    };
    let (unix, windows) = ("/home/matt/shop", r"C:\code\shop");
    for (folder_path, path, relative) in [
        (unix, "/home/matt/shop", Some(None)),
        (unix, "/home/matt/shop/", Some(None)),
        (unix, "/home/matt/shop/src/a.rs", Some(Some("src/a.rs"))),
        (unix, "/home/matt/shop-secret/a.rs", None),
        (unix, "~/shop/src/a.rs", Some(Some("src/a.rs"))),
        (unix, "~/shops", None),
        (unix, "/home/matt", None),
        (unix, r"/home/matt/shop\a.rs", None),
        (windows, r"C:\code\shop\src\a.rs", Some(Some("src/a.rs"))),
        (windows, "C:/code/shop/src/a.rs", Some(Some("src/a.rs"))),
        (windows, r"c:\code\shop\src\a.rs", Some(Some("src/a.rs"))),
        (windows, r"C:\code\shops", None),
    ] {
        let relative = relative.map(|path: Option<&str>| path.map(str::to_owned));
        assert_eq!(folder(folder_path).relative(path), relative, "{path}");
    }
}

// Covers: work approved in Auto or Allow edits starting on a machine that is
// stricter or lost its classifier since, or saved Supervised work refused by one that has one
// Owner: the bot's check of a linked machine
#[test]
fn work_looser_than_supervised_needs_the_machine_to_say_auto_again() {
    use rho_protocol::PermissionMode as Now;
    for (approved, now, runs) in [
        (PermissionMode::Auto, Now::Auto, true),
        (PermissionMode::Auto, Now::Supervised, false),
        (PermissionMode::AllowEdits, Now::Auto, true),
        (PermissionMode::AllowEdits, Now::Supervised, false),
        (PermissionMode::Supervised, Now::Auto, true),
        (PermissionMode::Supervised, Now::Bypass, true),
    ] {
        assert_eq!(still_runs(approved, now), runs, "{approved} {now:?}");
    }
}

// Covers: a read returning after the channel lost the folder it named.
// Owner: bot admission on both sides of a linked read.
#[tokio::test]
async fn a_withdrawn_folder_withholds_even_a_successful_read() {
    use crate::test_support::{channel_session, CHANNEL};
    use rho_protocol::{BotLinkedReadResponse, BotReadTool};

    let (_fake, session) = channel_session().await;
    let bots = session.bots();
    bots.change_channel(CHANNEL, |channel| {
        channel.can_read_there.push(FolderThere {
            machine: DaemonIdentity::new(
                DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap(),
                "workstation",
            ),
            path: "/home/matt/shop".to_owned(),
            shown: "~/shop".to_owned(),
            lead: None,
        });
    });
    let args = serde_json::json!({"path": "workstation:~/shop/stock"});
    let read = || session.named_there(BotReadTool::ReadFile, &args).unwrap();
    let pending = read();
    let stale = read();
    let answer = session
        .read_there(pending, 128, async |_, params| {
            assert_eq!(params.max_bytes, 128);
            bots.change_channel(CHANNEL, |channel| channel.can_read_there.clear());
            Ok(BotLinkedReadResponse::Read {
                content: "private".to_owned(),
            })
        })
        .await;
    let denied = session
        .read_there(stale, 128, async |_, _| panic!("sent a withdrawn read"))
        .await;
    assert_eq!(answer.unwrap_err(), denied.unwrap_err());
}
