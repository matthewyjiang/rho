//! Installation and end-to-end behavior of the hook runtime.
#![cfg(unix)]

use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse, ToolSpec},
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{Tool, ToolContext, ToolFuture, ToolInvocation, ToolOutput},
    CancellationToken, CapabilityRequest, CapabilitySource, PathScope, Rho, ScopedWorkspacePolicy,
    SessionOptions, Workspace,
};
use tempfile::TempDir;

use super::{catalog::ProjectTrust, *};
use crate::session_environment::{Ambient, SessionEnvironment};

/// Fixture workspace whose trusted project hook denies `bash` and whose post
/// hook records every successful edit.
struct Fixture {
    home: TempDir,
    project: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            home: TempDir::new().unwrap(),
            project: TempDir::new().unwrap(),
        };
        fixture.write_program(
            "deny-bash",
            r#"cat > /dev/null; echo '{"version":1,"decision":"deny","reason":"bash is off limits here"}'"#,
        );
        fixture.write_program("record-edit", &fixture.recorder_script("edits.log"));
        std::fs::write(
            fixture.project.path().join(".rho/hooks.toml"),
            r#"
version = 1

[[hook]]
id = "deny-bash"
on = "before_tool_use"
tools = ["bash"]
command = ["/bin/sh", "./.rho/hooks/deny-bash"]
timeout = "10s"

[[hook]]
id = "record-edit"
on = "after_tool_use"
tools = ["str_replace"]
command = ["/bin/sh", "./.rho/hooks/record-edit"]
timeout = "10s"
"#,
        )
        .unwrap();
        fixture
    }

    fn write_program(&self, name: &str, script: &str) {
        let directory = self.project.path().join(".rho/hooks");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    }

    fn recorder_script(&self, file_name: &str) -> String {
        let path = self.project.path().join(file_name);
        format!("cat >> {}\n", shell_words::quote(&path.to_string_lossy()))
    }

    fn catalog(&self, trust: ProjectTrust) -> HookCatalog {
        HookCatalog::discover(Some(self.home.path()), Some(self.project.path()), trust)
    }

    fn edits(&self) -> String {
        std::fs::read_to_string(self.project.path().join("edits.log")).unwrap_or_default()
    }
}

/// Tool that asks for the capability its name implies, so it flows through the
/// real authorization path.
struct CapabilityTool {
    name: &'static str,
}

impl Tool for CapabilityTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name.into(),
            description: "test tool".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        let root = context
            .workspace_root()
            .map(std::path::Path::to_path_buf)
            .expect("the fixture runtime has a workspace");
        Box::pin(async move {
            let mut request = CapabilityRequest::read_path(
                root.join("file.txt"),
                PathScope::PrimaryWorkspace,
                CapabilitySource::built_in_tool(self.name),
            );
            if self.name == "trigger" {
                request =
                    request.with_legacy_hook_source(CapabilitySource::built_in_tool("sessions"));
            }
            context
                .authorize(request)
                .await
                .map_err(|error| rho_sdk::tool::ToolError::policy_denied(&error))?;
            Ok(ToolOutput::text("ok"))
        })
    }
}

async fn run_tool(fixture: &Fixture, trust: ProjectTrust, tool: &'static str) -> (String, String) {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("scripted", "test", "model"),
        [
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                rho_sdk::model::ToolCall::new("call-1".into(), tool.into(), serde_json::json!({})),
            )])),
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )])),
        ],
    );
    let builder = Rho::builder()
        .provider(provider)
        .tool(CapabilityTool { name: tool })
        .workspace(Workspace::new(fixture.project.path()).unwrap())
        .workspace_policy(ScopedWorkspacePolicy::new().allow_read_paths());
    let runtime = HookPipeline::start(
        fixture.catalog(trust),
        SessionEnvironment::default(),
        CancellationToken::new(),
    );
    let builder = match runtime.as_ref() {
        Some(hooks) => hooks.attach(builder),
        None => builder,
    };
    let rho = builder.build().unwrap();
    let session = rho.session(SessionOptions::default()).await.unwrap();
    session.complete("go").await.unwrap();
    let content = session
        .history()
        .into_iter()
        .find_map(|message| match message {
            rho_sdk::model::Message::ToolResult(result) => Some(result.content.clone()),
            _ => None,
        })
        .expect("a tool result was recorded");
    // Release the SDK runtime first: it owns the observational sender, and the
    // worker only finishes once that sender is gone.
    drop(session);
    drop(rho);
    let activity = match runtime {
        Some(runtime) => {
            let engine = std::sync::Arc::clone(runtime.engine());
            runtime.shutdown(Duration::from_secs(10)).await;
            engine
                .activity()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        }
        None => String::new(),
    };
    (content, activity)
}

