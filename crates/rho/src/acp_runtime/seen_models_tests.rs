use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigSelectGroup, SessionConfigSelectOption,
};
use pretty_assertions::assert_eq;

use super::{SeenModel, SeenModels};

fn model_option(
    options: impl Into<agent_client_protocol::v1::schema::SessionConfigSelectOptions>,
) -> SessionConfigOption {
    SessionConfigOption::select("model", "Model", "gemini-4-argon", options)
}

// Covers: the models come from the agent's model select (agy's `model`)
// whether it groups them or not, its current value the default, and no
// other option reads as one.
// Owner: reading a session's options; recording runs in the daemon tests.
#[test]
fn seen_models_read_the_model_select() {
    let argon = SessionConfigSelectOption::new("gemini-4-argon", "Gemini 4 Argon");
    let flash = SessionConfigSelectOption::new("gemini-3.8-flash", "Gemini 3.8 Flash");
    let seen = Some(SeenModels {
        models: vec![
            SeenModel {
                model: "gemini-4-argon".into(),
                name: "Gemini 4 Argon".into(),
            },
            SeenModel {
                model: "gemini-3.8-flash".into(),
                name: "Gemini 3.8 Flash".into(),
            },
        ],
        default: "gemini-4-argon".into(),
        seen_at: 7,
    });
    let cases = [
        (
            "ungrouped",
            vec![model_option(vec![argon.clone(), flash.clone()])],
            seen.clone(),
        ),
        (
            "grouped",
            vec![model_option(vec![
                SessionConfigSelectGroup::new("gemini-4", "Gemini 4", vec![argon.clone()]),
                SessionConfigSelectGroup::new("gemini-3", "Gemini 3", vec![flash.clone()]),
            ])],
            seen,
        ),
        (
            "another select",
            vec![SessionConfigOption::select(
                "mode",
                "Mode",
                "gemini-4-argon",
                vec![argon],
            )],
            None,
        ),
    ];
    for (case, options, expected) in cases {
        assert_eq!(
            SeenModels::from_options(&options, "model", 7),
            expected,
            "{case}"
        );
    }
}
