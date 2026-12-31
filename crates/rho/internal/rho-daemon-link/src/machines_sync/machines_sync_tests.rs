use std::num::NonZeroU64;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        SharedChoice, SharedClassifier, SharedCount, SharedEffect, SharedFollowParams, SharedItem,
        SharedLocal, SharedMachine, SharedOnlyHereParams, SharedRecord, SharedRestore,
        SharedSetParams, SharedSetQuery, SharedSettings, SharedSetup, SharedStatus,
        SharedUnavailable, SharedValue, SharedWriter,
    },
    DaemonId, DaemonIdentity, LinkGrant, LinkState, LinkedMachine, ModelSelection, SettingChange,
    SettingKey, SettingValue,
};

use super::{decision::Request, restore::NoRestore, steps::may_yet_tell, view::Side, *};
use rho_other_agents::permission::PermissionMode;

const HERE: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";
const MAC: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";
/// Syncs, but isn't linked with this machine.
const FAR: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";

const THRESHOLD: &str = "compaction.compact_threshold_percent";
const TARGET: &str = "compaction.compact_target_percent";
pub(super) const TIMEOUT: &str = "questionnaire.timeout_seconds";
const NEWER: &str = "behavior.from_a_newer_rho";

fn writer(id: &str) -> SharedWriter {
    SharedWriter::new(DaemonId::new(id).unwrap(), "generation".to_owned())
}

fn set(key: &str, value: u64) -> SettingChange {
    SettingChange::Set {
        key: SettingKey::new(key),
        value: SettingValue::Integer(value),
    }
}

fn reset(key: &str) -> SettingChange {
    SettingChange::Reset {
        key: SettingKey::new(key),
    }
}

/// Compact threshold and target, which change together.
fn compaction(threshold: u64, target: u64) -> SharedValue {
    vec![set(TARGET, target), set(THRESHOLD, threshold)]
}

fn local(value: SharedValue) -> SharedLocal {
    SharedLocal::new(value, Some("seen".to_owned()))
}

fn record(item: &str, by: &str, value: SharedValue) -> SharedRecord {
    let count = SharedCount::new(writer(by), NonZeroU64::MIN);
    SharedRecord::new(SettingKey::new(item), value, writer(by), vec![count])
}

/// `key` as the daemon tells it, where no value allows anything new.
pub(super) fn item(
    key: &str,
    here: Option<SharedValue>,
    records: Vec<SharedRecord>,
    status: SharedStatus,
) -> SharedItem {
    let values: Vec<_> = records.iter().map(|r| r.value.clone()).collect();
    let mut item = SharedItem::new(SettingKey::new(key), here.map(local), records, status);
    item.choices = (values.into_iter())
        .map(|value| SharedChoice::new(value, Some(Vec::new())))
        .collect();
    item
}

/// `item`, which differs here and which nobody here answered.
fn unanswered(mut item: SharedItem) -> SharedItem {
    item.unanswered = true;
    item
}

/// `item`, whose every shared value has `effects` here.
fn allowing(mut item: SharedItem, effects: Option<Vec<SharedEffect>>) -> SharedItem {
    for choice in &mut item.choices {
        choice.allows = effects.clone();
    }
    item
}

fn setting(item: SharedItem) -> Setting {
    view(vec![item]).settings().unwrap().remove(0)
}

fn mode(from: &str, to: &str) -> SharedEffect {
    SharedEffect::Mode {
        key: SettingKey::new("behavior.permission_mode"),
        from: from.to_owned(),
        to: to.to_owned(),
    }
}

/// workstation, linked with mac.
pub(super) fn view(items: Vec<SharedItem>) -> View {
    let mac = LinkedMachine::new(
        DaemonIdentity::new(DaemonId::new(MAC).unwrap(), "mac"),
        "mac",
        LinkGrant::default(),
        /*linked_at*/ 0,
    );
    View::new(
        SharedSetup::new(Some(writer(HERE)), items),
        rho_sessions::config::agent_schema(),
        DaemonIdentity::new(DaemonId::new(HERE).unwrap(), "workstation"),
        Ok(vec![mac]),
    )
}

