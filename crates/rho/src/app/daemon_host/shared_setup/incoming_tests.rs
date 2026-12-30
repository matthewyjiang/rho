use std::{
    cell::Cell,
    fs,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::shared_setup::tests::{
    all_but_limited, bring, call, change, edit, get, held, id, limited, reset, restarted, sharing,
    start, stopping, store, timeout, writer, TIMEOUT,
};
use rho_sessions::settled_file::clock;

/// A change `writer` made without having seen any other.
fn change_by(writer: &SharedWriter, seconds: u64) -> SharedRecord {
    let item = SettingKey::new(TIMEOUT);
    records::stamp(&[], writer.clone(), item, Vec::new(), timeout(seconds)).unwrap()
}

/// What `writer` brings with one change of its own.
fn bringing(writer: &SharedWriter, seconds: u64) -> SharedExchange {
    let mut brought = sharing(writer);
    brought.records = vec![change_by(writer, seconds)];
    brought
}

fn targets(offer: &SharedExchange) -> Vec<&SharedWriter> {
    offer.stops.iter().map(|stop| &stop.target).collect()
}

#[tokio::test]
async fn an_exchange_that_stops_this_machine_applies_nothing_and_keeps_the_others_stops() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let this = store.start().await.unwrap().writer.unwrap();
    let (peer, asleep) = (writer(), writer());
    let mut brought = bringing(&peer, 45);
    brought.stops = vec![
        SharedStopRequest::new(this),
        SharedStopRequest::new(asleep.clone()),
    ];

    call(&store, &peer.machine, brought).await.unwrap();

    assert_eq!(store.get().await.unwrap().writer, None);
    assert!(!dir.path().join("config.toml").exists());
    let offered = store.offer_to(&asleep.machine).await.unwrap().brings;
    assert_eq!(targets(&offered), vec![&asleep]);
}

#[tokio::test]
async fn a_stop_for_another_machine_is_passed_on_by_one_that_does_not_share() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let asleep = writer();

    let taken = call(&store, &id(), stopping(asleep.clone())).await;

    assert_eq!(taken.unwrap().refused, 0);
    let offered = store.offer_to(&asleep.machine).await.unwrap().brings;
    assert_eq!(targets(&offered), vec![&asleep]);
}

// Covers: a person can tell a machine that stops once it wakes from one that
// goes on sharing: whoever brought the stop, after this machine stopped too
// and started again, but only for the start it names and until that machine
// says it stopped.
// Owner: shared setup's stops.
#[tokio::test]
async fn a_machine_that_stops_once_it_wakes_is_told_from_one_that_goes_on() {
    for by_way_of_another in [false, true] {
        let dir = TempDir::new().unwrap();
        let store = store(dir.path());
        let this = store.start().await.unwrap().writer.unwrap();
        let (asleep, goes_on) = (writer(), writer());
        for peer in [&asleep, &goes_on] {
            call(&store, &peer.machine, sharing(peer)).await.unwrap();
        }
        let listed = async |store: &SharedStore| store.get().await.unwrap().stopping;
        assert_eq!(listed(&store).await, vec![]);

        let mut stop = SharedStopParams::new(this);
        if by_way_of_another {
            let mut brought = stopping(asleep.clone());
            brought.writer = Some(goes_on.clone());
            call(&store, &goes_on.machine, brought).await.unwrap();
        } else {
            stop.stop_others = vec![asleep.clone()];
        }
        store.stop(stop).await.unwrap();
        let store = restarted(&store);
        assert_eq!(store.get().await.unwrap().machines.len(), 2);
        assert_eq!(listed(&store).await, vec![asleep.clone()]);

        let anew = SharedWriter::new(asleep.machine.clone(), Uuid::new_v4().to_string());
        call(&store, &anew.machine, sharing(&anew)).await.unwrap();
        assert_eq!(listed(&store).await, vec![]);
        call(&store, &asleep.machine, sharing(&asleep))
            .await
            .unwrap();
        assert_eq!(listed(&store).await, vec![asleep.clone()]);
        let stopped = SharedExchange::default();
        call(&store, &asleep.machine, stopped).await.unwrap();
        assert_eq!(listed(&store).await, vec![]);
    }
}

