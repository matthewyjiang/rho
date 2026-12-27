use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{BotLevel, DaemonId, DaemonIdentity};
use serde_json::json;

use super::{
    super::{
        approvals::There,
        session::tests::{call, tools_of},
        test_support::{Fake, CHANNEL, JOHN, OTHER},
        Asker, ChannelSession,
    },
    *,
};

/// John, who may start work, had some approved that session `work` does.
async fn with_work(fake: &Fake) -> Bots {
    let bots = fake.in_channel().await;
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    fake.asks_for_work_in(&bots, Path::new("/code/shop"), "Fix the door");
    let (question, _) = bots.open_approvals().remove(0);
    assert!(bots.decide(&question).unwrap().started("work").unwrap());
    bots
}

async fn on_work(channel: &ChannelSession, arguments: serde_json::Value) -> Result<String, String> {
    let folder = tempfile::tempdir().unwrap();
    let (host, _) = tools_of(channel, /*pull_requests*/ None, folder.path());
    call(&host, "sessions", arguments).await
}

/// Has session `work` be on a linked machine.
fn on_linked_machine(bots: &Bots) {
    bots.change_channel(CHANNEL, |channel| {
        channel.works[0].work.there = Some(There {
            machine: DaemonIdentity::new(
                DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
                "mac",
            ),
            shown: "~/shop".to_owned(),
        });
    });
}

// Covers: a stop that only this Rho remembers, or that lets work be sent after
// it, also to a linked machine that is off
// Owner: the channel session's tool and the bot's record
#[tokio::test]
async fn a_stop_outlives_a_restart_and_keeps_work_from_beginning() {
    for is_there in [false, true] {
        let fake = Fake::start().await;
        let bots = with_work(&fake).await;
        if is_there {
            on_linked_machine(&bots);
        }
        let channel = fake.answering(&bots, 202);
        let listed = on_work(&channel, json!({"action": "list"})).await.unwrap();
        assert!(listed.contains("work: ") && listed.contains("Fix the door"));
        assert!(!bots.work_of("work").unwrap().stop);

        let stop = json!({"action": "cancel", "session": "work"});
        on_work(&channel, stop).await.unwrap();

        let bots = fake.bots();
        assert!(bots.work_of("work").unwrap().stop);
        assert!(matches!(
            bots.telling_work("work"),
            Err(Refused::HadStopped)
        ));
        bots.stop_wanted("work").await;
    }
}

// Covers: work stopped by a turn nobody in the channel asked for, by an account
// that may start none, or once the owner took it over or it ended; or another
// channel's work listed or stopped; or a stop promised that Rho can't keep on
// a linked machine
// Owner: the channel session's tool and the bot's record
#[tokio::test]
async fn only_open_work_of_the_channel_is_stopped_and_only_by_who_may_start_some() {
    enum But {
        NobodyAsked,
        MayOnlyAsk,
        TakenOver,
        Ended,
        ElsewhereStarted,
        SentToLinkedMachine,
    }
    for (but, is_listed) in [
        (But::NobodyAsked, true),
        (But::MayOnlyAsk, true),
        (But::TakenOver, false),
        (But::Ended, true),
        (But::ElsewhereStarted, false),
        (But::SentToLinkedMachine, true),
    ] {
        let fake = Fake::start().await;
        let bots = with_work(&fake).await;
        let channel = fake.answering(&bots, 202);
        match but {
            But::NobodyAsked => channel.turn_began(Asker::Other),
            But::MayOnlyAsk => bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap(),
            But::TakenOver => bots.person_wrote_in("work"),
            But::Ended => bots.work_is_over("work", Ok("Done.".to_owned())).unwrap(),
            But::ElsewhereStarted => {
                bots.add_channel(OTHER).await.unwrap();
                let mut moved = Vec::new();
                bots.change_channel(CHANNEL, |channel| moved.append(&mut channel.works));
                bots.change_channel(OTHER, |channel| channel.works.append(&mut moved));
            }
            But::SentToLinkedMachine => {
                on_linked_machine(&bots);
                bots.telling_work("work").unwrap();
            }
        }

        let listed = on_work(&channel, json!({"action": "list"})).await.unwrap();
        assert_eq!(listed.contains("Fix the door"), is_listed);
        let stop = json!({"action": "cancel", "session": "work"});
        on_work(&channel, stop).await.unwrap_err();
        assert!(!bots.work_of("work").is_ok_and(|on| on.stop));
    }
}