#[tokio::test]
async fn a_trusted_project_hook_denies_the_tool_it_names() {
    let fixture = Fixture::new();

    let (content, activity) = run_tool(&fixture, ProjectTrust::Trusted, "bash").await;

    assert!(
        content.contains("bash is off limits here"),
        "the model must see why the call failed: {content}"
    );
    assert!(activity.contains("project:deny-bash before_tool_use denied"));
}

// Covers: a renamed source skipping a blocking script, changing its input or running it twice.
// Owner: command hook dispatch.
#[tokio::test]
async fn a_renamed_tool_runs_each_hook_once_with_the_name_it_matches() {
    let fixture = Fixture::new();
    fixture.write_program(
        "check",
        r#"
case "$(cat)" in
  *'"tool":{"name":"sessions"'*) name=sessions ;;
  *'"tool":{"name":"trigger"'*) name=trigger ;;
  *) exit 1 ;;
esac
echo "$1:$name" >> calls
if [ "$1" = "$2" ]; then
  echo '{"version":1,"decision":"deny","reason":"blocked"}'
else
  echo '{"version":1,"decision":"continue"}'
fi"#,
    );
    let calls = fixture.project.path().join("calls");
    for (tool, deny, expected) in [
        (
            "trigger",
            "old",
            "new:trigger\nboth:sessions\nall:sessions\nprefix:sessions\nold:sessions\n",
        ),
        ("trigger", "new", "new:trigger\n"),
        (
            "sessions",
            "old",
            "both:sessions\nall:sessions\nprefix:sessions\nold:sessions\n",
        ),
    ] {
        let mut config = String::from("version = 1\n");
        for (id, filter) in [
            ("new", "tools = ['trigger']"),
            ("both", "tools = ['trigger', 'sessions']"),
            ("all", ""),
            ("prefix", "tools = ['sess*']"),
            ("old", "tools = ['sessions']"),
        ] {
            config.push_str(&format!(
                "[[hook]]\nid = '{id}'\non = 'before_tool_use'\n{filter}\ntimeout = '10s'\n\
                 command = ['/bin/sh', './.rho/hooks/check', '{id}', '{deny}']\n"
            ));
        }
        std::fs::write(fixture.project.path().join(".rho/hooks.toml"), config).unwrap();
        std::fs::write(&calls, "").unwrap();
        let (content, activity) = run_tool(&fixture, ProjectTrust::Trusted, tool).await;
        assert_eq!(
            std::fs::read_to_string(&calls).unwrap(),
            expected,
            "{content}: {activity}"
        );
        assert!(content.contains("blocked"), "{content}");
    }
}

#[tokio::test]
async fn an_untrusted_project_hook_does_not_run() {
    let fixture = Fixture::new();

    let (content, activity) = run_tool(&fixture, ProjectTrust::Untrusted, "bash").await;

    assert_eq!(content, "ok");
    assert_eq!(activity, "");
}

// Covers: a session whose project's hooks don't run is told so in one line,
// also where its client trusts them but rho can't tell which project's they
// would be. Otherwise a hook that blocks tools is off and nobody knows.
// Owner: hook discovery (what it reports).
#[test]
fn project_hooks_that_do_not_run_are_said_once() {
    let project = Fixture::new();
    let home = TempDir::new().unwrap();
    let home = crate::paths::canonicalize(home.path()).unwrap();
    // Made for a folder in one of its repositories: it stands for no project.
    let unknown = home.join("made");
    std::fs::create_dir(&unknown).unwrap();
    let worktree = rho_protocol::SessionWorktree {
        branch: "rho/made".to_owned(),
        path: unknown.clone(),
        origin: home.join("api"),
    };
    let api = crate::worktree::Placed {
        repository: home.join("api"),
        place: "api".into(),
    };
    let made = crate::worktree::Made::recorded(worktree, vec![api]);
    made.unwrap().remember();

    let [untrusted, trusted] = [ProjectTrust::Untrusted, ProjectTrust::Trusted];
    let told = [
        (project.project.path(), untrusted),
        (project.project.path(), trusted),
        (&unknown, untrusted),
        (&unknown, trusted),
    ]
    .map(|(cwd, hooks)| {
        let trust = ProjectTrusts {
            hooks,
            ..ProjectTrusts::UNTRUSTED
        };
        let mut told = Vec::new();
        discover_for_cwd(cwd, trust, &mut |line| told.push(line));
        told.len()
    });

    assert_eq!(told, [1, 0, 0, 1]);
}

