use pretty_assertions::assert_eq;
use rho_protocol::{ModelRef, PermissionMode, ReasoningLevel, SessionChange};

use super::launch_switch;
use crate::tui::model_switch::{LaunchSwitch, SwitchRequest};

fn model(name: &str) -> ModelRef {
    ModelRef {
        provider: "openai".into(),
        model: name.into(),
    }
}

fn switch_to(name: &str) -> SessionChange {
    SessionChange::Model {
        model: model(name),
        auth: None,
        setup: true,
    }
}

#[test]
fn launch_switch_holds_only_the_model_and_what_depends_on_it() {
    let reasoning = SessionChange::Reasoning {
        level: ReasoningLevel::High,
    };
    let fast = SessionChange::FastMode { enabled: true };
    let permissions = SessionChange::PermissionMode {
        mode: PermissionMode::Supervised,
    };
    let launch = vec![
        switch_to("gpt-5.4"),
        reasoning.clone(),
        permissions.clone(),
        fast.clone(),
    ];

    let mut required = launch.clone();
    let held = launch_switch(&mut required, &model("gpt-5.5"));
    assert_eq!(
        (held, required),
        (
            Some(LaunchSwitch {
                request: SwitchRequest {
                    model: model("gpt-5.4"),
                    auth: None,
                },
                rest: vec![reasoning, fast],
            }),
            vec![permissions],
        ),
        "another model waits with its settings; the permission mode applies at attach",
    );

    let mut required = launch.clone();
    let held = launch_switch(&mut required, &model("gpt-5.4"));
    assert_eq!(
        (held, required),
        (None, launch),
        "the session's own model leaves every change to attach",
    );
}
