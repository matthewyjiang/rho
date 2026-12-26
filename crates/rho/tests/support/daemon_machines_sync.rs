//! `rho machines sync`, through the real binary at a real terminal, between
//! linked machines in sandboxed homes, each with its own daemon.

use std::collections::VecDeque;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        MeshLink, MeshLinkCode, MeshRename, SharedFollow, SharedFollowParams, SharedGet,
        SharedGetParams, SharedItem, SharedSet, SharedSetParams, SharedSettings, SharedStart,
        SharedStartParams, SharedStatus, SharedUnavailable, SharedValue, SharedWriter,
    },
    AnyPairing, CodePairing, DaemonId, MeshLinkCodeParams, MeshLinkParams, MeshRenameParams,
    SettingChange, SettingValue,
};
use rho_tui_pty::{PtyHarness, PtySize, WaitTimeout};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

use super::{
    mesh_join::{link, Machine},
    sessions::DEADLINE,
};

const RETRIES: &str = "behavior.provider_max_retries";
const TIMEOUT: &str = "questionnaire.timeout_seconds";
const MODE: &str = "behavior.permission_mode";
const THRESHOLD: &str = "compaction.compact_threshold_percent";

const WAIT: WaitTimeout = WaitTimeout {
    duration: DEADLINE,
    label: "rho machines sync",
};

/// Names `machine`, and gives it settings of its own.
async fn prepare(machine: &Machine, name: &str, values: [i64; 3]) {
    let path = &machine.sandbox.isolated.config_path;
    let config = std::fs::read_to_string(path).unwrap();
    let mut config: toml_edit::DocumentMut = config.parse().unwrap();
    for (key, value) in [RETRIES, TIMEOUT, THRESHOLD].into_iter().zip(values) {
        let (section, key) = key.split_once('.').unwrap();
        config[section][key] = toml_edit::value(value);
    }
    std::fs::write(path, config.to_string()).unwrap();
    machine
        .client
        .request::<MeshRename>(&MeshRenameParams::new(name))
        .await
        .unwrap();
}

/// What `machine` holds of the three settings, and how each stands there;
/// `None` for one that isn't a number of its own.
async fn held(machine: &Machine) -> [(Option<u64>, SharedStatus); 3] {
    let setup = machine
        .client
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    [RETRIES, TIMEOUT, THRESHOLD].map(|key| {
        let item = (setup.items().unwrap().iter())
            .find(|item| item.item.as_str() == key)
            .expect("the machine knows the setting");
        let value = item.local.as_ref().and_then(|local| {
            local.value.iter().find_map(|change| match change {
                SettingChange::Set {
                    key: set,
                    value: SettingValue::Integer(value),
                } if set.as_str() == key => Some(*value),
                _ => None,
            })
        });
        (value, item.status.clone())
    })
}

/// `rho machines sync ARGS` on `machine`, at a terminal 60 columns wide.
fn at_terminal(machine: &Machine, args: &[&str]) -> PtyHarness {
    let args: Vec<_> = ["machines", "sync"].iter().chain(args).copied().collect();
    PtyHarness::spawn_command(
        env!("CARGO_BIN_EXE_rho").as_ref(),
        &args,
        PtySize { rows: 40, cols: 60 },
        &machine.sandbox.isolated.command_env(),
        Some(&machine.sandbox.workspace),
        "machines-sync",
    )
    .unwrap()
}

/// Answers each question `asked` marks, in turn, once it is there.
fn answer(terminal: &mut PtyHarness, asked: &str, answers: &[&str]) {
    for (at, answer) in answers.iter().enumerate() {
        terminal
            .wait_for_raw_sequence_occurrences(asked.as_bytes(), at + 1, WAIT)
            .unwrap();
        terminal
            .inject_bytes(format!("{answer}\r").as_bytes())
            .unwrap();
    }
}