#[tokio::test]
async fn a_change_that_could_not_be_read_or_saved_is_an_error_until_it_is_taken() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    store.start().await.unwrap();
    let peer = writer();
    let file = dir.path().join("config.toml");
    fs::write(&file, "[").unwrap();
    let brought = bringing(&peer, 45);
    assert!(call(&store, &peer.machine, brought.clone()).await.is_err());

    fs::write(&file, "").unwrap();
    let taken = call(&store, &peer.machine, brought.clone()).await;
    assert_eq!(taken.unwrap().refused, 0);
    assert_eq!(held(&store).len(), 1);

    // One it holds already needs no read of the config.
    fs::write(&file, "[").unwrap();
    assert!(call(&store, &peer.machine, brought).await.is_ok());
}

#[tokio::test]
async fn settings_go_only_to_a_machine_that_says_it_shares_on_this_connection() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    start(&store).await;
    let peer = writer();
    let offered = async || {
        let offer = store.offer_to(&peer.machine).await.unwrap();
        offer.brings.records.len()
    };
    assert_eq!(offered().await, 0);

    let taken = call(&store, &peer.machine, sharing(&peer)).await.unwrap();
    assert_eq!(taken.answer.records, held(&store));
    assert_eq!(offered().await, 1);

    // It may have stopped while the two were apart.
    store.connected(&peer.machine).await;
    assert_eq!(offered().await, 0);

    call(&store, &peer.machine, sharing(&peer)).await.unwrap();
    let stopped = SharedExchange::default();
    let taken = call(&store, &peer.machine, stopped).await.unwrap();
    assert_eq!(taken.answer.records, Vec::new());
    assert_eq!(offered().await, 0);
}

// Covers: a person can see that a machine they limited here shares, so that
// they can stop it, though nothing it brings is taken.
#[tokio::test]
async fn a_restricted_machine_is_listed_and_changes_nothing_else() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    store.authorize = all_but_limited;
    let this = start(&store).await;
    let before = held(&store);
    let peer = SharedWriter::new(limited(), Uuid::new_v4().to_string());
    let listed = vec![
        SharedMachine::new(this.clone(), /*received*/ true),
        SharedMachine::new(peer.clone(), /*received*/ true),
    ];
    let mut brought = bringing(&peer, 45);
    brought.stops = vec![
        SharedStopRequest::new(this),
        SharedStopRequest::new(writer()),
    ];

    for store in [&store, &restarted(&store)] {
        let heard = store.offer_to(&peer.machine).await.unwrap().heard;
        let taken = store
            .exchange(&peer.machine, Came::AsAnswer(heard), brought.clone())
            .await
            .unwrap();
        assert_eq!(taken.refused, 3);
        assert_eq!(taken.answer.stops, Vec::new());
        assert_eq!(held(store), before);
        assert_eq!(store.get().await.unwrap().machines, listed);
    }
    let restarted = restarted(&store);
    assert_eq!(restarted.get().await.unwrap().machines, listed);
}

// Covers: what a linked machine calls its start is saved here, so it can't be
// any text of any length, and it speaks for no machine but itself.
#[tokio::test]
async fn a_start_without_a_uuid_or_of_another_machine_is_refused_and_not_noted() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let odd = SharedWriter::new(id(), "x".repeat(10_000));

    for (sender, named) in [(odd.machine.clone(), odd.clone()), (id(), writer())] {
        let refused = call(&store, &sender, sharing(&named)).await.unwrap_err();
        assert_eq!(refused.error_code(), Some(ErrorCode::InvalidParams));
    }
    let taken = call(&store, &id(), stopping(odd.clone())).await;

    assert_eq!(taken.unwrap().refused, 1);
    assert_eq!(store.get().await.unwrap().machines, Vec::new());
    let offered = store.offer_to(&odd.machine).await.unwrap().brings;
    assert_eq!(offered, SharedExchange::default());
}