// Covers: how a setting stands is told from the records and the values, not
// from the status alone: a group names only the members that differ, one
// value chosen on two machines is no conflict, a value held here already
// waits for nothing, and a setting or machine unknown here still reads. One
// nobody answered since joining is no override, and one that may allow what
// this rho can't name says so.
// Owner: the view every client shows.
#[test]
fn each_setting_stands_as_its_records_and_values_say() {
    use SharedStatus as Is;
    let side = |value: SharedValue, text: &str, machine: &str| Side {
        value,
        text: text.to_owned(),
        machines: vec![machine.to_owned()],
        allows: Allows::Nothing,
        allows_elsewhere: None,
    };
    let nine_from_mac = || vec![record(TIMEOUT, MAC, vec![set(TIMEOUT, 9)])];
    let apart = |status| {
        item(
            TIMEOUT,
            Some(vec![set(TIMEOUT, 5)]),
            nine_from_mac(),
            status,
        )
    };
    let undecided = |allows| Standing::Undecided {
        here: "5s".to_owned(),
        shared: "9s".to_owned(),
        allows,
    };
    let default = rho_sessions::config::agent_schema()
        .schema
        .settings
        .into_iter()
        .find(|spec| spec.key.as_str() == TIMEOUT)
        .and_then(|spec| spec.default)
        .expect("the timeout has a default");
    let named = vec![SettingChange::Set {
        key: SettingKey::new(TIMEOUT),
        value: default,
    }];
    let cases = [
        (
            item(TIMEOUT, Some(vec![set(TIMEOUT, 5)]), vec![], Is::Separate),
            Standing::NotShared,
        ),
        (unanswered(apart(Is::Override)), undecided(Allows::Nothing)),
        (
            unanswered(allowing(apart(Is::ApprovalRequired), None)),
            undecided(Allows::Unusable),
        ),
        (
            unanswered(allowing(
                apart(Is::ApprovalRequired),
                Some(vec![SharedEffect::Unknown]),
            )),
            undecided(Allows::Unknown),
        ),
        (
            unanswered(item(
                TIMEOUT,
                Some(vec![reset(TIMEOUT)]),
                vec![record(TIMEOUT, MAC, named)],
                Is::Override,
            )),
            Standing::Same,
        ),
        (
            item(
                THRESHOLD,
                Some(compaction(80, 50)),
                vec![record(THRESHOLD, MAC, compaction(80, 40))],
                Is::Override,
            ),
            Standing::Override {
                here: "80%, target 50%".to_owned(),
                shared: "80%, target 40%".to_owned(),
                allows: Allows::Nothing,
            },
        ),
        (
            item(
                THRESHOLD,
                Some(compaction(40, 6)),
                vec![record(
                    THRESHOLD,
                    MAC,
                    vec![reset(TARGET), reset(THRESHOLD)],
                )],
                Is::Override,
            ),
            Standing::Override {
                here: "40%, target 6%".to_owned(),
                shared: "Automatic, target Automatic".to_owned(),
                allows: Allows::Nothing,
            },
        ),
        // One left unset beside the other reads as the number in use.
        (
            item(
                THRESHOLD,
                Some(compaction(40, 6)),
                vec![record(
                    THRESHOLD,
                    MAC,
                    vec![reset(TARGET), set(THRESHOLD, 40)],
                )],
                Is::Override,
            ),
            Standing::Override {
                here: "40%, target 6%".to_owned(),
                shared: "40%, target 20%".to_owned(),
                allows: Allows::Nothing,
            },
        ),
        (
            unanswered(item(
                THRESHOLD,
                Some(compaction(80, 50)),
                vec![record(
                    THRESHOLD,
                    MAC,
                    vec![reset(TARGET), set(THRESHOLD, 80)],
                )],
                Is::Override,
            )),
            Standing::Same,
        ),
        (
            item(
                THRESHOLD,
                Some(compaction(80, 40)),
                vec![
                    record(THRESHOLD, MAC, compaction(70, 50)),
                    record(THRESHOLD, FAR, compaction(60, 50)),
                ],
                Is::Conflict,
            ),
            Standing::Conflict {
                here: Some("80%, target 40%".to_owned()),
                sides: vec![
                    side(compaction(70, 50), "70%, target 50%", "mac"),
                    side(compaction(60, 50), "60%, target 50%", FAR),
                ],
            },
        ),
        (
            item(
                TIMEOUT,
                Some(vec![set(TIMEOUT, 5)]),
                vec![
                    record(TIMEOUT, MAC, vec![set(TIMEOUT, 9)]),
                    record(TIMEOUT, HERE, vec![set(TIMEOUT, 9)]),
                ],
                Is::Conflict,
            ),
            Standing::Override {
                here: "5s".to_owned(),
                shared: "9s".to_owned(),
                allows: Allows::Nothing,
            },
        ),
        (
            item(
                TIMEOUT,
                Some(vec![set(TIMEOUT, 5)]),
                vec![record(TIMEOUT, MAC, vec![set(TIMEOUT, 5)])],
                Is::SignInRequired {
                    provider: "openai".to_owned(),
                },
            ),
            Standing::Same,
        ),
        (
            item(
                NEWER,
                None,
                vec![record(NEWER, MAC, vec![set(NEWER, 2)])],
                Is::UpdateRequired,
            ),
            Standing::Waiting {
                here: None,
                shared: "2".to_owned(),
                why: Waiting::Update,
                allows: Allows::Nothing,
            },
        ),
    ];
    for (item, expected) in cases {
        let of = item.item.clone();
        assert_eq!(setting(item).standing, expected, "{of}");
    }
}