/// Whether `rho machines sync ARGS` succeeds with no terminal to ask at.
async fn runs(machine: &Machine, args: &[&str]) -> bool {
    tokio::process::Command::from(machine.sandbox.rho("fixed"))
        .args(["machines", "sync"])
        .args(args)
        .status()
        .await
        .unwrap()
        .success()
}

/// `machine`'s permission mode as it syncs it.
pub(super) async fn mode(machine: &Machine) -> (Option<SharedWriter>, SharedItem) {
    let get = SharedGetParams::default();
    let setup = machine.client.request::<SharedGet>(&get).await.unwrap();
    let mode = (setup.items().unwrap().iter())
        .find(|item| item.item.as_str() == MODE)
        .expect("the machine knows the setting");
    (setup.writer.clone(), mode.clone())
}

/// A machine in Bypass that syncs with one that shares `shared`.
pub(super) async fn in_bypass_beside(shared: &str) -> (Machine, Machine) {
    let (workstation, node) = tokio::join!(Machine::serving(), Machine::start());
    workstation.sandbox.set_config(shared, "");
    node.sandbox.set_config("bypass", "");
    link(&node, &workstation).await;
    assert!(runs(&workstation, &["start", "--yes"]).await);
    let started = SharedStartParams::default();
    node.client.request::<SharedStart>(&started).await.unwrap();
    (node.sandbox)
        .poll_until("the shared mode", async || {
            (!mode(&node).await.1.records.is_empty()).then_some(())
        })
        .await;
    (node, workstation)
}

/// Has `workstation` share Supervised, which `node`, in the shared Bypass, takes
/// unasked: the permission group `node` has then.
pub(super) async fn make_stricter(node: &Machine, workstation: &Machine) -> SharedValue {
    let (writer, shared) = mode(workstation).await;
    let mut value = shared.records[0].value.clone();
    for change in &mut value {
        if change.key().as_str() == MODE {
            *change = SettingChange::Set {
                key: change.key().clone(),
                value: SettingValue::Text("supervised".into()),
            };
        }
    }
    let stricter = SharedSetParams::Edit {
        writer: writer.unwrap(),
        item: shared.item,
        seen: shared.records[0].counts.clone(),
        value: value.clone(),
        local: None,
    };
    (workstation.client)
        .request::<SharedSet>(&stricter)
        .await
        .unwrap();
    let is_stricter = async || {
        let here = mode(node).await.1.local.unwrap();
        (here.value == value).then_some(())
    };
    (node.sandbox)
        .poll_until("the stricter mode", is_stricter)
        .await;
    value
}

/// A machine that took the shared Supervised in place of its own Bypass,
/// which a restore brings back, and the one it syncs with.
pub(super) async fn left_bypass() -> (Machine, Machine) {
    let (node, workstation) = in_bypass_beside("supervised").await;
    let (writer, mode) = mode(&node).await;
    let allows = mode.choices[0].allows.clone().unwrap();
    let local = mode.local.unwrap();
    let follow = SharedFollowParams::new(writer.unwrap(), mode.item, mode.records, local, allows);
    let took = node.client.request::<SharedFollow>(&follow).await.unwrap();
    assert_eq!(took.status, SharedStatus::Following);
    (node, workstation)
}

// Covers: a restore that brings Bypass back says what that allows, before
// the question and also with `--yes`, which asks none.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_that_brings_bypass_back_says_so_first() {
    let (node, _workstation) = left_bypass().await;
    let mut asks = at_terminal(&node, &["stop", "--restore"]);
    answer(&mut asks, "[y/N] ", &["n"]);
    asks.wait_for_exit(WAIT).unwrap();
    let said = String::from_utf8_lossy(asks.raw_output()).into_owned();
    let (before, _) = said.split_once("stop syncing on ").unwrap();
    assert!(before.contains("Bypass: "), "{said}");

    let restored = tokio::process::Command::from(node.sandbox.rho("fixed"))
        .args(["machines", "sync", "stop", "--restore", "--yes"])
        .output()
        .await
        .unwrap();
    let said = String::from_utf8(restored.stdout).unwrap();
    let (before, _) = said.split_once("stopped syncing").unwrap();
    assert!(before.contains("Bypass: "), "{said}");
    let config = std::fs::read_to_string(&node.sandbox.isolated.config_path).unwrap();
    assert!(config.contains("permission_mode = \"bypass\""), "{config}");
}

