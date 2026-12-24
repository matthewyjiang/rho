use pretty_assertions::assert_eq;
use rho_protocol as wire;
use serde_json::{json, Value};

use super::{child_options, AfterStop, ChildState, Stopped};

fn model_ref(provider: &str, model: &str) -> wire::ModelRef {
    wire::ModelRef {
        provider: provider.into(),
        model: model.into(),
    }
}

// Covers: a child's options show what it runs with, each select offering
// only its current value, since a host may not change a child's options;
// an on/off option stays a select of its one current value.
// Owner: ACP v2 child session options
#[test]
fn a_childs_selects_offer_only_their_current_value() {
    let options = wire::SessionOptions {
        model: wire::ModelOptions {
            auth: "api-key".into(),
            current: model_ref("openai", "gpt-4"),
            available: vec![
                wire::ModelChoice {
                    model: model_ref("xai", "grok-3"),
                    label: "Grok 3".into(),
                    reasoning: None,
                },
                wire::ModelChoice {
                    model: model_ref("openai", "gpt-4"),
                    label: "gpt-4".into(),
                    reasoning: None,
                },
            ],
        },
        reasoning: None,
        fast_mode: Some(wire::FastModeOptions { enabled: false }),
        permission_mode: wire::PermissionModeOptions {
            current: wire::PermissionMode::Auto,
            available: vec![wire::PermissionMode::Plan, wire::PermissionMode::Auto],
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    };

    let update = serde_json::to_value(child_options(&options).unwrap()).unwrap();
    let offered: Vec<(Value, Value)> = update["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| {
            let values: Vec<&Value> = option["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|choice| &choice["value"])
                .collect();
            (option["currentValue"].clone(), json!(values))
        })
        .collect();

    assert_eq!(
        (update["sessionUpdate"].clone(), offered),
        (
            json!("config_option_update"),
            vec![
                (json!("auto"), json!(["auto"])),
                (json!("openai/gpt-4"), json!(["openai/gpt-4"])),
                (json!("off"), json!(["off"])),
            ]
        )
    );
}

// Covers: a link and a relay's stop meet on the child's state in either
// order. A link that comes while the relay observes makes it observe again
// once its session's stream ends, once per link; a link before the
// relay's observe is found by that observe; one after the relay stopped
// needs a relay anew; a relay that lost the daemon stops though linked. A
// miss leaves a started child that a prompt loaded unfollowed, so the
// host never sees its turn, or loops observing.
// Owner: ACP v2 child relays
#[test]
fn a_link_while_its_relay_observes_has_it_observe_again() {
    #[derive(Debug)]
    enum Step {
        Observe,
        Link,
        Stop(Stopped),
    }
    #[derive(Debug, PartialEq)]
    enum Heard {
        Link { relayed: bool },
        Stop(AfterStop),
    }
    use Step::{Link, Observe, Stop};
    let cases = [
        (
            vec![Observe, Link, Stop(Stopped::Ended)],
            vec![
                Heard::Link { relayed: true },
                Heard::Stop(AfterStop::ObserveAgain),
            ],
        ),
        (
            vec![
                Observe,
                Link,
                Stop(Stopped::Ended),
                Observe,
                Stop(Stopped::Ended),
            ],
            vec![
                Heard::Link { relayed: true },
                Heard::Stop(AfterStop::ObserveAgain),
                Heard::Stop(AfterStop::Stop),
            ],
        ),
        (
            vec![Observe, Link, Observe, Stop(Stopped::Ended)],
            vec![Heard::Link { relayed: true }, Heard::Stop(AfterStop::Stop)],
        ),
        (
            vec![Observe, Stop(Stopped::Ended), Link],
            vec![Heard::Stop(AfterStop::Stop), Heard::Link { relayed: false }],
        ),
        (
            vec![Observe, Link, Stop(Stopped::Lost)],
            vec![Heard::Link { relayed: true }, Heard::Stop(AfterStop::Stop)],
        ),
    ];
    for (steps, expected) in cases {
        let name = format!("{steps:?}");
        let mut state = ChildState::default();
        let heard: Vec<Heard> = steps
            .into_iter()
            .filter_map(|step| match step {
                Observe => {
                    state.observing();
                    None
                }
                Link => Some(Heard::Link {
                    relayed: state.relinked(),
                }),
                Stop(stopped) => Some(Heard::Stop(state.relay_stopped(stopped))),
            })
            .collect();

        assert_eq!(heard, expected, "{name}");
    }
}