// Covers: "mac shares but is asleep" is told from "all of mac's settings are
// here", also where mac has none to give.
#[tokio::test]
async fn a_machines_settings_have_arrived_once_it_answered_while_both_share() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let peer = writer();
    let arrived = async |store: &SharedStore, peer: &SharedWriter| {
        let machines = store.get().await.unwrap().machines;
        let listed = machines.iter().find(|m| m.writer == *peer);
        listed.map(|m| m.received)
    };
    let answer = async |store: &SharedStore, heard, peer: &SharedWriter| {
        let came = Came::AsAnswer(heard);
        let taken = store.exchange(&peer.machine, came, sharing(peer)).await;
        taken.unwrap();
    };
    let heard = async |store: &SharedStore| {
        let offer = store.offer_to(&peer.machine).await.unwrap();
        offer.heard
    };

    // An answer to an offer from before this machine shared holds none.
    let before = heard(&store).await;
    let this = store.start().await.unwrap().writer.unwrap();
    answer(&store, before, &peer).await;
    assert_eq!(arrived(&store, &peer).await, Some(false));
    // Nor surely does a call: it may not have known that this one shares.
    call(&store, &peer.machine, sharing(&peer)).await.unwrap();
    assert_eq!(arrived(&store, &peer).await, Some(false));

    answer(&store, heard(&store).await, &peer).await;
    assert_eq!(arrived(&store, &peer).await, Some(true));
    let store = restarted(&store);
    assert_eq!(arrived(&store, &peer).await, Some(true));

    // It is as new once either starts to share anew.
    let anew = SharedWriter::new(peer.machine.clone(), Uuid::new_v4().to_string());
    call(&store, &anew.machine, sharing(&anew)).await.unwrap();
    // By this it is offered the same settings once more.
    let to = store.offer_to(&anew.machine).await.unwrap().to;
    assert_eq!(to.as_ref(), Some(&anew));
    assert_eq!(arrived(&store, &anew).await, Some(false));
    answer(&store, heard(&store).await, &anew).await;
    assert_eq!(arrived(&store, &anew).await, Some(true));
    let before = heard(&store).await;
    store.stop(SharedStopParams::new(this)).await.unwrap();
    store.start().await.unwrap();
    answer(&store, before, &anew).await;
    assert_eq!(arrived(&store, &anew).await, Some(false));
}

#[tokio::test]
async fn an_answer_leaves_out_what_the_sender_brought() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    store.start().await.unwrap();
    let peer = writer();
    let brought = bringing(&peer, 45);

    for _ in 0..2 {
        let taken = call(&store, &peer.machine, brought.clone()).await;
        assert_eq!(taken.unwrap().answer.records, Vec::new());
    }

    assert_eq!(get(&store, TIMEOUT).await.records.len(), 1);
}

// Covers: the answer to an offer and the machine's own call travel apart, so
// an answer from before it started or stopped can come last.
#[tokio::test]
async fn a_late_answer_does_not_undo_what_the_machine_said_since() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let this = start(&store).await;
    let peer = writer();
    let nothing = SharedExchange::default;
    let this = SharedMachine::new(this, /*received*/ true);
    let listed = SharedMachine::new(peer.clone(), /*received*/ false);
    for (call, answer, records, machines) in [
        (sharing(&peer), nothing(), 1, vec![this.clone(), listed]),
        (nothing(), sharing(&peer), 0, vec![this]),
    ] {
        let heard = store.offer_to(&peer.machine).await.unwrap().heard;
        for (came, brought) in [(Came::AsCall, call), (Came::AsAnswer(heard), answer)] {
            store.exchange(&peer.machine, came, brought).await.unwrap();
        }
        let offered = store.offer_to(&peer.machine).await.unwrap().brings;
        assert_eq!(offered.records.len(), records);
        assert_eq!(store.get().await.unwrap().machines, machines);
    }
}