// Covers: the recursion guard reads the session's environment, not this
// process's: a session whose client is a hook program's, such as a daemon
// session a hook's `rho` opened, starts no hooks, while one whose client is
// not keeps them (#1659).
// Owner: hook pipeline start (recursion guard)
#[tokio::test]
async fn a_session_opened_from_a_hook_starts_no_hooks() {
    let fixture = Fixture::new();
    for (case, client, starts_hooks) in [
        ("hook client", Ambient::client(&[(IN_HOOK_ENV, "1")]), false),
        ("other client", Ambient::client(&[]), true),
    ] {
        let hooks = HookPipeline::start(
            fixture.catalog(ProjectTrust::Trusted),
            SessionEnvironment::new(client),
            CancellationToken::new(),
        );

        assert_eq!(hooks.is_some(), starts_hooks, "{case}");
        if let Some(hooks) = hooks {
            hooks.shutdown(Duration::from_secs(10)).await;
        }
    }
}

#[tokio::test]
async fn a_post_hook_records_a_successful_edit() {
    let fixture = Fixture::new();

    let (content, activity) = run_tool(&fixture, ProjectTrust::Trusted, "str_replace").await;

    assert_eq!(content, "ok");
    assert!(activity.contains("project:record-edit after_tool_use observed"));
    let recorded = fixture.edits();
    assert!(
        recorded.contains("\"event\":\"after_tool_use\""),
        "the hook received the event envelope: {recorded}"
    );
    assert!(recorded.contains("\"name\":\"str_replace\""));
    assert!(recorded.contains("\"status\":\"succeeded\""));
}

#[tokio::test]
async fn a_delegated_run_reports_its_parent_session_to_hooks() {
    let fixture = Fixture::new();
    fixture.write_program("record-run", &fixture.recorder_script("runs.log"));
    std::fs::write(
        fixture.project.path().join(".rho/hooks.toml"),
        r#"
version = 1

[[hook]]
id = "record-run"
on = "run_completed"
command = ["/bin/sh", "./.rho/hooks/record-run"]
timeout = "10s"
"#,
    )
    .unwrap();
    let parent = rho_sdk::SessionId::from_string("parent-session").unwrap();
    let hooks = HookPipeline::start(
        fixture.catalog(ProjectTrust::Trusted),
        SessionEnvironment::default(),
        CancellationToken::new(),
    )
    .expect("the fixture configures hooks");
    let rho = hooks
        .attach(
            Rho::builder()
                .provider(ScriptedProvider::new(
                    ModelIdentity::new("scripted", "test", "model"),
                    [ScriptedTurn::completed(ModelResponse::Assistant(vec![
                        ContentBlock::Text("done".into()),
                    ]))],
                ))
                .workspace(Workspace::new(fixture.project.path()).unwrap())
                .hook_delegation(rho_sdk::hooks::HookDelegation::new(parent)),
        )
        .build()
        .unwrap();
    let session = rho.session(SessionOptions::default()).await.unwrap();
    session.complete("go").await.unwrap();

    drop(session);
    drop(rho);
    hooks.shutdown(Duration::from_secs(10)).await;

    let recorded =
        std::fs::read_to_string(fixture.project.path().join("runs.log")).unwrap_or_default();
    assert!(
        recorded.contains("\"parent_session_id\":\"parent-session\""),
        "a delegated run must attribute itself to its parent: {recorded}"
    );
    assert!(recorded.contains("\"event\":\"run_completed\""));
    assert!(recorded.contains("\"stop_reason\":\"end_turn\""));
}