// Covers: text another machine sent can't steer this terminal.
// Owner: the view's texts.
#[test]
fn a_value_from_another_machine_is_shown_without_its_control_characters() {
    let value = vec![SettingChange::Set {
        key: SettingKey::new(NEWER),
        value: SettingValue::Text("a\u{1b}[2Jb".to_owned()),
    }];
    let item = item(
        NEWER,
        None,
        vec![record(NEWER, MAC, value)],
        SharedStatus::UpdateRequired,
    );
    let setting = setting(item);
    let Standing::Waiting { shared, .. } = &setting.standing else {
        panic!("it waits: {setting:?}");
    };
    assert_eq!(shared, "a\\u{1b}[2Jb");
}

// Covers: a person is told what a value lets agents do here, also when that
// reaches a setting they weren't asked about.
// Owner: the view's texts.
#[test]
fn a_value_says_what_it_allows_beyond_itself() {
    let model = |name: &str| ModelSelection::Rho {
        provider: "openai".to_owned(),
        model: name.to_owned(),
    };
    let classifier = |name: &str| {
        let auth = Some("api-key".to_owned());
        Some(Box::new(SharedClassifier::new(
            model(name),
            /*reasoning*/ None,
            auth,
        )))
    };
    let effects = vec![
        mode("supervised", "bypass"),
        SharedEffect::Classifier {
            key: SettingKey::new("internal_agents.permission-classifier-screen"),
            from: None,
            to: classifier("small"),
        },
    ];
    let item = item(
        TIMEOUT,
        Some(vec![set(TIMEOUT, 5)]),
        vec![record(TIMEOUT, MAC, vec![set(TIMEOUT, 9)])],
        SharedStatus::ApprovalRequired,
    );
    let setting = setting(allowing(item, Some(effects)));
    let Standing::Approval { allows, .. } = setting.standing else {
        panic!("it needs approval: {setting:?}");
    };
    assert_eq!(
        allows,
        Allows::More(vec![
            rho_other_agents::permission::PermissionMode::Bypass
                .description()
                .to_owned(),
            "also changes Permission screen model: not set → openai/small (api-key)".to_owned(),
        ])
    );
}

// Covers: another machine whose settings never came isn't taken for one that
// matches, and settings that can't be read aren't taken for none.
// Owner: the view every client shows.
#[test]
fn what_is_missing_is_never_shown_as_nothing() {
    let mut view = view(vec![]);
    let of = |id, received| SharedMachine::new(writer(id), received);
    view.setup.machines = vec![
        of(HERE, /*received*/ true),
        of(MAC, /*received*/ false),
        of(FAR, /*received*/ true),
    ];
    assert_eq!(view.others(), ["mac", FAR]);
    assert_eq!(view.missing(), ["mac"]);
    view.setup.machines[1].received = true;
    assert_eq!(view.arrived(), ["mac", FAR]);
    view.machines.as_mut().unwrap()[0].may_here.sessions = false;
    assert_eq!(
        (view.arrived(), view.refused()),
        (vec![FAR.to_owned()], vec!["mac".to_owned()])
    );
    view.machines = Err("the keychain is locked".to_owned());
    assert_eq!(view.arrived(), Vec::<String>::new());
    view.setup.settings = SharedSettings::Unavailable {
        reason: SharedUnavailable::Saving,
    };
    assert_eq!(view.settings(), Err(Unreadable::StillSaving));
}