// Covers: Bypass isn't restored when another machine made this one stricter
// only while the question was open: it asks again, now naming Bypass.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_asked_about_in_bypass_does_not_bring_it_back_later() {
    let (node, workstation) = in_bypass_beside("bypass").await;
    let mut asks = at_terminal(&node, &["stop", "--restore"]);
    asks.wait_for_raw_sequence_occurrences(b"[y/N] ", 1, WAIT)
        .unwrap();

    let stricter = make_stricter(&node, &workstation).await;

    let told = String::from_utf8_lossy(asks.raw_output()).into_owned();
    assert!(!told.contains("Bypass: "), "{told}");
    asks.inject_bytes(b"y\r").unwrap();
    asks.wait_for_raw_sequence_occurrences(b"[y/N] ", 2, WAIT)
        .unwrap();
    let told = String::from_utf8_lossy(asks.raw_output()).into_owned();
    assert!(told.contains("Bypass: "), "{told}");
    asks.inject_bytes(b"n\r").unwrap();
    asks.wait_for_exit(WAIT).unwrap();
    let (writer, here) = mode(&node).await;
    assert_eq!(here.local.unwrap().value, stricter);
    assert!(writer.is_some(), "it still syncs");
}

// Covers: a restore answered while the settings can't be read, as when
// config.toml is broken, is refused with the reason, not as if a setting had
// changed.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_answered_while_the_settings_cannot_be_read_says_why() {
    let (node, _workstation) = in_bypass_beside("bypass").await;
    let mut asks = at_terminal(&node, &["stop", "--restore"]);
    asks.wait_for_raw_sequence_occurrences(b"[y/N] ", 1, WAIT)
        .unwrap();

    std::fs::write(&node.sandbox.isolated.config_path, "permission_mode = ").unwrap();
    (node.sandbox)
        .poll_until("settings that can't be read", async || {
            let get = SharedGetParams::default();
            let setup = node.client.request::<SharedGet>(&get).await.unwrap();
            match setup.settings {
                SharedSettings::Unavailable {
                    reason: SharedUnavailable::Unreadable { .. },
                } => Some(()),
                _ => None,
            }
        })
        .await;

    asks.inject_bytes(b"y\r").unwrap();
    assert_ne!(asks.wait_for_exit(WAIT).unwrap(), 0);
    let said = String::from_utf8_lossy(asks.raw_output()).into_owned();
    assert!(said.contains("config.toml can't be read"), "{said}");
    let get = SharedGetParams::default();
    let setup = node.client.request::<SharedGet>(&get).await.unwrap();
    assert!(setup.writer.is_some(), "it still syncs");
}

