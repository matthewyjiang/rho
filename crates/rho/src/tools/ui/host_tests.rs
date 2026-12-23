use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const CONFIRM: &str = r#"root = Column([question, Button(Text("Merge"), action=Event("merge", {branch: "fix"}))])
question = Text("Merge?")"#;

fn request(express: &str, surface: &str) -> SurfaceRequest {
    SurfaceRequest {
        express: express.to_owned(),
        surface: Some(surface.to_owned()),
    }
}

/// A2UI's `action` message for event `name` of `component` on `surface`.
fn pressed(surface: &str, component: &str, name: &str) -> Value {
    json!({
        "version": "1.0",
        "action": {
            "name": name,
            "surfaceId": surface,
            "sourceComponentId": component,
            "timestamp": "2026-01-01T00:00:00Z",
            "context": {"branch": "fix"},
        },
    })
}

/// The id of the component of `content` that is a `kind`.
fn component_id(content: &SurfaceContent, kind: &str) -> String {
    content.messages[0]["createSurface"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["component"] == kind)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

// Covers: a call refused after the processor took its createSurface must
// not leave the surface behind, or the model's corrected call is refused
// as a duplicate and clients never see the surface the daemon holds
// Owner: surface host
#[test]
fn a_refused_call_leaves_no_surface_behind() {
    let host = SurfaceHost::default();
    let unresolvable = request(r#"root = Text(formatString("${nope()}"))"#, "s");

    let refused = host.show("call-1", &unresolvable);
    let corrected = host.show("call-2", &request(CONFIRM, "s"));

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(
        corrected.map(|content| content.surface.clone()),
        Ok("s".to_owned())
    );
}

// Covers: replay and the live tool both show a call; the second must get
// the first's surface, id included, not a refusal for creating it twice
// Owner: surface host
#[test]
fn showing_a_call_again_returns_what_it_showed() {
    let host = SurfaceHost::default();
    let unnamed = SurfaceRequest {
        express: CONFIRM.to_owned(),
        surface: None,
    };

    let first = host.show("call-1", &unnamed).unwrap();
    let again = host.show("call-1", &unnamed).unwrap();

    assert!(Arc::ptr_eq(&first, &again));
}

// Covers: an action sent as its waiting call is cancelled must not be
// lost; the next turn delivers it
// Owner: surface host
#[test]
fn an_action_whose_call_stopped_waiting_is_kept_for_a_turn() {
    let host = SurfaceHost::default();
    let content = host.show("call-1", &request(CONFIRM, "s")).unwrap();
    let button = component_id(&content, "Button");
    let _viewer = host.viewer();
    let asked_again = request(r#"question = Text("Merge now?")"#, "s");
    drop(host.show_waiting("call-2", &asked_again).unwrap());

    host.act("s", &pressed("s", &button, "merge"), None)
        .unwrap();

    assert_eq!(
        host.take_actions(),
        vec![SurfaceAction {
            surface: "s".to_owned(),
            action: pressed("s", &button, "merge")["action"].clone(),
        }]
    );
}

// Covers: a client must not hand the model an action the surface cannot
// send
// Owner: surface host
#[test]
fn an_action_the_surface_cannot_send_is_refused() {
    let host = SurfaceHost::default();
    let content = host.show("call-1", &request(CONFIRM, "s")).unwrap();
    let button = component_id(&content, "Button");
    let text = component_id(&content, "Text");
    let cases = [
        (
            "another surface",
            "other",
            pressed("other", &button, "merge"),
        ),
        (
            "a message about another surface",
            "s",
            pressed("other", &button, "merge"),
        ),
        (
            "a component the surface lacks",
            "s",
            pressed("s", "missing", "merge"),
        ),
        (
            "a component with no action",
            "s",
            pressed("s", &text, "merge"),
        ),
        (
            "an action the component lacks",
            "s",
            pressed("s", &button, "delete"),
        ),
        ("no action message", "s", json!({"name": "merge"})),
    ];

    for (case, surface, message) in cases {
        assert!(host.act(surface, &message, None).is_err(), "{case}");
    }
    assert_eq!(host.take_actions(), Vec::new());
}

// Covers: an update to a surface the client already shows can be acted on
// at once, so the call that shows it and waits must get that action; it
// must not sit in the queue for a turn while the call waits on
// Owner: surface host
#[tokio::test]
async fn a_waiting_call_gets_the_next_action_on_a_surface_already_shown() {
    let host = SurfaceHost::default();
    let _viewer = host.viewer();
    let content = host.show("call-1", &request(CONFIRM, "s")).unwrap();
    let button = component_id(&content, "Button");
    let update = request(r#"question = Text("Merge now?")"#, "s");

    let (_, mut waiting) = host.show_waiting("call-2", &update).unwrap();
    host.act("s", &pressed("s", &button, "merge"), None)
        .unwrap();

    assert_eq!(
        (waiting.action().await.ok(), host.take_actions()),
        (
            Some(SurfaceAction {
                surface: "s".to_owned(),
                action: pressed("s", &button, "merge")["action"].clone(),
            }),
            Vec::new(),
        )
    );
}

// Covers: an action handed to a waiting call as its turn is cancelled
// must not be lost with the call; the next turn delivers it
// Owner: surface host
#[test]
fn an_action_a_cancelled_call_already_had_is_kept_for_a_turn() {
    let host = SurfaceHost::default();
    let _viewer = host.viewer();
    let (content, waiting) = host.show_waiting("call-1", &request(CONFIRM, "s")).unwrap();
    let button = component_id(&content, "Button");
    host.act("s", &pressed("s", &button, "merge"), None)
        .unwrap();

    drop(waiting);

    assert_eq!(
        host.take_actions(),
        vec![SurfaceAction {
            surface: "s".to_owned(),
            action: pressed("s", &button, "merge")["action"].clone(),
        }]
    );
}

// Covers: a call must not wait for the user while no client that draws
// surfaces follows the session, and a call refused for that must show
// nothing, or its surface id is taken by a surface nobody was sent
// Owner: surface host
#[test]
fn a_call_waits_only_while_a_client_that_draws_surfaces_follows() {
    let host = SurfaceHost::default();

    let unwatched = host.show_waiting("call-1", &request(CONFIRM, "s")).err();
    let viewer = host.viewer();
    let watched = host.show_waiting("call-2", &request(CONFIRM, "s")).is_ok();
    drop(viewer);
    let left = host.show_waiting("call-3", &request(CONFIRM, "t")).err();

    assert_eq!(
        (unwatched.is_some(), watched, left.is_some()),
        (true, true, true)
    );
}

// Covers: a reload shows again what a saved `ui` call showed live; a
// notation call showed nothing, even when it also gave a block
// Owner: surface replay
#[test]
fn replay_reads_a_saved_call_as_the_live_call_did() {
    let cases = [
        (
            json!({"express": CONFIRM, "surface": "s"}),
            Some(request(CONFIRM, "s")),
        ),
        (json!({"notation": true}), None),
        (
            json!({"notation": true, "express": CONFIRM, "surface": "s"}),
            None,
        ),
        (
            json!({"notation": false, "part": 1, "express": CONFIRM, "surface": "s"}),
            Some(request(CONFIRM, "s")),
        ),
    ];
    for (arguments, expected) in cases {
        assert_eq!(
            SurfaceRequest::of_arguments(&arguments),
            expected,
            "{arguments}"
        );
    }
}

const BOARD: &str = r#"surface("s", sendDataModel=true)
root = Card(Column([q1, merge]))
q1 = Button(Text("q1: which token store?"), action=Event("answer", {item: "q1", choice: "keyring"}))
merge = Text("merge: PR 2650 waits on you")
$/seen = 1"#;

const NOOP: &str = "$/pinned = true";

const DROP_Q1: &str = r#"surface("s", update=true)
root = Card(Column([merge]))"#;

const ADD_REVIEW: &str = r#"surface("s", update=true)
root = Card(Column([q1, merge, review]))
review = Text("review: PR 2651 needs a look")"#;

/// The kind of each message, as `createSurface`.
fn kinds(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| message.as_object()?.keys().find(|key| *key != "version"))
        .cloned()
        .collect()
}

/// What the host holds of a surface.
#[derive(Clone, Debug, PartialEq)]
struct Held {
    components: Vec<rho_a2ui::Component>,
    data: Option<Value>,
    catalog: Option<String>,
    sends_data_model: bool,
}

/// What the host holds of surface `s`.
fn held(host: &SurfaceHost) -> Option<Held> {
    let state = host.state();
    let shown = state.processor.surface("s")?;
    Some(Held {
        components: shown.components().to_vec(),
        data: shown.data().get(&rho_a2ui::Pointer::root()).cloned(),
        catalog: shown.default_catalog().map(str::to_owned),
        sends_data_model: shown.sends_data_model(),
    })
}

/// The ids of the components the host holds on surface `s`.
fn held_ids(host: &SurfaceHost) -> Vec<String> {
    held(host)
        .map(|held| held.components.iter().map(|c| c.id().to_owned()).collect())
        .unwrap_or_default()
}

/// The strings of `items`, owned.
fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

// Covers: an update whose new root leaves out components earlier calls
// showed must show the surface again with only what the root reaches and
// its data kept, or the host and clients keep components nobody can see;
// one that leaves nothing out passes through. A component the call itself
// leaves unreached, or a later reference to a removed one, is refused.
// Owner: surface host
#[test]
fn an_update_shows_only_what_its_new_root_reaches() {
    let stray = r#"surface("s", update=true)
stray = Text("never placed")"#;
    let drop_and_stray = r#"surface("s", update=true)
root = Card(Column([merge]))
stray = Text("never placed")"#;
    let name_q1 = r#"surface("s", update=true)
root = Card(Column([q1, merge]))"#;
    let board = ["root", "root_child", "q1", "q1_child", "merge"];
    struct Case<'a> {
        name: &'a str,
        updates: &'a [&'a str],
        /// The kinds of message the last update showed, or `None` when it
        /// was refused.
        shown: Option<&'a [&'a str]>,
        held: &'a [&'a str],
    }
    let cases = [
        Case {
            name: "drops an item",
            updates: &[DROP_Q1],
            shown: Some(&["deleteSurface", "createSurface"]),
            held: &["root", "root_child", "merge"],
        },
        Case {
            name: "adds an item",
            updates: &[ADD_REVIEW],
            shown: Some(&["updateComponents"]),
            held: &["root", "root_child", "q1", "q1_child", "merge", "review"],
        },
        Case {
            name: "leaves its own component unreached",
            updates: &[stray],
            shown: None,
            held: &board,
        },
        Case {
            name: "drops an item and leaves its own unreached",
            updates: &[drop_and_stray],
            shown: None,
            held: &board,
        },
        Case {
            name: "names an item an earlier update removed",
            updates: &[DROP_Q1, name_q1],
            shown: None,
            held: &["root", "root_child", "merge"],
        },
    ];
    for case in cases {
        let host = SurfaceHost::default();
        host.show("call-0", &request(BOARD, "s")).unwrap();
        let mut last = None;
        for (index, update) in case.updates.iter().enumerate() {
            last = Some(host.show(&format!("call-{}", index + 1), &request(update, "s")));
        }
        let last = last.unwrap().ok().map(|content| kinds(&content.messages));
        let Held {
            data,
            catalog,
            sends_data_model,
            ..
        } = held(&host).unwrap();
        assert_eq!(
            (last, held_ids(&host), data, catalog, sends_data_model),
            (
                case.shown.map(owned),
                owned(case.held),
                Some(json!({"seen": 1})),
                Some(Catalog::basic().id().to_owned()),
                true,
            ),
            "{}",
            case.name
        );
    }
}