// Covers: what each answer asks of the daemon, naming all the changes and
// the value here that the person saw, so that it is refused once either
// changed. Using a value here agrees to exactly what it was shown to allow,
// and one this rho can't judge is never agreed to.
// Owner: a person's decisions.
#[test]
fn each_decision_asks_for_exactly_what_the_person_saw() {
    let here = vec![set(TIMEOUT, 5)];
    let shared = vec![set(TIMEOUT, 9)];
    let from_mac = record(TIMEOUT, MAC, shared.clone());
    let from_far = record(TIMEOUT, FAR, vec![set(TIMEOUT, 7)]);
    let counts = |records: &[&SharedRecord]| -> Vec<SharedCount> {
        records.iter().flat_map(|r| r.counts.clone()).collect()
    };
    let publish = |value: &SharedValue, seen, local: Option<SharedLocal>| {
        // What it doesn't publish from here, it names as what it replaces.
        let replaces = (local.is_none()).then(|| self::local(here.clone()));
        let edit = SharedSetParams::Edit {
            writer: writer(HERE),
            item: SettingKey::new(TIMEOUT),
            seen,
            value: value.clone(),
            local,
        };
        Request::Publish(SharedSetQuery::new(edit, replaces))
    };
    let one = |status| item(TIMEOUT, Some(here.clone()), vec![from_mac.clone()], status);
    let effects = vec![mode("supervised", "bypass")];
    let approval = || allowing(one(SharedStatus::ApprovalRequired), Some(effects.clone()));
    let conflict = setting(item(
        TIMEOUT,
        Some(here.clone()),
        vec![from_mac.clone(), from_far.clone()],
        SharedStatus::Conflict,
    ));
    let Standing::Conflict { sides, .. } = conflict.standing.clone() else {
        panic!("two values: {conflict:?}");
    };
    let cases = [
        (
            setting(approval()),
            Decision::UseShared,
            Some(Request::Follow(SharedFollowParams::new(
                writer(HERE),
                SettingKey::new(TIMEOUT),
                vec![from_mac.clone()],
                local(here.clone()),
                effects.clone(),
            ))),
        ),
        (
            setting(allowing(one(SharedStatus::ApprovalRequired), None)),
            Decision::UseShared,
            None,
        ),
        (
            setting(one(SharedStatus::Override)),
            Decision::ShareMine,
            Some(publish(
                &here,
                counts(&[&from_mac]),
                Some(local(here.clone())),
            )),
        ),
        (
            setting(unanswered(one(SharedStatus::Override))),
            Decision::KeepMine,
            Some(Request::OnlyHere(SharedOnlyHereParams::new(
                writer(HERE),
                SettingKey::new(TIMEOUT),
                counts(&[&from_mac]),
                local(here.clone()),
                here.clone(),
            ))),
        ),
        (
            conflict,
            Decision::Pick(sides[0].clone()),
            Some(publish(&shared, counts(&[&from_mac, &from_far]), None)),
        ),
        (
            setting(one(SharedStatus::Following)),
            Decision::ForAll(set(TIMEOUT, 8)),
            Some(publish(&vec![set(TIMEOUT, 8)], counts(&[&from_mac]), None)),
        ),
        (setting(approval()), Decision::ForAll(set(TIMEOUT, 8)), None),
        // The daemon would take a local value for the one to publish.
        (
            setting(item(
                TIMEOUT,
                Some(here.clone()),
                Vec::new(),
                SharedStatus::Separate,
            )),
            Decision::ForAll(set(TIMEOUT, 8)),
            Some(publish(&vec![set(TIMEOUT, 8)], Vec::new(), None)),
        ),
        (
            setting(one(SharedStatus::Following)),
            Decision::OnlyHere(set(TIMEOUT, 8)),
            Some(Request::OnlyHere(SharedOnlyHereParams::new(
                writer(HERE),
                SettingKey::new(TIMEOUT),
                counts(&[&from_mac]),
                local(here.clone()),
                vec![set(TIMEOUT, 8)],
            ))),
        ),
    ];
    for (setting, decision, expected) in cases {
        assert_eq!(
            decision.request(&setting, &writer(HERE)),
            expected,
            "{decision:?}"
        );
    }
}