// Covers: a write that did not finish is tried again by an exchange that
// does not bring its change, be it nothing or only one older than it.
#[tokio::test]
async fn a_write_that_did_not_finish_is_tried_again_whatever_comes() {
    let peer = writer();
    for brought in [sharing(&peer), bringing(&peer, 30)] {
        let dir = TempDir::new().unwrap();
        let store = store(dir.path());
        let this = start(&store).await;
        let mut state = store.load().unwrap();
        let items = &mut state.active(&this).unwrap().items;
        let item = items.get_mut(&SettingKey::new(TIMEOUT)).unwrap();
        // As a daemon that ended between its record and the config leaves it.
        let mut newer = change_by(&peer, 45);
        newer.counts[0].count = std::num::NonZeroU64::new(2).unwrap();
        newer.through.insert(peer.machine.clone());
        item.records = vec![newer];
        item.intent = Some(Applied {
            value: timeout(45),
            lines: Lines::default(),
            pinned: false,
            revision: "unfinished".into(),
        });
        store.save(&state).unwrap();

        call(&store, &peer.machine, brought).await.unwrap();

        let item = get(&store, TIMEOUT).await;
        assert_eq!(item.status, SharedStatus::Following);
        assert_eq!(item.local.unwrap().value, timeout(45));
    }
}

// Covers: a change held by way of a machine a person limited since counts as
// passed on by a machine that may still do all, once that one brings it.
#[tokio::test]
async fn a_change_also_brought_by_a_trusted_machine_outlives_a_limit_on_the_first() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    store.start().await.unwrap();
    let author = writer();
    let mut brought = SharedExchange::default();
    brought.records = vec![change_by(&author, 45)];
    let first = limited();
    let taken = call(&store, &first, brought.clone()).await;
    assert_eq!(taken.unwrap().refused, 0);
    store.authorize = all_but_limited;

    let second = id();
    let taken = call(&store, &second, brought).await;

    assert_eq!(taken.unwrap().refused, 0);
    assert_eq!(held(&store)[0].through, BTreeSet::from([second]));
}

// Covers: a change held by way of a machine a person has limited since stays
// unwritten, but does not make each exchange with the others fail, which
// would keep them from ever counting as heard.
#[tokio::test]
async fn an_unfinished_write_from_a_machine_limited_since_fails_no_other_exchange() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    let this = start(&store).await;
    let mut state = store.load().unwrap();
    let items = &mut state.active(&this).unwrap().items;
    let item = items.get_mut(&SettingKey::new(TIMEOUT)).unwrap();
    let mut change = change_by(&writer(), 45);
    change.through.insert(limited());
    item.records = vec![change];
    item.unfinished = true;
    store.save(&state).unwrap();
    store.authorize = all_but_limited;
    let peer = writer();

    let mut brought = sharing(&peer);
    let taken = call(&store, &peer.machine, brought.clone()).await;
    assert_eq!(taken.unwrap().refused, 0);
    // Nor one that brings another change to the same setting.
    brought.records = vec![change_by(&peer, 50)];
    let taken = call(&store, &peer.machine, brought).await;

    assert_eq!(taken.unwrap().refused, 0);
    assert!(!dir.path().join("config.toml").exists());
}

/// Whether [`limit_once_asked`] was asked.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Trusts every machine when first asked, then [`all_but_limited`].
fn limit_once_asked(machines: BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError> {
    match ASKED.swap(true, Ordering::Relaxed) {
        true => all_but_limited(machines),
        false => Ok(machines),
    }
}

// Covers: a person limits a machine while its changes are being taken.
#[tokio::test]
async fn nothing_more_is_kept_from_a_machine_limited_during_its_exchange() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    store.start().await.unwrap();
    store.authorize = limit_once_asked;

    let change = change_by(&writer(), 45);

    assert_eq!(bring(&store, &limited(), vec![change]).await, 1);
    assert_eq!(held(&store), Vec::new());
}

// Covers: a change that came while config.toml was half written, which read
// as a value of this machine's own, applies once the file is whole, with no
// app open to look at it. So do two equal ones made apart.
#[tokio::test]
async fn a_change_that_met_a_half_written_file_applies_at_a_later_exchange() {
    for changes in 1..=2 {
        let dir = TempDir::new().unwrap();
        let store = store(dir.path());
        let file = dir.path().join("config.toml");
        let whole = "[questionnaire]\ntimeout_seconds = 40\n";
        fs::write(&file, whole).unwrap();
        start(&store).await;
        let base = held(&store).remove(0);

        fs::write(&file, "").unwrap();
        for _ in 0..changes {
            let peer = writer();
            let (item, seen) = (base.item.clone(), base.counts.clone());
            let next = records::stamp(
                std::slice::from_ref(&base),
                peer.clone(),
                item,
                seen,
                timeout(45),
            );
            let mut brought = sharing(&peer);
            brought.records = vec![next.unwrap()];
            call(&store, &peer.machine, brought).await.unwrap();
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
        assert_eq!(held(&store).len(), changes);
        fs::write(&file, whole).unwrap();
        let other = writer();
        call(&store, &other.machine, sharing(&other)).await.unwrap();

        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("timeout_seconds = 45"), "{text}");
    }
}

