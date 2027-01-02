use pretty_assertions::assert_eq;
use serde_json::{json, Value as Json};

use crate::{language::Tool, things::Call};

fn tool(arguments: &str) -> anyhow::Result<Tool> {
    let source = format!(
        r#"extension(name="A", version="1", api="experimental-1", description="d",
            tools=[tool(name="a", description="d", run=go, arguments={{{arguments}}})])
def go(call): pass"#
    );
    let Call(tool) = crate::read("a.star", source)?.tools.remove(0);
    tool.check().map(|()| tool)
}

// Covers: a script reading an argument that isn't there or has the wrong type,
// and a schema that promises the model something else than the check takes.
// Owner: the declared tool.
#[test]
fn arguments_are_checked_and_the_rest_is_filled_in() {
    let tool = tool(
        r#""query": text("What"), "days": number("How many", default=-3),
           "unit": choice(["C", "F"], description="Unit", default=None)"#,
    )
    .unwrap();
    assert_eq!(
        tool.schema(),
        json!({
            "type": "object",
            "properties": {
                "days": {"type": "integer", "description": "How many", "default": -3},
                "query": {"type": "string", "description": "What"},
                "unit": {"type": "string", "enum": ["C", "F"], "description": "Unit"},
            },
            "required": ["query"],
            "additionalProperties": false,
        })
    );
    let filled = |given: Json| tool.arguments(&given).map(Json::Object).ok();
    for (given, expected) in [
        (
            json!({"query": "q"}),
            Some(json!({"query": "q", "days": -3, "unit": null})),
        ),
        (
            json!({"query": "q", "days": 1, "unit": "F"}),
            Some(json!({"query": "q", "days": 1, "unit": "F"})),
        ),
        (json!({}), None),
        (json!({"query": 1}), None),
        (json!({"query": "q", "days": 1.5}), None),
        (json!({"query": "q", "unit": "K"}), None),
        (json!({"query": "q", "more": 1}), None),
    ] {
        assert_eq!(filled(given), expected);
    }
}

#[test]
fn a_wrong_argument_is_refused_when_the_file_is_read() {
    for arguments in [
        r#""Query": text("What")"#,
        r#""unit": choice([], description="Unit")"#,
        r#""unit": choice(["C"], description="Unit", default="F")"#,
        r#""days": number("How many", default="three")"#,
    ] {
        assert!(tool(arguments).is_err(), "{arguments}");
    }
}
