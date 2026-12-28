use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

impl SurfaceHost {
    pub(super) fn show_waiting(
        &self,
        call: &str,
        request: &SurfaceRequest,
    ) -> Result<(Arc<SurfaceContent>, Waiting), String> {
        let (shown, waiting) =
            self.show_live(call, request, /*wait*/ true, Default::default())?;
        Ok((shown, waiting.unwrap()))
    }
}

// Covers: live calls cannot introduce an obscured field, even on an update.
// Owner: ui tool, before messages reach the session's surfaces.
#[tokio::test]
async fn live_calls_refuse_obscured_fields() {
    use rho_sdk::tool::{tool_progress_channel, Tool, ToolContext, ToolInvocation};

    use super::super::UiTool;
    use crate::tools::request_secret::SessionSecretAsks::{Available, Unavailable};

    for asks in [Available, Unavailable] {
        let tool = UiTool {
            asks,
            surfaces: SurfaceHost::default(),
            description: String::new(),
            result_limit: None,
        };
        let (progress, _receiver) = tool_progress_channel(std::num::NonZeroUsize::MIN);
        let call = |id: &str, arguments| {
            let context = ToolContext::new(
                /*workspace*/ None,
                rho_sdk::CancellationToken::new(),
                progress.clone(),
            );
            let id = rho_sdk::ToolCallId::from_string(id).unwrap();
            tool.call(ToolInvocation::new(id, arguments), context)
        };
        let notation = call("notation", json!({"notation": true})).await.unwrap();
        for (id, express) in [
            (
                "create",
                r#"root = TextField("Key", $/key, variant="obscured")"#,
            ),
            (
                "update",
                r#"question = TextField("Key", $/key, "Key", "obscured")"#,
            ),
        ] {
            if id == "update" {
                tool.surfaces
                    .show("original", &request(CONFIRM, "s"))
                    .unwrap();
            }
            let error = call(id, json!({"express": express, "surface": "s"}))
                .await
                .unwrap_err();
            assert!(notation.content().contains(error.message()), "{error:?}");
            assert_eq!(
                error.message().contains("request_secret"),
                asks == Available
            );
            assert!(!tool.surfaces.state().shown.contains_key(id));
        }
    }
}

const CONFIRM: &str = r#"root = Column([question, Button(Text("Merge"), action=Event("merge", {branch: "fix"}))])
question = Text("Merge?")"#;

#[test]
fn basic_surfaces_keep_their_wire_bytes() {
    let basic = Express::new(vec![Catalog::basic().clone()]).unwrap();
    let host = SurfaceHost::default();
    for (call, source) in [
        ("show", CONFIRM),
        ("update", r#"question = Text(formatString("Ready?"))"#),
    ] {
        let expected = basic.compile(source, "review").unwrap();
        let shown = host.show(call, &request(source, "review")).unwrap();
        assert_eq!(
            serde_json::to_string(&shown.messages).unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
    }
}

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

/// What pressing [`CONFIRM`]'s button answers.
fn merge() -> SurfaceAnswer {
    SurfaceAnswer {
        question: None,
        reply: "Merge".to_owned(),
    }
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
            answers: vec![merge()],
            settles: Vec::new(),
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
                answers: vec![merge()],
                settles: Vec::new(),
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
            answers: vec![merge()],
            settles: Vec::new(),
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

// Covers: an update that leaves an earlier component out of the tree must
// remove it: named in the result, deaf to a late click, and gone for later
// updates until one writes it again with its parts, since a client that came
// later never got it. Clients get the call's own messages, or what the user typed
// elsewhere on the surface is lost. A component of the call's own that the
// root does not reach is an error, which changes nothing.
// Owner: surface host
#[test]
fn an_update_removes_what_its_root_no_longer_reaches() {
    const BOARD: &str = r#"root = Column([q1, merge])
q1 = Card(Column([Text("Which store?"), file]))
file = Button(Text("File"), action=Event("answer"))
merge = Text("Merge?")"#;
    const DROP: &str = r#"surface("s", update=true)
root = Column([merge])"#;
    const NAME: &str = r#"surface("s", update=true)
root = Column([q1, merge])"#;
    const WRITE_TOP: &str = r#"surface("s", update=true)
root = Column([q1, merge])
q1 = Card(file)"#;
    const WRITE: &str = r#"surface("s", update=true)
root = Column([q1, merge])
q1 = Card(file)
file = Button(Text("File"), action=Event("answer"))"#;
    const STRAY: &str = r#"surface("s", update=true)
root = Column([merge])
stray = Text("never placed")"#;
    const REWRITE: &str = r#"deleteSurface("s")
root = Column([merge])
merge = Text("Merge?")"#;
    const DELETE: &str = r#"deleteSurface("s")"#;
    let removed = |ids: &[&str]| Some(ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
    // What the last update removed, `None` when it was refused, and whether
    // the button in `q1` still sends its answer.
    let cases = [
        ("leaves q1 out", vec![DROP], removed(&["q1"]), false),
        ("only names q1", vec![DROP, NAME], None, false),
        ("lacks a part of q1", vec![DROP, WRITE_TOP], None, false),
        (
            "writes q1 again",
            vec![DROP, NAME, WRITE],
            removed(&[]),
            true,
        ),
        ("defines a stray", vec![STRAY], None, true),
        ("writes it whole", vec![REWRITE], removed(&["q1"]), false),
        ("deletes it", vec![DELETE], removed(&[]), false),
        ("creates it again", vec![DELETE, BOARD], removed(&[]), true),
    ];
    for (name, updates, expected, answers) in cases {
        let host = SurfaceHost::default();
        host.show("board", &request(BOARD, "s")).unwrap();
        let mut last = None;
        for (index, update) in updates.into_iter().enumerate() {
            let outcome = host.show(&index.to_string(), &request(update, "s")).ok();
            if let Some(content) = &outcome {
                let own = EXPRESS.compile(update, "s").unwrap();
                assert_eq!(content.messages, own, "{name}");
            }
            last = outcome.map(|content| content.removed.clone());
        }
        let clicked = host.act("s", &pressed("s", "file", "answer"), None);
        assert_eq!((last, clicked.is_ok()), (expected, answers), "{name}");
    }
}