// Covers: a person at node0 joins the settings workstation shares, which
// says what its Bypass allows before the yes that shares it. Nothing
// happens before the yes, nor without a terminal to ask at. Leaving after it
// keeps every value and leaves the choices for `review`, which takes the
// shared value here, gives this machine's to workstation, or keeps the two
// apart. `review` then gives the override to all machines too, and `stop
// --restore` gives node0 its own settings back. It can also stop while
// its config.toml is broken.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn joining_leaves_each_difference_to_a_person_and_stopping_takes_it_back() {
    use SharedStatus::{Following, Override, Separate};
    let (workstation, node) = tokio::join!(Machine::serving(), Machine::start());
    prepare(&workstation, "workstation", [7, 300, 80]).await;
    prepare(&node, "node0", [3, 120, 85]).await;
    link(&node, &workstation).await;
    // One changed after it was shown isn't shared until it is shown again.
    let shared = &workstation.sandbox.isolated.config_path;
    let shown = std::fs::read_to_string(shared).unwrap();
    let changed = shown.replace("provider_max_retries = 7", "provider_max_retries = 8");
    assert_ne!(changed, shown);
    let starts = [
        ("sync workstation? [y/N] ", &changed, false),
        ("share them? [y/N] ", &shown, true),
    ];
    for (question, meanwhile, shares) in starts {
        let mut starting = at_terminal(&workstation, &["start"]);
        starting
            .wait_for_raw_sequence_occurrences(question.as_bytes(), 1, WAIT)
            .unwrap();
        if !shares {
            let said = String::from_utf8_lossy(starting.raw_output());
            let before = said.split(question).next().unwrap();
            assert!(before.contains("  Bypass: "), "{said}");
        }
        std::fs::write(shared, meanwhile).unwrap();
        starting.inject_bytes(b"y\r").unwrap();
        assert_eq!(starting.wait_for_exit(WAIT).unwrap() == 0, shares);
        let [(_, retries), (_, timeout), _] = held(&workstation).await;
        assert_eq!(timeout, Following);
        assert_eq!(retries == Following, shares);
        std::fs::write(shared, &shown).unwrap();
    }
    let config = &node.sandbox.isolated.config_path;
    let own = std::fs::read_to_string(config).unwrap();
    let apart = [
        (Some(3), Separate),
        (Some(120), Separate),
        (Some(85), Separate),
    ];

    let (agree, choice) = ("sync node0? [y/N] ", "[L]eave: ");
    let mut left = at_terminal(&node, &["join"]);
    left.wait_for_raw_sequence_occurrences(agree.as_bytes(), 1, WAIT)
        .unwrap();
    left.inject_bytes(b"\x03").unwrap();
    assert_ne!(left.wait_for_exit(WAIT).unwrap(), 0);
    assert!(!runs(&node, &["join"]).await, "it has nobody to ask");
    assert_eq!(held(&node).await, apart);

    let mut joining = at_terminal(&node, &["join"]);
    answer(&mut joining, agree, &["y"]);
    joining
        .wait_for_raw_sequence_occurrences(choice.as_bytes(), 1, WAIT)
        .unwrap();
    joining.inject_bytes(b"\x03").unwrap();
    assert_ne!(joining.wait_for_exit(WAIT).unwrap(), 0);
    assert_eq!(std::fs::read_to_string(config).unwrap(), own);

    let mut choosing = at_terminal(&node, &["review"]);
    answer(&mut choosing, choice, &["u", "a", "k"]);
    assert_eq!(choosing.wait_for_exit(WAIT).unwrap(), 0);
    assert_eq!(
        held(&node).await,
        [
            (Some(7), Following),
            (Some(120), Following),
            (Some(85), Override),
        ]
    );
    let shared = [
        (Some(7), Following),
        (Some(120), Following),
        (Some(80), Following),
    ];
    workstation
        .sandbox
        .poll_until("node0's timeout on workstation", async || {
            (held(&workstation).await == shared).then_some(())
        })
        .await;

    let mut review = at_terminal(&node, &["review"]);
    answer(&mut review, choice, &["a"]);
    assert_eq!(review.wait_for_exit(WAIT).unwrap(), 0);
    let shared = [
        (Some(7), Following),
        (Some(120), Following),
        (Some(85), Following),
    ];
    assert_eq!(held(&node).await, shared);
    workstation
        .sandbox
        .poll_until("node0's threshold on workstation", async || {
            (held(&workstation).await == shared).then_some(())
        })
        .await;

    assert!(runs(&node, &["stop", "--restore", "--yes"]).await);
    assert_eq!(held(&node).await, apart);
    assert_eq!(held(&workstation).await, shared);

    // node0 has no bridge, so its daemon needs the file to find its links.
    assert!(runs(&node, &["join", "--keep-separate"]).await);
    let own = std::fs::read_to_string(config).unwrap();
    std::fs::write(config, format!("{own}[[[\n")).unwrap();
    assert!(!runs(&node, &[]).await, "it can't read its settings");
    assert!(runs(&node, &["stop", "--yes"]).await);
    std::fs::write(config, own).unwrap();
    assert_eq!(held(&node).await, apart);
}