// Covers: a value just shared is used here in the same step, so that nobody
// is asked twice, but only in place of the value the person saw, allowing
// what they were shown. A side picked for all machines also ends the override
// this one has.
// Owner: a person's decisions.
#[test]
fn a_shared_value_is_used_here_only_as_the_person_saw_it() {
    let bypass = || Some(vec![mode("supervised", "bypass")]);
    let one = |here: u64, shared: &[(&str, u64)], status| {
        let records = (shared.iter())
            .map(|(from, value)| record(TIMEOUT, from, vec![set(TIMEOUT, *value)]))
            .collect();
        allowing(
            item(TIMEOUT, Some(vec![set(TIMEOUT, here)]), records, status),
            bypass(),
        )
    };
    let seen = setting(one(5, &[(MAC, 9), (FAR, 7)], SharedStatus::Conflict));
    let Standing::Conflict { sides, .. } = seen.standing.clone() else {
        panic!("two values: {seen:?}");
    };
    let pick = Decision::Pick(sides[0].clone());
    let waits = |here, value| one(here, &[(HERE, value)], SharedStatus::ApprovalRequired);
    let classifier = SharedEffect::Classifier {
        key: SettingKey::new(NEWER),
        from: None,
        to: None,
    };
    let more = bypass().map(|effects| [effects, vec![classifier]].concat());
    let now = [
        waits(5, 9),
        unanswered(waits(5, 9)),
        waits(6, 9),
        waits(5, 7),
        allowing(waits(5, 9), more),
        allowing(waits(5, 9), None),
        one(5, &[(HERE, 9)], SharedStatus::Override),
    ];
    assert_eq!(
        now.map(|now| pick
            .follow_up(&seen, &setting(now), &writer(HERE))
            .is_some()),
        [true, true, false, false, false, false, true]
    );
    // Its own value for all machines ends an override: it was shown as one.
    let mine = setting(one(5, &[(MAC, 9)], SharedStatus::Override));
    let after = setting(allowing(
        one(5, &[(HERE, 5)], SharedStatus::Override),
        Some(Vec::new()),
    ));
    let used = Decision::ShareMine.follow_up(&mine, &after, &writer(HERE));
    assert!(used.is_some());
}

// Covers: sharing the rest never publishes a value a person here chose to
// keep for this machine before anyone shared the setting.
// Owner: the view every client shows.
#[test]
fn a_value_kept_here_is_not_left_to_share() {
    let one = |status| item(TIMEOUT, Some(vec![set(TIMEOUT, 5)]), vec![], status);
    let unshared = |status| view(vec![one(status)]).unshared().unwrap().len();
    assert_eq!(
        [SharedStatus::Separate, SharedStatus::Override].map(unshared),
        [1, 0]
    );
}

// Covers: a person is told what a looser permission mode lets agents do on
// the other machines too, when it is this machine's own, also as the first
// one shared, or one side of a conflict, and only once.
// Owner: the view every client shows.
#[test]
fn a_looser_mode_for_other_machines_says_what_it_allows() {
    const MODE: &str = "behavior.permission_mode";
    let to = |mode: PermissionMode| {
        vec![SettingChange::Set {
            key: SettingKey::new(MODE),
            value: SettingValue::Text(mode.to_string()),
        }]
    };
    let (strict, loose) = (PermissionMode::Supervised, PermissionMode::Bypass);
    let text = || Some(loose.description().to_owned());
    let apart = |here, shared| {
        let records = vec![record(MODE, MAC, to(shared))];
        setting(item(MODE, Some(to(here)), records, SharedStatus::Override)).here_allows
    };
    assert_eq!([apart(loose, strict), apart(strict, loose)], [text(), None]);

    let newer = vec![SettingChange::Set {
        key: SettingKey::new(MODE),
        value: SettingValue::Text("newer".to_owned()),
    }];
    let beside_newer = item(
        MODE,
        Some(to(loose)),
        vec![record(MODE, MAC, newer)],
        SharedStatus::Override,
    );
    assert_eq!(setting(beside_newer).here_allows, text());

    let first = |here| {
        let view = view(vec![item(
            MODE,
            Some(to(here)),
            vec![],
            SharedStatus::Separate,
        )]);
        let said = view.sharing_allows(&view.unshared().unwrap());
        said.into_iter().map(|(_, _, line)| line).next()
    };
    assert_eq!([first(loose), first(PermissionMode::Plan)], [text(), None]);

    let elsewhere = |here, effects| {
        let records = vec![record(MODE, HERE, to(loose)), record(MODE, MAC, to(strict))];
        let conflict = item(MODE, Some(to(here)), records, SharedStatus::Conflict);
        match setting(allowing(conflict, Some(effects))).standing {
            Standing::Conflict { sides, .. } => sides
                .into_iter()
                .map(|side| side.allows_elsewhere)
                .collect(),
            other => panic!("{other:?}"),
        }
    };
    let said: [Vec<_>; 2] = [
        elsewhere(loose, vec![]),
        elsewhere(strict, vec![mode("supervised", "bypass")]),
    ];
    assert_eq!(said, [vec![text(), None], vec![None, None]]);
}

