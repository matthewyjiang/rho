use pretty_assertions::assert_eq;

use super::*;

// Covers: actions that describe an argument with the same text share one
// clause naming all of them, so the model reads the text once, while actions
// whose text differs keep their own clause, after the history's description.
// Owner: sessions tool schema, merging the core's argument descriptions.
#[test]
fn describe_says_each_distinct_text_once() {
    let uses = |pairs: &[(&'static str, &str)]| -> Vec<(&'static str, String)> {
        pairs
            .iter()
            .map(|(action, text)| (*action, (*text).to_owned()))
            .collect()
    };
    let cases = [
        (
            Some("History."),
            uses(&[
                ("read", "Id."),
                ("prompt", "Id."),
                ("answer", "Own."),
                ("wait", "Id."),
            ]),
            "History. For read, prompt, wait: Id. For answer: Own.",
        ),
        (
            Some("History"),
            uses(&[("list", "Path"), ("new", "Dir.")]),
            "History. For list: Path. For new: Dir.",
        ),
        (None, uses(&[("new", "Prompt.")]), "For new: Prompt."),
        (
            Some(""),
            uses(&[("list", "A."), ("new", "A.")]),
            "For list, new: A.",
        ),
    ];

    let described: Vec<String> = cases
        .iter()
        .map(|(before, uses, _)| describe(*before, uses))
        .collect();
    let expected: Vec<&str> = cases.iter().map(|(_, _, expected)| *expected).collect();

    assert_eq!(described, expected);
}

// Covers: the core's protocol schema reaches the model without its docs or
// wire-only shapes: nullable arguments read as their type, string-const
// variants read as one flat enum without the variant kept only for reading
// newer daemons, nested docs go while the argument's own description and an
// argument named `description` stay, and other shapes are left alone.
// Owner: sessions tool schema, projecting the core's argument schemas.
#[test]
fn compact_strips_protocol_docs_and_flattens_wire_shapes() {
    let cases = [
        (
            json!({"description": "", "anyOf": [{"description": "doc", "oneOf": [
                {"type": "string", "enum": ["running", "done"]},
                {"description": "doc", "type": "string", "const": "idle"},
                {"type": "string", "const": "unknown", "x-rho-other": true},
            ]}, {"type": "null"}], "default": null}),
            json!({"description": "", "type": "string", "enum": ["running", "done", "idle"]}),
        ),
        (
            json!({"description": "", "type": ["integer", "null"], "format": "uint64", "minimum": 0, "default": null}),
            json!({"description": "", "type": "integer", "minimum": 0}),
        ),
        (
            json!({"description": "", "type": "object", "additionalProperties": {"description": "doc", "type": "array", "items": {"type": "string", "x-note": 1}}}),
            json!({"description": "", "type": "object", "additionalProperties": {"type": "array", "items": {"type": "string"}}}),
        ),
        (
            json!({"type": "object", "properties": {"description": {"description": "doc", "type": "string"}}}),
            json!({"type": "object", "properties": {"description": {"type": "string"}}}),
        ),
        (
            json!({"oneOf": [{"type": "integer", "const": 1}, {"type": "string", "const": "a"}]}),
            json!({"oneOf": [{"type": "integer", "const": 1}, {"type": "string", "const": "a"}]}),
        ),
        (
            json!({"anyOf": [{"type": "string"}, {"type": "integer"}, {"type": "null"}]}),
            json!({"anyOf": [{"type": "string"}, {"type": "integer"}]}),
        ),
    ];

    let compacted: Vec<Value> = cases
        .iter()
        .map(|(argument, _)| {
            let mut argument = argument.clone();
            compact(&mut argument);
            argument
        })
        .collect();
    let expected: Vec<Value> = cases.iter().map(|(_, expected)| expected.clone()).collect();

    assert_eq!(compacted, expected);
    assert_eq!(
        [
            "The first.\nThe   second. The third.",
            "One sentence, no stop",
            "Ends here.",
        ]
        .map(first_sentence),
        ["The first.", "One sentence, no stop", "Ends here."].map(String::from)
    );
}

// Covers: an approval of a call on another machine names its workspace by a
// path that is relative on every system, so a hook's or classifier's rule
// for a folder here never matches it, even for a machine whose name looks
// like a folder or a drive.
// Owner: the sessions tool's capability target.
#[test]
fn another_machines_workspace_is_never_a_folder_here() {
    for machine in ["mac", "/home/me/proj/x", "C", "\\\\server\\share"] {
        let target = capability_target(&ActedOn {
            action: Action::New,
            machine: Some(machine.to_owned()),
            session: None,
            workspace: PathBuf::from("/tmp"),
            text: Some("hi".to_owned()),
        })
        .expect("a start names its target");
        assert!(
            !target.workspace.is_absolute(),
            "{machine}: {}",
            target.workspace.display()
        );
        assert!(!target.workspace.starts_with("/home/me/proj"), "{machine}");
    }
}