// Covers: node0 joins before anyone shares, so workstation's `start` must
// still share. A yes to the shared model waits on node0, which isn't signed
// in to its provider, and can be taken back.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_waits_for_a_sign_in_can_be_taken_back() {
    let (workstation, node) = tokio::join!(Machine::serving(), Machine::start());
    let path = &workstation.sandbox.isolated.config_path;
    let config = std::fs::read_to_string(path).unwrap();
    let other = config
        .replace("\"xai\"", "\"openai\"")
        .replace("\"grok-fixture\"", "\"gpt-5.5\"")
        .replace("\"xai-oauth\"", "\"api-key\"");
    assert_ne!(other, config);
    std::fs::write(path, other).unwrap();
    link(&node, &workstation).await;
    assert!(runs(&node, &["join", "--keep-separate"]).await);
    assert!(runs(&workstation, &["start", "--yes"]).await);

    let own = std::fs::read_to_string(&node.sandbox.isolated.config_path).unwrap();
    let model = async || {
        let setup = (node.client)
            .request::<SharedGet>(&SharedGetParams::default())
            .await
            .unwrap();
        let mut items = setup.items().unwrap().iter();
        let item = items.find(|item| item.item.as_str() == "model").unwrap();
        (item.records.len(), item.unanswered, item.status.clone())
    };
    node.sandbox
        .poll_until("workstation's model on node0", async || {
            (model().await.0 == 1).then_some(())
        })
        .await;
    let waits = SharedStatus::SignInRequired {
        provider: "openai".to_owned(),
    };
    for (said, status) in [("u", waits), ("k", SharedStatus::Override)] {
        let mut review = at_terminal(&node, &["review"]);
        answer(&mut review, "[L]eave: ", &[said]);
        assert_eq!(review.wait_for_exit(WAIT).unwrap(), 0);
        assert_eq!(model().await, (1, false, status));
    }
    assert_eq!(
        std::fs::read_to_string(&node.sandbox.isolated.config_path).unwrap(),
        own
    );
}

// Covers: a machine that syncs is named at workstation's question, but stops
// before the yes, so workstation's settings are shared only after another
// question, which shows them.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_the_question_did_not_name_are_asked_about_before_they_are_shared() {
    let (workstation, node) = tokio::join!(Machine::serving(), Machine::start());
    prepare(&workstation, "workstation", [7, 300, 80]).await;
    link(&node, &workstation).await;
    let others = async |count: usize| {
        let known = async || {
            let setup = (workstation.client)
                .request::<SharedGet>(&SharedGetParams::default())
                .await
                .unwrap();
            (setup.machines.len() == count).then_some(())
        };
        (workstation.sandbox)
            .poll_until("whether node0 syncs, on workstation", known)
            .await;
    };
    assert!(runs(&node, &["join", "--keep-separate"]).await);
    others(1).await;

    let mut starting = at_terminal(&workstation, &["start"]);
    starting
        .wait_for_raw_sequence_occurrences(b"sync workstation? [y/N] ", 1, WAIT)
        .unwrap();
    assert!(runs(&node, &["stop", "--yes"]).await);
    others(0).await;
    starting.inject_bytes(b"y\r").unwrap();
    starting
        .wait_for_raw_sequence_occurrences(b"share them? [y/N] ", 1, WAIT)
        .unwrap();
    let standing = async || held(&workstation).await.map(|(_, status)| status);
    assert_eq!(standing().await, [const { SharedStatus::Separate }; 3]);
    starting.inject_bytes(b"y\r").unwrap();
    assert_eq!(starting.wait_for_exit(WAIT).unwrap(), 0);
    assert_eq!(standing().await, [const { SharedStatus::Following }; 3]);
}