// Covers: a shared value that does what this machine's own does is used here
// without asking only while it is known to allow nothing; one that allows
// something, or whose effect nobody can tell, is a question.
// Owner: the view every client shows.
#[test]
fn the_same_value_is_a_question_when_it_allows_something() {
    let default = (rho_sessions::config::agent_schema()
        .schema
        .settings
        .into_iter())
    .find(|spec| spec.key.as_str() == TIMEOUT)
    .and_then(|spec| spec.default)
    .expect("the timeout has a default");
    let named = vec![SettingChange::Set {
        key: SettingKey::new(TIMEOUT),
        value: default,
    }];
    let stands = |effects| {
        let records = vec![record(TIMEOUT, MAC, named.clone())];
        let same = item(
            TIMEOUT,
            Some(vec![reset(TIMEOUT)]),
            records,
            SharedStatus::Override,
        );
        let setting = setting(unanswered(allowing(same, effects)));
        (setting.needs_no_answer(), setting.waits())
    };
    let effects = [
        Some(vec![]),
        Some(vec![mode("supervised", "bypass")]),
        Some(vec![SharedEffect::Unknown]),
        None,
    ];
    assert_eq!(
        effects.map(stands),
        [(true, false), (false, true), (false, true), (false, true)]
    );
}

// Covers: a setting changed for all machines is used here in the same step
// only when it is all that changes here and allows nothing the person didn't
// choose: the rest of its group may still wait for them.
// Owner: a person's decisions.
#[test]
fn a_change_for_all_machines_brings_nothing_else_along() {
    let group = |threshold, target, shared: SharedValue, status| {
        item(
            THRESHOLD,
            Some(compaction(threshold, target)),
            vec![record(THRESHOLD, HERE, shared)],
            status,
        )
    };
    let change = Decision::ForAll(set(THRESHOLD, 60));
    let waits = |target| {
        unanswered(group(
            80,
            50,
            compaction(60, target),
            SharedStatus::Override,
        ))
    };
    let follows = |seen: SharedItem, now: SharedItem| {
        let now = setting(now);
        change
            .follow_up(&setting(seen), &now, &writer(HERE))
            .is_some()
    };
    let seen = |target| {
        unanswered(group(
            80,
            50,
            compaction(70, target),
            SharedStatus::Override,
        ))
    };
    assert!(follows(seen(50), waits(50)));
    assert!(!follows(seen(40), waits(40)), "the target waits too");
    let looser = Some(vec![mode("supervised", "bypass")]);
    assert!(!follows(seen(50), allowing(waits(50), looser)));
    let kept = group(80, 50, compaction(60, 50), SharedStatus::Override);
    assert!(!follows(seen(50), kept), "an override stays");
}

// Covers: a change for all machines never shares what this machine keeps for
// itself in the same group, until the person was asked with those values.
// Owner: a person's decisions.
#[test]
fn a_change_for_all_machines_leaves_out_values_kept_here() {
    let asks = |status, decision: fn(SettingChange) -> Decision| {
        let group = item(THRESHOLD, Some(compaction(60, 50)), vec![], status);
        decision(set(TARGET, 40))
            .request(&setting(group), &writer(HERE))
            .is_some()
    };
    let kept = SharedStatus::Override;
    assert_eq!(
        [
            asks(SharedStatus::Separate, Decision::ForAll),
            asks(kept.clone(), Decision::ForAll),
            asks(kept, Decision::ForAllWithKept),
        ],
        [true, false, true]
    );

    // They stay kept, also when the shared value is the same.
    let group =
        |records, status| setting(item(THRESHOLD, Some(compaction(60, 50)), records, status));
    let seen = group(vec![], SharedStatus::Override);
    let now = group(
        vec![record(THRESHOLD, HERE, compaction(60, 50))],
        SharedStatus::Override,
    );
    let agreed = Decision::ForAllWithKept(set(TARGET, 50));
    assert_eq!(agreed.follow_up(&seen, &now, &writer(HERE)), None);
}