/// The messages `host` shows for call `id` of `express` on surface `s`.
fn shown_by(host: &SurfaceHost, id: &str, express: &str) -> Vec<Value> {
    host.show(id, &request(express, "s"))
        .unwrap()
        .messages
        .clone()
}

// Covers: a refused call's rebuild, and a reload's replay of the saved
// calls, must give the state the calls built live, a surface shown again
// without dropped components included; and a call that deletes its
// surface must drop the earlier calls on it, which a rebuild then does
// without, or the host keeps every board for the session's life.
// Owner: surface host
#[test]
fn rebuild_and_replay_give_the_state_the_calls_built() {
    let keep_merge_and_review = r#"surface("s", update=true)
root = Card(Column([merge, review]))"#;
    // Its first message leaves `extra` unreached, and its second reaches it.
    let placed_later = r#"surface("s", update=true)
extra = Text("placed by the next message")
surface("s", update=true)
root = Card(Column([merge, review, extra]))"#;
    let calls = [
        ("call-1", BOARD),
        ("call-2", NOOP),
        ("call-3", ADD_REVIEW),
        ("call-4", NOOP),
        ("call-5", keep_merge_and_review),
        ("call-6", placed_later),
        ("call-7", NOOP),
    ];
    let live = SurfaceHost::default();
    let shown: Vec<Vec<Value>> = calls
        .iter()
        .map(|(id, express)| shown_by(&live, id, express))
        .collect();
    let built = held(&live);
    let refused = live
        .show("call-8", &request(r#"stray = Text("never placed")"#, "s"))
        .is_err();
    let rebuilt = held(&live);
    let accepted: Vec<Vec<Value>> = live
        .state()
        .accepted
        .iter()
        .map(|content| content.messages.clone())
        .collect();
    let replay = SurfaceHost::default();
    let replayed: Vec<Vec<Value>> = calls
        .iter()
        .map(|(id, express)| shown_by(&replay, id, express))
        .collect();

    assert_eq!(
        (refused, rebuilt, accepted, replayed, held(&replay)),
        (true, built.clone(), shown[4..].to_vec(), shown, built)
    );
}
