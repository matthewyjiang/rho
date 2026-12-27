use pretty_assertions::assert_eq;
use rho_protocol::PermissionMode as Wire;
use serde_json::{json, Value};

use super::{
    super::{
        test_support::{Fake, CHANNEL, JOHN},
        Bots, Part, Refused,
    },
    *,
};

// Covers: work in Plan, in more than the asker's limit, in Auto where that
// can't run, or on a linked machine in more than it says or than Auto
// Owner: pure unit
#[test]
fn work_runs_in_the_limit_where_it_can() {
    use PermissionMode::{AllowEdits, Auto, Bypass, Plan, Supervised};
    for (chosen, runs_auto, there, limit, runs_in) in [
        (None, true, None, Auto, Auto),
        (None, false, None, Auto, Supervised),
        (Some(Supervised), true, None, Auto, Auto),
        (Some(Plan), true, None, Auto, Plan),
        // Only Auto needs a classifier.
        (Some(Supervised), false, None, Bypass, Bypass),
        (None, false, None, AllowEdits, AllowEdits),
        (None, true, None, Supervised, Supervised),
        (Some(Plan), true, None, Bypass, Plan),
        // Whatever this machine can run.
        (None, false, Some(Auto), Auto, Auto),
        (Some(Supervised), true, Some(Auto), Auto, Auto),
        (None, true, Some(Supervised), Auto, Supervised),
        (None, true, Some(AllowEdits), Auto, Supervised),
        (None, true, Some(Bypass), Auto, Supervised),
        (Some(Auto), true, Some(Bypass), Auto, Supervised),
        (None, true, Some(Plan), Auto, Plan),
        (Some(Plan), true, Some(Auto), Auto, Plan),
        (None, true, Some(Auto), Bypass, Auto),
        (None, true, Some(Bypass), Bypass, Supervised),
        (None, true, Some(Auto), AllowEdits, AllowEdits),
        (None, true, Some(Supervised), AllowEdits, Supervised),
    ] {
        let modes = Modes {
            chosen,
            otherwise: Bypass,
            runs_auto,
        };
        assert_eq!(
            modes.of_work(there, limit),
            runs_in,
            "{modes:?} {there:?} {limit}"
        );
    }
}

fn shown(bots: &Bots) -> Option<Wire> {
    let discord = bots.shown().bot.unwrap().discord.unwrap();
    discord.channels[0].default_mode
}

// Covers: Bypass that nobody chose, or that outlives the link or the owner it
// was chosen for; or one bad value that costs the bot its whole record
// Owner: bot record
#[tokio::test]
async fn a_default_mode_nobody_chose_is_auto() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    assert_eq!(shown(&bots), Some(Wire::Auto));
    let bypass = |bots: &Bots| {
        bots.set_default_mode(CHANNEL, Wire::Bypass).unwrap();
        assert_eq!(shown(bots), Some(Wire::Bypass));
    };
    bypass(&bots);
    for mode in [Wire::Plan, Wire::Unknown] {
        let refused = bots.set_default_mode(CHANNEL, mode);
        assert!(matches!(refused, Err(Refused::NotADefaultMode)));
    }
    assert_eq!(shown(&fake.bots()), Some(Wire::Bypass));

    let mut saved: Value = serde_json::from_slice(&std::fs::read(fake.file()).unwrap()).unwrap();
    for value in [
        None,
        Some(json!("plan")),
        Some(json!("of_a_newer_rho")),
        Some(json!(null)),
        Some(json!({"mode": "bypass"})),
    ] {
        let channel = &mut saved["bot"]["discord"]["channels"][CHANNEL.to_string()];
        let channel = channel.as_object_mut().unwrap();
        match value {
            Some(value) => drop(channel.insert("default_mode".to_owned(), value)),
            None => drop(channel.remove("default_mode").unwrap()),
        }
        std::fs::write(fake.file(), saved.to_string()).unwrap();
        assert_eq!(shown(&fake.bots()), Some(Wire::Auto), "{saved}");
    }

    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    bots.add_channel(CHANNEL).await.unwrap();
    assert_eq!(shown(&bots), Some(Wire::Auto));
    bypass(&bots);
    let api = bots.api().await.unwrap();
    bots.read_app(&api).await.unwrap();
    assert_eq!(shown(&bots), Some(Wire::Bypass));
    fake.world().app["owner"]["id"] = json!(JOHN);
    bots.read_app(&api).await.unwrap();
    assert_eq!(shown(&bots), Some(Wire::Auto));
}