// Covers: what is said to go along with a changed number is what the machines
// then use: an unset one follows the change, not the number it replaces.
// Owner: what a person reads before and after they share a group.
#[test]
fn an_unset_number_is_named_as_the_change_leaves_it() {
    let unset = || vec![reset(TARGET), reset(THRESHOLD)];
    let threshold_only = || vec![reset(TARGET), set(THRESHOLD, 40)];
    let cases = [
        (unset(), set(THRESHOLD, 40), "20%"),
        (threshold_only(), set(THRESHOLD, 70), "50%"),
        (threshold_only(), reset(THRESHOLD), "Automatic"),
        (compaction(40, 6), reset(THRESHOLD), "6%"),
    ];
    for (here, change, target) in cases {
        let group = item(THRESHOLD, Some(here), vec![], SharedStatus::Separate);
        assert_eq!(
            view(vec![]).beside(&setting(group), &change),
            [("Compact target".to_owned(), target.to_owned())],
            "{change:?}"
        );
    }
}

// Covers: a person who sets a looser mode on all machines isn't asked about
// it once more here.
// Owner: a person's decisions.
#[test]
fn a_mode_chosen_for_all_machines_is_agreed_to_here() {
    const MODE: &str = "behavior.permission_mode";
    let value = |mode: &str| {
        vec![SettingChange::Set {
            key: SettingKey::new(MODE),
            value: SettingValue::Text(mode.to_owned()),
        }]
    };
    let one = |shared: &str, status| {
        let records = vec![record(MODE, HERE, value(shared))];
        item(MODE, Some(value("supervised")), records, status)
    };
    let seen = setting(one("supervised", SharedStatus::Following));
    let now = setting(allowing(
        one("bypass", SharedStatus::ApprovalRequired),
        Some(vec![mode("supervised", "bypass")]),
    ));
    let chosen = Decision::ForAll(value("bypass").remove(0));
    assert!(chosen.follow_up(&seen, &now, &writer(HERE)).is_some());
}

// Covers: turning syncing on waits for a connected machine that hasn't said
// whether it syncs, not for one whose rho can't, which isn't one to set up
// next either.
// Owner: who may sync, as every client reads it.
#[test]
fn a_connected_machine_whose_rho_cannot_sync_is_not_waited_for() {
    let mut view = view(Vec::new());
    let mac = &mut view.machines.as_mut().unwrap()[0];
    mac.state = LinkState::Online {
        since: 0,
        rtt_ms: None,
    };
    let next = |view: &View| view.could_join().count();
    assert_eq!(
        (may_yet_tell(&view, /*connecting*/ false), next(&view)),
        (true, 1)
    );
    view.setup.needs_update = vec![DaemonId::new(MAC).unwrap()];
    assert_eq!(
        (may_yet_tell(&view, /*connecting*/ false), next(&view)),
        (false, 0)
    );
}

/// `view` in the seven days in which it can be restored.
pub(super) fn restorable(mut view: View) -> View {
    view.setup.can_undo = true;
    view
}

// Covers: a restore is offered only where a person can be told all it allows:
// not with an effect this rho has no name for, nor while the settings can't
// be read, nor after seven days.
// Owner: the view every client shows.
#[test]
fn a_restore_is_offered_only_with_all_it_allows() {
    let offered = |allows: Vec<SharedEffect>| {
        let mut view = restorable(view(vec![]));
        view.checks = true;
        view.setup.restore = Some(SharedRestore::new(allows));
        view
    };
    let bypass = || mode("supervised", "bypass");
    let mut unreadable = offered(vec![]);
    unreadable.setup.restore = None;
    unreadable.setup.settings = SharedSettings::Unavailable {
        reason: SharedUnavailable::Saving,
    };
    let mut late = offered(vec![]);
    late.setup.can_undo = false;
    let said = [
        offered(vec![]),
        offered(vec![bypass(), bypass()]),
        offered(vec![bypass(), SharedEffect::Unknown]),
        offered(vec![mode("supervised", "a newer mode")]),
        unreadable,
        late,
    ]
    .map(|view| view.restore().map(|allows| allows.len()));
    assert_eq!(
        said,
        [
            Ok(0),
            Ok(2),
            Err(NoRestore::UpdateRequired),
            Err(NoRestore::UpdateRequired),
            Err(NoRestore::Unreadable(Unreadable::StillSaving)),
            Err(NoRestore::Expired),
        ]
    );
}
