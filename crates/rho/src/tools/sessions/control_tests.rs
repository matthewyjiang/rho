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
            setup: None,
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

// Covers: "Allow for session" given to a start that covers one with the same
// prompt but another worktree, list of repositories, agent, runtime, model or
// option, which the person was never shown; a prompt that passes for rho's
// words, or a repository's name for two; and the same call asked about twice.
// Each repository is named by its folder, also the one the session starts in,
// which the call needn't name.
// Owner: the sessions tool's approval of a start.
#[tokio::test]
async fn an_approval_of_a_start_covers_only_that_start() {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path().canonicalize().unwrap();
    // A repository, which a session in it gets a worktree of unasked.
    let own = work.join("own");
    std::fs::create_dir_all(own.join(".git")).unwrap();
    let at = |path: &str| work.join(path).display().to_string();
    let environment = SessionEnvironment::new(crate::session_environment::Ambient::client(&[]));
    let limits = Limits {
        max_depth: 1,
        ..Limits::NONE
    };
    let caller = caller(SessionId::new("own"), &environment, limits).unwrap();
    let asks = async |with: &Value| {
        let mut arguments = json!({"workspace": folder.path(), "prompt": "go"});
        let given = with.as_object().unwrap().clone();
        arguments.as_object_mut().unwrap().extend(given);
        let Value::Object(arguments) = arguments else {
            unreachable!("an object")
        };
        let core = session_control::shared();
        let checked = core.check(&caller, Action::New, arguments).await.unwrap();
        capability(checked.acted_on().unwrap()).unwrap()
    };
    let one = "In a new git worktree of one repository";
    let two = "In a new git worktree of each of 2 repositories";
    let either = "In a new git worktree of the folder's repository, or of the one it holds";
    let starts = [
        (json!({}), None),
        (json!({"prompt": format!("{either}\n\ngo")}), None),
        (json!({"worktree": true}), Some(either.to_owned())),
        (
            json!({"worktree": ["api"]}),
            Some(format!(r#"{one}: "{}""#, at("api"))),
        ),
        (
            json!({"worktree": ["api", "src/web"]}),
            Some(format!(r#"{two}: "{}", "{}""#, at("api"), at("src/web"))),
        ),
        (
            json!({"worktree": ["web", at("own")]}),
            Some(format!(r#"{two}: "{}", "{}""#, at("web"), at("own"))),
        ),
        (
            json!({"workspace": own, "worktree": [folder.path()]}),
            Some(format!(r#"{two}: "{}", "{}""#, at("own"), work.display())),
        ),
        (
            json!({"worktree": ["api\", \"src/web"]}),
            Some(format!(r#"{one}: "{}\", \"src/web""#, at("api"))),
        ),
        (
            json!({"worktree": ["api\n\u{202e}"]}),
            Some(format!(r#"{one}: "{}\n\u{{202e}}""#, at("api"))),
        ),
        (
            json!({"agent": "reviewer"}),
            Some(r#"As agent "reviewer""#.to_owned()),
        ),
        (
            json!({"model": "reviewer"}),
            Some(r#"With model "reviewer""#.to_owned()),
        ),
        (
            json!({"runtime": "devin"}),
            Some("On runtime devin".to_owned()),
        ),
        (
            json!({"runtime": "devin", "options": {"platform": "macos"}}),
            Some(r#"On runtime devin, with options {"platform": "macos"}"#.to_owned()),
        ),
        (
            json!({"agent": "a", "model": "m", "worktree": ["api"]}),
            Some(format!(
                r#"{one}, as agent "a", with model "m": "{}""#,
                at("api")
            )),
        ),
    ];

    let mut allowed: Vec<CapabilityRequest> = Vec::new();
    for (with, says) in starts {
        let request = asks(&with).await;
        assert_eq!(request.purpose(), says.as_deref(), "{with}");
        assert!(!allowed.contains(&request), "{with}");
        assert_eq!(asks(&with).await, request, "{with}");
        allowed.push(request);
    }
}