/// How one exchange brings `there` what `here` holds.
#[derive(Clone, Copy, Debug)]
enum Way {
    HereCalls,
    HereAnswers,
}

async fn pass_on(here: &SharedStore, there: &SharedStore, way: Way) -> Result<usize, RpcError> {
    let (came, brought) = match way {
        Way::HereCalls => {
            let offered = here.offer_to(&there.machine).await?;
            (Came::AsCall, offered.brings)
        }
        Way::HereAnswers => {
            let Offer { brings, heard, .. } = there.offer_to(&here.machine).await?;
            let taken = call(here, &there.machine, brings).await?;
            (Came::AsAnswer(heard), taken.answer)
        }
    };
    let taken = there.exchange(&here.machine, came, brought).await?;
    Ok(taken.refused)
}

#[tokio::test]
async fn a_change_that_waits_for_approval_is_passed_on_but_its_approval_is_not() {
    let policy = "behavior.permission_mode";
    let homes = [(); 2].map(|()| TempDir::new().unwrap());
    let [here, there] = homes.each_ref().map(|home| {
        let file = home.path().join("config.toml");
        fs::write(file, "[behavior]\npermission_mode = \"supervised\"\n").unwrap();
        store(home.path())
    });
    let writer_here = here.start().await.unwrap().writer.unwrap();
    there.start().await.unwrap();
    // Both hold the same, so each follows what comes next.
    let shown = get(&here, policy).await;
    let current = shown.local.clone().unwrap().value;
    let mut looser = current.clone();
    looser[0] = reset(policy);
    let base = here.set(edit(&writer_here, &shown, current)).await.unwrap();
    pass_on(&here, &there, Way::HereAnswers).await.unwrap();
    let peer = writer();
    let seen = base.records[0].counts.clone();
    let record = records::stamp(&base.records, peer.clone(), base.item, seen, looser).unwrap();
    let mut brought = sharing(&peer);
    brought.records = vec![record.clone()];
    call(&here, &peer.machine, brought).await.unwrap();
    let waits = async |machine: &SharedStore| {
        let item = get(machine, policy).await;
        assert_eq!(item.status, SharedStatus::ApprovalRequired);
        assert_ne!(item.local.as_ref().unwrap().value, record.value);
        item
    };
    let shown = waits(&here).await;

    pass_on(&here, &there, Way::HereAnswers).await.unwrap();
    waits(&there).await;

    let approval = SharedFollowParams::new(
        writer_here,
        shown.item,
        shown.records,
        shown.local.unwrap(),
        shown.choices[0].allows.clone().unwrap(),
    );
    let approved = here.follow(approval).await.unwrap();
    assert_eq!(approved.status, SharedStatus::Following);
    pass_on(&here, &there, Way::HereAnswers).await.unwrap();
    waits(&there).await;
}

#[tokio::test]
async fn an_exchange_does_not_approve_what_a_persons_edit_carried_along() {
    let policy = "behavior.permission_mode";
    let home = TempDir::new().unwrap();
    let file = home.path().join("config.toml");
    fs::write(&file, "[behavior]\npermission_mode = \"supervised\"\n").unwrap();
    let store = store(home.path());
    let writer_here = store.start().await.unwrap().writer.unwrap();
    let shown = get(&store, policy).await;
    let current = shown.local.clone().unwrap().value;
    let base = store
        .set(edit(&writer_here, &shown, current.clone()))
        .await
        .unwrap();
    let mut looser = current;
    looser[0] = reset(policy);
    let edited = store.set(edit(&writer_here, &base, looser)).await.unwrap();
    assert_eq!(edited.status, SharedStatus::ApprovalRequired);
    let before = fs::read(&file).unwrap();

    let peer = writer();
    call(&store, &peer.machine, sharing(&peer)).await.unwrap();
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(get(&store, policy).await, edited);
}