#[tokio::test]
async fn the_host_reports_the_session_boundary_after_its_runs() {
    let fixture = Fixture::new();
    fixture.write_program("record-session", &fixture.recorder_script("session.log"));
    std::fs::write(
        fixture.project.path().join(".rho/hooks.toml"),
        r#"
version = 1

[[hook]]
id = "record-session"
on = "session_completed"
command = ["/bin/sh", "./.rho/hooks/record-session"]
timeout = "10s"
"#,
    )
    .unwrap();
    let hooks = HookPipeline::start(
        fixture.catalog(ProjectTrust::Trusted),
        SessionEnvironment::default(),
        CancellationToken::new(),
    )
    .expect("the fixture configures hooks");
    let rho = hooks
        .attach(
            Rho::builder()
                .provider(ScriptedProvider::new(
                    ModelIdentity::new("scripted", "test", "model"),
                    [ScriptedTurn::completed(ModelResponse::Assistant(vec![
                        ContentBlock::Text("done".into()),
                    ]))],
                ))
                .workspace(Workspace::new(fixture.project.path()).unwrap()),
        )
        .build()
        .unwrap();
    let session = rho.session(SessionOptions::default()).await.unwrap();
    session.complete("go").await.unwrap();

    rho.hooks().session_completed(session.id(), 1);
    drop(session);
    drop(rho);
    hooks.shutdown(Duration::from_secs(10)).await;

    let recorded =
        std::fs::read_to_string(fixture.project.path().join("session.log")).unwrap_or_default();
    assert!(
        recorded.contains("\"event\":\"session_completed\""),
        "the session boundary hook ran: {recorded}"
    );
    assert!(recorded.contains("\"runs\":1"));
}

// Covers: with nobody there, a session whose hooks may miss a blocking one
// does not start, and names it; a person's starts and is told. A hook that
// only observes stops neither.
// Owner: hook start
#[tokio::test]
async fn a_missing_blocking_hook_stops_only_a_session_with_nobody_there() {
    let entry = |on: &str| format!("version = 1\n\n[[hook]]\nid = \"wrong\"\non = \"{on}\"\n");
    for (presence, on, starts) in [
        (Presence::PersonThere, "before_tool_use", true),
        (Presence::NobodyThere, "before_tool_use", false),
        (Presence::NobodyThere, "after_tool_use", true),
    ] {
        let fixture = Fixture::new();
        std::fs::write(fixture.project.path().join(".rho/hooks.toml"), entry(on)).unwrap();
        let environment = SessionEnvironment::default().watched(Watch::new(presence));

        let started = start_catalog(fixture.catalog(ProjectTrust::Trusted), environment.clone());

        let told: Vec<_> = environment
            .watch()
            .missing()
            .into_iter()
            .map(|missing| missing.hook_id)
            .collect();
        let wrong = Some("wrong".to_owned());
        assert_eq!(
            (started.is_ok(), told),
            (starts, if starts { vec![wrong] } else { vec![] }),
            "{presence:?} {on}"
        );
        match started {
            Ok(hooks) => {
                let hooks = hooks.expect("a reload can run the hook once it is right");
                hooks.shutdown(Duration::from_secs(10)).await;
            }
            Err(error) => assert!(error.to_string().contains("hook 'wrong'"), "{error}"),
        }
    }
}

// Covers: a session that runs the blocking hooks alone, as one that answers
// in a Discord channel, still does after a reload of a file that was wrong.
// A miss runs the user's commands on other people's messages.
// Owner: hook reload
#[tokio::test]
async fn a_reload_brings_no_observing_hook_to_a_session_that_runs_none() {
    let fixture = Fixture::new();
    let file = fixture.project.path().join(".rho/hooks.toml");
    let right = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, right.replacen("timeout = \"10s\"", "", 1)).unwrap();
    let blocking = || {
        let mut catalog = fixture.catalog(ProjectTrust::Trusted);
        catalog.retain_blocking();
        catalog
    };
    let environment = SessionEnvironment::default().watched(Watch::new(Presence::PersonThere));
    let hooks = start_catalog(blocking(), environment.clone())
        .unwrap()
        .expect("a reload can run the hook once it is right");

    std::fs::write(&file, right).unwrap();
    let files = fixture.catalog(ProjectTrust::Trusted);
    let report = HookSnapshot::checked(Some(&hooks), files.clone(), vec![]).session_report();
    let listed: Vec<_> = report.hooks.into_iter().map(|hook| hook.id).collect();
    assert_eq!(listed, ["project:deny-bash"], "what `/hooks` lists");
    hooks.reload(files).unwrap();

    assert_eq!(*hooks.engine().catalog(), blocking());
    assert_eq!(
        (blocking().len(), hooks.observer.is_none()),
        (1, true),
        "the one hook that denies"
    );
    assert_eq!(environment.watch().missing(), vec![]);
    hooks.shutdown(Duration::from_secs(10)).await;
}
