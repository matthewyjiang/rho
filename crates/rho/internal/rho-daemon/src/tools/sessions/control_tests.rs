use pretty_assertions::assert_eq;

use super::*;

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
// prompt but another worktree, list of repositories, agent, runtime, model,
// option or project, which the person was never shown; a prompt that passes
// for rho's words, or a repository's name for two; and the same call asked
// about twice.
// Owner: the sessions tool's approval of a start.
#[tokio::test]
async fn an_approval_of_a_start_covers_only_that_start() {
    let folder = tempfile::tempdir().unwrap();
    let environment = SessionEnvironment::new(rho_other_agents::ambient::Ambient::client(&[]));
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
    let project = folder.path().canonicalize().unwrap();
    let one = "In a new git worktree of one repository";
    let two = "In a new git worktree of each of 2 repositories";
    let own = "In a new git worktree of the folder's repository, or of the one it holds";
    let starts = [
        (json!({}), None),
        (json!({"prompt": format!("{own}\n\ngo")}), None),
        (json!({"worktree": true}), Some(own.to_owned())),
        (
            json!({"worktree": ["api"]}),
            Some(format!(r#"{one}: "api""#)),
        ),
        (
            json!({"worktree": ["api", "src/web"]}),
            Some(format!(r#"{two}: "api", "src/web""#)),
        ),
        (
            json!({"worktree": ["api\", \"src/web"]}),
            Some(format!(r#"{one}: "api\", \"src/web""#)),
        ),
        (
            json!({"worktree": ["api\n\u{202e}"]}),
            Some(format!(r#"{one}: "api\n\u{{202e}}""#)),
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
            json!({"agent": "lead", "worktree": true, "projects": [&project]}),
            Some(format!(
                r#"{own}, as agent "lead", with projects [{project:?}]"#
            )),
        ),
        (
            json!({"agent": "a", "model": "m", "worktree": ["api"]}),
            Some(format!(r#"{one}, as agent "a", with model "m": "api""#)),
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