/// Listens where a machine may be linked through to the bridge at `bridge`,
/// and makes each of the two look to the other as one whose rho can't sync.
/// Every connection ends with the set.
async fn relay_as_older(bridge: &str) -> (JoinSet<()>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let bridge = bridge.to_owned();
    let mut relay = JoinSet::new();
    relay.spawn(async move {
        let mut connections = JoinSet::new();
        while let Ok((near, _)) = listener.accept().await {
            let (near_read, near_write) = near.into_split();
            let far = TcpStream::connect(&bridge).await.unwrap();
            let (far_read, far_write) = far.into_split();
            connections.spawn(pass_as_older(near_read, far_write));
            connections.spawn(pass_as_older(far_read, near_write));
        }
    });
    (relay, address)
}

/// Passes on what it reads, with the feature a hello names for syncing
/// renamed to one no rho knows.
///
/// A WebSocket masks what a client sends by repeating four bytes over it, so
/// two bytes four apart differ as they do in the text, masked or not.
async fn pass_as_older(mut from: impl AsyncRead + Unpin, mut to: impl AsyncWrite + Unpin) {
    const FEATURE: &[u8] = b"\"shared_setup";
    let apart = |text: &[u8]| -> Vec<u8> {
        let pairs = text.iter().zip(&text[4..]);
        pairs.map(|(one, other)| one ^ other).collect()
    };
    let named = apart(FEATURE);
    // The last bytes read, as the name may come in two reads.
    let mut last = VecDeque::from([0; FEATURE.len()]);
    let mut buffer = vec![0; 64 * 1024];
    while let Ok(read @ 1..) = from.read(&mut buffer).await {
        for byte in &mut buffer[..read] {
            last.pop_front();
            last.push_back(*byte);
            if apart(last.make_contiguous()) == named {
                *byte ^= 1;
            }
        }
        if to.write_all(&buffer[..read]).await.is_err() {
            return;
        }
    }
    let _ = to.shutdown().await;
}

// Covers: a linked machine whose rho can't sync is listed as that while it is
// connected, and no longer. The other shares its settings without it, and
// has nobody to join.
// Owner: the machines CLI over two real daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_whose_rho_cannot_sync_is_listed_while_connected() {
    let (workstation, node) = tokio::join!(Machine::serving(), Machine::start());
    let (relay, address) = relay_as_older(workstation.address()).await;
    let code = (workstation.client)
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .unwrap();
    let Ok(AnyPairing::Code(code)) = code.pairing.parse() else {
        panic!("a link code");
    };
    let url = format!("ws://{address}/ws").parse().unwrap();
    let through = CodePairing::new(url, code.code, code.name).for_link(workstation.identity().id);
    (node.client)
        .request::<MeshLink>(&MeshLinkParams::new(through.to_string()))
        .await
        .unwrap();
    let listed = async |machine: &Machine, expected: Vec<DaemonId>| {
        let now = async || {
            let setup = (machine.client)
                .request::<SharedGet>(&SharedGetParams::default())
                .await
                .unwrap();
            (setup.needs_update == expected).then_some(())
        };
        (machine.sandbox)
            .poll_until("the machines whose rho can't sync", now)
            .await;
    };
    listed(&node, vec![workstation.identity().id]).await;
    listed(&workstation, vec![node.identity().id]).await;

    assert!(!runs(&node, &["join", "--keep-separate"]).await);
    let setup = (node.client)
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap();
    assert_eq!(setup.writer, None, "node0 didn't turn syncing on");
    assert!(runs(&workstation, &["start", "--yes"]).await);
    let standing = held(&workstation).await.map(|(_, status)| status);
    assert_eq!(standing, [const { SharedStatus::Following }; 3]);

    drop(relay);
    listed(&node, Vec::new()).await;
    listed(&workstation, Vec::new()).await;
}