/// Where another program saves from while the second change is taken.
static SAVED_FROM_THE_SECOND: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Trusts every machine. Called for each change between the read of
/// config.toml and its write, so it starts that program's save there.
fn begin_to_save(machines: BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError> {
    if let Some(file) = &*SAVED_FROM_THE_SECOND.lock().unwrap() {
        let text = fs::read_to_string(file).unwrap_or_default();
        if text.contains("max_session_depth") && !text.contains("# saving") {
            fs::write(file, text + "# saving\n").unwrap();
        }
    }
    Ok(machines)
}

// Covers: another program starts to save config.toml in the middle of an
// exchange and does not finish. What was taken stays, the exchange stops at
// the first read that meets the save rather than wait once per setting, and
// the rest counts as received on neither machine: the next exchange brings
// it, whichever machine calls. A change that was only to be written waits
// here and is written then.
#[tokio::test]
async fn an_exchange_that_meets_an_unfinished_save_stops_and_the_next_brings_the_rest() {
    /// How long a read waits for a file that keeps changing.
    const ONE_WAIT: Duration = Duration::from_millis(2250);
    // In the order they are taken.
    const SECOND: &str = "behavior.provider_max_retries";
    const KEYS: [&str; 4] = [
        "behavior.max_session_depth",
        SECOND,
        "output.max_output_bytes",
        TIMEOUT,
    ];
    // Reset, the second has its value there already and writes nothing.
    for (way, second, waits) in [
        (Way::HereCalls, reset(SECOND), 1),
        (Way::HereAnswers, reset(SECOND), 1),
        (Way::HereCalls, change(SECOND, 41), 2),
    ] {
        let case = format!("{way:?}, {second:?}");
        let shared = |key| match key {
            SECOND => vec![second.clone()],
            _ => vec![change(key, 41)],
        };
        let (home, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (here, mut there) = (store(home.path()), store(other.path()));
        let writer = here.start().await.unwrap().writer.unwrap();
        let theirs = there.start().await.unwrap().writer.unwrap();
        call(&here, &there.machine, sharing(&theirs)).await.unwrap();
        // Both hold the same to begin with, so there follows here.
        for key in KEYS {
            let shown = get(&here, key).await;
            let same = shown.local.clone().unwrap().value;
            here.set(edit(&writer, &shown, same)).await.unwrap();
        }
        assert_eq!(pass_on(&here, &there, way).await.unwrap(), 0);
        for key in KEYS {
            let shown = get(&here, key).await;
            here.set(edit(&writer, &shown, shared(key))).await.unwrap();
        }
        let before = held(&there);
        let file = other.path().join("config.toml");
        *SAVED_FROM_THE_SECOND.lock().unwrap() = Some(file.clone());
        there.authorize = begin_to_save;
        let waited = Rc::new(Cell::new(Duration::ZERO));
        clock::on_pause({
            let waited = Rc::clone(&waited);
            move |step| {
                waited.set(waited.get() + step);
                let text = fs::read_to_string(&file).unwrap();
                fs::write(&file, text + "# saving\n").unwrap();
            }
        });

        let stopped = pass_on(&here, &there, way).await.unwrap_err();

        assert_eq!(stopped.error_code(), Some(ErrorCode::ConfigConflict));
        let taken: Vec<_> = (held(&there).into_iter())
            .filter(|now| !before.iter().any(|old| old.same_change(now)))
            .map(|r| r.item)
            .collect();
        assert_eq!(taken, [KEYS[0], KEYS[1]].map(SettingKey::new), "{case}");
        assert_eq!(waited.get(), ONE_WAIT * waits, "{case}");

        clock::on_pause(|_| {});
        assert_eq!(pass_on(&here, &there, way).await.unwrap(), 0);

        for key in KEYS {
            let item = get(&there, key).await;
            assert_eq!(
                (item.status, item.local.unwrap().value),
                (SharedStatus::Following, shared(key)),
                "{case}"
            );
        }
    }
}
