use pretty_assertions::assert_eq;
use rho_protocol::{ClientEnvironment, ErrorCode};

use super::session_environment;
use rho_other_agents::ambient::Ambient;

fn client(variables: &[(&str, &str)]) -> ClientEnvironment {
    variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

// Covers: a session takes exactly its client's environment, credentials
// included for the allowlists that name them, and a variable no process can
// be given fails the request (#1659).
// Owner: unit (daemon session environment)
#[test]
fn a_clients_environment_is_taken_whole_unless_no_process_could_take_it() {
    let cases = [
        (
            "valid",
            client(&[("PATH", "/bin"), ("OPENAI_API_KEY", "secret")]),
            Ok(&[("PATH", "/bin"), ("OPENAI_API_KEY", "secret")][..]),
        ),
        (
            "empty name",
            client(&[("", "x")]),
            Err(ErrorCode::InvalidParams),
        ),
        (
            "= in name",
            client(&[("A=B", "x")]),
            Err(ErrorCode::InvalidParams),
        ),
        (
            "NUL in name",
            client(&[("A\0", "x")]),
            Err(ErrorCode::InvalidParams),
        ),
        (
            "NUL in value",
            client(&[("A", "x\0y")]),
            Err(ErrorCode::InvalidParams),
        ),
    ];
    for (name, environment, expected) in cases {
        let actual = session_environment(&environment).map_err(|error| error.error_code());
        let expected = expected.map(Ambient::client);
        assert_eq!(actual, expected.map_err(Some), "{name}");
    }
}

// Covers: a saved session reopens as the agent that runs its turns now: the
// session agent of the runtime its latest handoff moved them to, which is
// how a session R6 refused to open on Rho's loop opens on that runtime,
// and its own root again once a later handoff moved them back to Rho.
// Kills: `bind_saved_agent` without the handoff's agent (the session opens
// on Rho's loop, which refuses it).
// Owner: daemon session open (agent binding).
#[test]
fn a_saved_session_reopens_as_the_agent_its_latest_handoff_moved_it_to() {
    use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide};
    use rho_sdk::{model::ModelIdentity, CompactionState, Revision, SessionId, SessionSnapshot};

    let rho = || HandoffSide::new(AgentRuntime::Rho, None);
    let on = |runtime| HandoffSide::new(runtime, None);
    let cases = [
        ("no handoff runs the default agent", vec![], "default"),
        (
            "to Claude Code runs its agent",
            vec![(rho(), on(AgentRuntime::ClaudeCli))],
            "claude-cli",
        ),
        (
            "to Antigravity runs its agent",
            vec![(rho(), on(AgentRuntime::Antigravity))],
            "antigravity",
        ),
        (
            "back to Rho runs its root",
            vec![
                (rho(), on(AgentRuntime::ClaudeCli)),
                (on(AgentRuntime::ClaudeCli), rho()),
            ],
            "default",
        ),
    ];

    let mut config = rho_sessions::config::Config::default();
    config.set_conversation_model(
        "openai".into(),
        "gpt-5.5".into(),
        "openai-api-key".into(),
        rho_sessions::config::AuthOrigin::Inferred,
    );

    for (name, handoffs, expected) in cases {
        let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let stored = rho_sessions::session::Session::create_in_root_with_agent(
            root.path(),
            cwd.path(),
            "default",
            "fingerprint",
        )
        .unwrap();
        let snapshot = |count: u64| {
            SessionSnapshot::new(
                SessionId::from_string(stored.id().to_owned()).unwrap(),
                Revision::from_u64(count + 1),
                vec![rho_sdk::model::Message::user_text("summary")],
                ModelIdentity::new("test", "test", "model"),
                // Each handoff's node changes it, as a compaction's does.
                match count {
                    0 => CompactionState::default(),
                    _ => CompactionState::from_parts(count, 1, Some(Revision::from_u64(count))),
                },
            )
        };
        let asked = [rho_sdk::model::Message::user_text("do the task")];
        stored.save_snapshot(&snapshot(0), &asked).unwrap();
        for (count, (from, to)) in (1..).zip(handoffs) {
            stored
                .save_handoff_for_tests(&snapshot(count), ContextHandoff::new(from, to))
                .unwrap();
        }

        let bound = super::bind_saved_agent(
            cwd.path(),
            &config,
            &stored,
            rho_sessions::agent::AgentCapabilities::new(Default::default()),
            &rho_sessions::session_environment::SessionEnvironment::default(),
        )
        .unwrap();
        assert_eq!(bound.definition().id.as_str(), expected, "{name}");
    }
}

// Covers: `quiet_handoff`, the built-in lead's alone, goes by where the
// agent of the session's id comes from and not by its text: a lead saved on
// an earlier release's text has it, a session on a person's own `lead` file
// does not.
// Owner: daemon session open (agent binding).
#[test]
fn a_saved_lead_is_the_built_in_one_by_its_agents_origin() {
    use rho_other_agents::prompt_policy::PromptPolicy;
    use rho_sessions::{
        agent::AgentCapabilities,
        session::{SavedAgent, Session, SessionOrigin},
        session_environment::SessionEnvironment,
        workspace::{ProjectTrust, ProjectTrusts},
    };

    let mut config = rho_sessions::config::Config::default();
    config.set_conversation_model(
        "openai".into(),
        "gpt-5.5".into(),
        "openai-api-key".into(),
        rho_sessions::config::AuthOrigin::Inferred,
    );
    let environment = SessionEnvironment::for_reading(ProjectTrusts {
        agents: ProjectTrust::Trusted,
        ..ProjectTrusts::UNTRUSTED
    });

    for (own_file, expected) in [(false, true), (true, false)] {
        let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        if own_file {
            let agents = cwd.path().join(".agents/agents");
            std::fs::create_dir_all(&agents).unwrap();
            let own = "---\ndescription: my lead\n---\nmy text\n";
            std::fs::write(agents.join("lead.md"), own).unwrap();
        }
        let saved = SavedAgent {
            prompt: Some(PromptPolicy::Extend("an earlier text".into())),
            ..SavedAgent::named("lead", "fingerprint")
        };
        let stored =
            Session::create_in_root_as(root.path(), cwd.path(), &saved, SessionOrigin::Daemon)
                .unwrap();

        let bound = super::bind_saved_agent(
            cwd.path(),
            &config,
            &stored,
            AgentCapabilities::all_host_tools(),
            &environment,
        )
        .unwrap();

        assert_eq!(bound.builtin_lead(), expected, "own file: {own_file}");
    }
}
